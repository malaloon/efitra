//! The local model runtime: llama.cpp's `llama-server`, started by Efitra
//! (decision of 2026-11-03, replacing Ollama).
//!
//! Two servers, each started when first needed: one for chat and one for
//! embeddings (document and journal search). Both use the graphics card
//! when there is one, unless the user chose "Processor only" in Settings
//! (decided 2026-11-08). Embeddings go on the card only when it still
//! holds the whole chat model next to them (see `placement`): measured
//! on a GTX 1070, 146 chunks a minute against 9 on the CPU, same vectors
//! (cosine >= 0.9995), for about 2 GB of graphics memory. A server holds one model at one context size, both fixed when it
//! starts, so asking for another model, or a longer context than it has,
//! restarts it. Each listens on a free local port and only answers requests
//! carrying a key made at start, so other programs on the computer can't use
//! it.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

/// How long a model may take to load (a big model from a slow disk).
const START_TIMEOUT: Duration = Duration::from_secs(300);
/// Graphics memory left free for the desktop and other apps, in MiB.
pub(crate) const GPU_MARGIN_MIB: u32 = 1024;
/// Graphics memory the embedding server takes at EMBED_CTX (measured
/// 1975 MiB on a GTX 1070), kept free by the chat model when embeddings
/// run on the card.
pub(crate) const EMBED_GPU_MIB: u32 = 2048;
/// What the chat model needs on the card besides its file: its context at
/// the smallest size Efitra uses (4096, 8-bit cache) and llama.cpp's work
/// buffers. An allowance on the safe side, not measured per model.
pub(crate) const CHAT_EXTRA_MIB: u32 = 1024;

/// The local chat model in use, for deciding whether the embeddings fit on
/// the card next to it. Set when the user picks a model and when it starts.
static CHAT_MODEL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn set_chat_model(name: &str) {
    *CHAT_MODEL.lock().unwrap() = Some(name.to_string());
}

/// The user's choice in Settings: run everything on the processor, so the
/// graphics card stays free for other apps.
static PROCESSOR_ONLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_processor_only(on: bool) {
    PROCESSOR_ONLY.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn processor_only() -> bool {
    PROCESSOR_ONLY.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    Chat,
    Embedding,
}

/// Where to send requests to a running server.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub base_url: String,
    pub key: String,
    pub model: String,
    pub ctx: u32,
}

struct Running {
    child: Child,
    endpoint: Endpoint,
    /// Meant for the graphics card when started (an embedding server that
    /// fell back to the CPU counts as on the card, so it isn't retried):
    /// restarted when the user's choice changes.
    gpu: bool,
    /// The model file it runs.
    model_path: PathBuf,
    #[cfg(target_os = "macos")]
    role: Role,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(target_os = "macos")]
        leftovers::forget(self.role, self.child.id());
    }
}

/// macOS can't end the servers with Efitra when it's force-quit or crashes
/// (Windows has job objects, Linux PR_SET_PDEATHSIG), and a model left
/// running holds gigabytes of memory. So each server's process id is kept
/// in a file in the logs folder while it runs, and any still there are
/// ended at the next launch and when Efitra quits.
#[cfg(target_os = "macos")]
mod leftovers {
    use super::Role;
    use std::path::PathBuf;

    fn file(role: Role) -> Option<PathBuf> {
        let name = match role {
            Role::Chat => "llama-chat.pid",
            Role::Embedding => "llama-embedding.pid",
        };
        Some(super::super::location::data_dir()?.join("logs").join(name))
    }

    fn read(role: Role) -> Option<u32> {
        std::fs::read_to_string(file(role)?).ok()?.trim().parse().ok()
    }

    pub fn record(role: Role, pid: u32) {
        let Some(f) = file(role) else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(f, pid.to_string());
    }

    /// After a server stopped: only its own file, not a newer server's.
    pub fn forget(role: Role, pid: u32) {
        if read(role) == Some(pid) {
            if let Some(f) = file(role) {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    /// A process id is reused once its process is gone, so only a process
    /// that is still a llama-server is ended.
    fn is_llama_server(pid: u32) -> bool {
        std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().ends_with("llama-server"))
    }

    pub fn end_all() {
        for role in [Role::Chat, Role::Embedding] {
            let Some(pid) = read(role) else { continue };
            if is_llama_server(pid) {
                // SAFETY: kill only sends a signal.
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGKILL);
                }
            }
            if let Some(f) = file(role) {
                let _ = std::fs::remove_file(f);
            }
        }
    }
}

/// At launch (macOS): ends model servers a force-quit or crash left
/// running.
#[cfg(target_os = "macos")]
pub fn end_leftovers() {
    leftovers::end_all();
}

fn server(role: Role) -> &'static Mutex<Option<Running>> {
    static CHAT: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    static EMBEDDING: OnceLock<Mutex<Option<Running>>> = OnceLock::new();
    match role {
        Role::Chat => CHAT.get_or_init(Default::default),
        Role::Embedding => EMBEDDING.get_or_init(Default::default),
    }
}

/// The folder holding `llama-server`: EFITRA_LLAMA_DIR if set (development
/// and tests only); in a
/// development build, the folder set at build time in `.cargo/config.toml`;
/// else `llama` next to Efitra's executable.
pub fn runtime_dir() -> Option<PathBuf> {
    // Development and tests only: the shipped app never takes its files
    // from a folder named in the environment.
    #[cfg(any(debug_assertions, test))]
    if let Some(dir) = std::env::var_os("EFITRA_LLAMA_DIR").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    #[cfg(debug_assertions)]
    if let Some(dir) = option_env!("EFITRA_DEV_LLAMA_DIR") {
        return Some(dir.into());
    }
    Some(super::location::install_dir()?.join("llama"))
}

fn server_exe() -> Option<PathBuf> {
    let name = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
    let path = runtime_dir()?.join(name);
    path.is_file().then_some(path)
}

/// Whether the runtime is installed (models are checked separately).
pub fn installed() -> bool {
    server_exe().is_some()
}

fn free_port() -> Result<u16, String> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(listener.local_addr().map_err(|e| e.to_string())?.port())
}

/// The server's own messages, kept for when a model won't load.
fn log_path(role: Role) -> Option<PathBuf> {
    let dir = super::location::data_dir()?.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let name = match role {
        Role::Chat => "llama-chat.log",
        Role::Embedding => "llama-embedding.log",
    };
    // Tests keep their own, so they don't overwrite the app's.
    Some(dir.join(if cfg!(test) { format!("test-{name}") } else { name.to_string() }))
}

/// Where each server runs now: (chat on the card, embeddings on the card).
/// Worked out from this computer's card and the chat model in use, since
/// every user's setup differs: the embeddings go on the card only when it
/// still holds the whole chat model next to them, so they never slow chat
/// down by pushing part of it onto the processor.
async fn placement() -> (bool, bool) {
    if processor_only() {
        return (false, false);
    }
    let card = main_card().await;
    let mib = card.as_ref().map_or(0, |c| c.mib);
    (card.is_some(), embeddings_fit(mib, chat_model_mib()))
}

/// The graphics card Efitra runs models on.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    /// llama.cpp's name for it ("Vulkan0"), for `--device`.
    pub device: String,
    pub name: String,
    pub mib: u32,
    /// Other cards are listed too, so the device must be named: llama.cpp
    /// would otherwise spread a model over all of them.
    pub several: bool,
}

pub async fn main_card() -> Option<Card> {
    pick_card(&gpus().await)
}

/// The card with the most memory, a dedicated one before the graphics
/// built into the processor: those report part of the system memory as
/// their own, so they can look bigger than they are.
fn pick_card(lines: &[String]) -> Option<Card> {
    let cards: Vec<Card> = lines
        .iter()
        .filter_map(|line| {
            let (device, rest) = line.split_once(": ")?;
            let name = rest[..rest.rfind('(')?].trim().to_string();
            Some(Card { device: device.trim().to_string(), name, mib: total_mib(line)?, several: lines.len() > 1 })
        })
        .collect();
    let dedicated = cards.iter().filter(|c| !integrated(&c.name)).max_by_key(|c| c.mib);
    dedicated.or_else(|| cards.iter().max_by_key(|c| c.mib)).cloned()
}

/// Graphics built into the processor, by their usual names.
fn integrated(name: &str) -> bool {
    let n = name.to_lowercase();
    ["uhd graphics", "hd graphics", "iris", "radeon(tm) graphics", "radeon graphics", "radeon vega", "vega 8", "vega 11"]
        .iter()
        .any(|k| n.contains(k))
}

fn embeddings_fit(card_mib: u32, chat_model_mib: u32) -> bool {
    card_mib >= GPU_MARGIN_MIB + EMBED_GPU_MIB + chat_model_mib + CHAT_EXTRA_MIB
}

/// Size of the chat model's file in MiB. Before one is picked, the largest
/// downloaded one, so the embeddings never take room a model could need.
fn chat_model_mib() -> u32 {
    let mib = |p: &Path| std::fs::metadata(p).map(|m| (m.len() >> 20) as u32).unwrap_or(0);
    let chosen = CHAT_MODEL.lock().unwrap().clone();
    if let Some(path) = chosen.as_deref().and_then(super::models::model_path) {
        return mib(&path);
    }
    let embedding = super::models::model_path(super::models::EMBEDDING.tag);
    super::models::gguf_dir()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "gguf") && Some(p) != embedding.as_ref())
        .map(|p| mib(&p))
        .max()
        .unwrap_or(0)
}

async fn wanted_on_gpu(role: Role) -> bool {
    let (chat, embed) = placement().await;
    match role {
        Role::Chat => chat,
        Role::Embedding => embed,
    }
}

/// The card's memory in "Vulkan0: NVIDIA GeForce GTX 1070 (8281 MiB, 7508 MiB free)".
fn total_mib(card: &str) -> Option<u32> {
    let inside = &card[card.rfind('(')? + 1..];
    inside.split(" MiB").next()?.trim().parse().ok()
}

/// `ctx` 0 lets llama.cpp choose the largest context that fits (chat only).
/// `gpu`: this server goes on the graphics card; `embed_gpu`: the
/// embeddings do, so the chat model leaves room for them.
fn args(role: Role, model: &Path, port: u16, ctx: u32, gpu: bool, embed_gpu: bool, card: Option<&Card>) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-m".into(),
        model.to_string_lossy().into_owned(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        // One conversation at a time, so it gets the whole context.
        "-np".into(),
        "1".into(),
        "--no-webui".into(),
    ];
    if ctx > 0 {
        a.extend(["-c".to_string(), ctx.to_string()]);
    }
    match role {
        Role::Chat => {
            a.extend(
                [
                    // An 8-bit attention cache halves its memory for a
                    // longer context (needs flash attention).
                    "-fa", "on", "-ctk", "q8_0", "-ctv", "q8_0",
                    // Efitra sends no images to the local model.
                    "--no-mmproj",
                ]
                .map(String::from),
            );
            if let Some(card) = card.filter(|_| gpu) {
                a.extend(["--device".to_string(), card.device.clone()]);
            }
            if gpu {
                // llama.cpp fits the model to the graphics memory: first the
                // context, if not given, down to the smallest Efitra uses,
                // then the layers, the rest running on the CPU (a model too
                // big for the card is slow, but runs).
                a.extend(["-fit", "on", "-fitc", "4096"].map(String::from));
                let margin = GPU_MARGIN_MIB + if embed_gpu { EMBED_GPU_MIB } else { 0 };
                a.extend(["-fitt".to_string(), margin.to_string()]);
            } else {
                a.extend(["--device", "none"].map(String::from));
            }
        }
        Role::Embedding => {
            a.push("--embedding".into());
            if let Some(card) = card.filter(|_| gpu) {
                a.extend(["--device".to_string(), card.device.clone()]);
            }
            if gpu {
                a.extend(["-ngl", "99", "-fa", "on", "-fit", "off"].map(String::from));
            } else {
                a.extend(["--device", "none"].map(String::from));
            }
            // A text is embedded in one pass, so a batch must hold the
            // longest one (the default 512 tokens is less than a chunk).
            a.extend(["-b".to_string(), ctx.to_string(), "-ub".to_string(), ctx.to_string()]);
        }
    }
    a
}

/// Puts a server in a job object that ends its processes when its last
/// handle closes, which Windows does when Efitra exits in any way, a crash
/// included: a model left running would hold gigabytes of memory. (On a Mac
/// there is no such thing: see `leftovers`.)
#[cfg(windows)]
fn die_with_efitra(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // Created once and never closed: Windows closes it with Efitra.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job as usize
    });
    // SAFETY: both handles are valid; a failure only loses the clean-up.
    unsafe {
        AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
    }
}

/// The last lines the server wrote, to explain a failed start.
fn log_tail(role: Role) -> String {
    let Some(text) = log_path(role).and_then(|p| std::fs::read_to_string(p).ok()) else { return String::new() };
    let lines: Vec<&str> = text.lines().rev().take(5).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join("\n")
}

async fn start(role: Role, model_name: &str, model: &Path, ctx: u32) -> Result<Running, String> {
    let (chat_gpu, embed_gpu) = placement().await;
    let mut running = match role {
        Role::Chat => start_on(role, model_name, model, ctx, chat_gpu, embed_gpu).await?,
        Role::Embedding if embed_gpu => match start_on(role, model_name, model, ctx, true, true).await {
            Ok(r) => r,
            // The card is full (another app, a big chat model): the CPU
            // is slower but always works.
            Err(e) => {
                eprintln!("Embeddings couldn't start on the graphics card, using the processor: {e}");
                start_on(role, model_name, model, ctx, false, true).await?
            }
        },
        Role::Embedding => start_on(role, model_name, model, ctx, false, false).await?,
    };
    running.gpu = if role == Role::Chat { chat_gpu } else { embed_gpu };
    check_model_later(role, model_name, model);
    Ok(running)
}

/// Checks the model file against the SHA-256 it was downloaded with, in
/// the background once it runs (see integrity::check_model). A file that
/// differs (damaged, or swapped for another model) is stopped and removed,
/// so it's downloaded again, like PII-Tracer's.
fn check_model_later(role: Role, model_name: &str, model: &Path) {
    let Some(spec) = super::models::find(model_name) else { return };
    let path = model.to_path_buf();
    tokio::spawn(async move {
        let file = path.clone();
        let ok = tokio::task::spawn_blocking(move || super::integrity::check_model(&file, &spec.sha256))
            .await
            .unwrap_or(true);
        if ok {
            return;
        }
        eprintln!("{} differs from the file that was downloaded: removed.", path.display());
        let mut slot = server(role).lock().await;
        if slot.as_ref().is_some_and(|r| r.model_path == path) {
            *slot = None;
        }
        drop(slot);
        let _ = std::fs::remove_file(&path);
    });
}

/// `launch`, once more on a new port if another program took the one picked
/// between choosing it and the server opening it (`free_port` can't hold it).
async fn start_on(role: Role, model_name: &str, model: &Path, ctx: u32, gpu: bool, embed_gpu: bool) -> Result<Running, String> {
    match launch(role, model_name, model, ctx, gpu, embed_gpu).await {
        Err(e) if e.contains("bind") => launch(role, model_name, model, ctx, gpu, embed_gpu).await,
        other => other,
    }
}

async fn launch(role: Role, model_name: &str, model: &Path, ctx: u32, gpu: bool, embed_gpu: bool) -> Result<Running, String> {
    let exe = server_exe().ok_or("Efitra's local model runtime (llama.cpp) isn't installed.")?;
    if let Some(dir) = exe.parent() {
        super::integrity::check_llama(dir)?;
    }
    let port = free_port()?;
    let key = uuid::Uuid::new_v4().simple().to_string();
    let mut cmd = Command::new(exe);
    // The key goes in the environment, not the command line: a command
    // line shows in Task Manager and to any program that lists processes.
    let card = if gpu { main_card().await.filter(|c| c.several) } else { None };
    cmd.args(args(role, model, port, ctx, gpu, embed_gpu, card.as_ref()))
        .env("LLAMA_API_KEY", &key)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    match log_path(role).and_then(|p| std::fs::File::create(p).ok()) {
        Some(log) => cmd.stderr(log),
        None => cmd.stderr(Stdio::null()),
    };
    #[cfg(windows)]
    {
        // No console window flashing up next to Efitra.
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl is async-signal-safe, as pre_exec requires.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
    }
    let child = cmd.spawn().map_err(|e| format!("The local model runtime couldn't start: {e}"))?;
    #[cfg(windows)]
    die_with_efitra(&child);
    #[cfg(target_os = "macos")]
    leftovers::record(role, child.id());
    let mut running = Running {
        child,
        endpoint: Endpoint { base_url: format!("http://127.0.0.1:{port}"), key, model: model_name.into(), ctx },
        gpu,
        model_path: model.to_path_buf(),
        #[cfg(target_os = "macos")]
        role,
    };

    // Ready when /health says so (it answers 503 while the model loads).
    let client = reqwest::Client::new();
    let started = Instant::now();
    loop {
        if let Ok(Some(status)) = running.child.try_wait() {
            return Err(format!("The local model stopped while loading ({status}).\n{}", log_tail(role)));
        }
        let ok = client
            .get(format!("{}/health", running.endpoint.base_url))
            .timeout(Duration::from_secs(2))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if ok {
            // The context it really has (chosen by llama.cpp when not given).
            if let Ok(props) = client
                .get(format!("{}/props", running.endpoint.base_url))
                .bearer_auth(&running.endpoint.key)
                .timeout(Duration::from_secs(5))
                .send()
                .await
            {
                if let Ok(v) = props.json::<serde_json::Value>().await {
                    if let Some(n) = v["default_generation_settings"]["n_ctx"].as_u64() {
                        running.endpoint.ctx = n as u32;
                    }
                }
            }
            return Ok(running);
        }
        if started.elapsed() > START_TIMEOUT {
            return Err(format!("The local model took too long to load.\n{}", log_tail(role)));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// A server running `model_name` with at least `ctx` of context, started or
/// restarted as needed.
pub async fn ensure(role: Role, model_name: &str, ctx: u32) -> Result<Endpoint, String> {
    if role == Role::Chat {
        set_chat_model(model_name);
    }
    let mut slot = server(role).lock().await;
    if let Some(r) = slot.as_mut() {
        let alive = matches!(r.child.try_wait(), Ok(None));
        // Started on the card and the user has since chosen the processor
        // (or the other way round): restart it where it now belongs.
        let moved = r.gpu != wanted_on_gpu(role).await;
        if alive && !moved && r.endpoint.model == model_name && r.endpoint.ctx >= ctx {
            return Ok(r.endpoint.clone());
        }
    }
    // Stop the old one first: two models at once may not fit.
    *slot = None;
    let path = super::models::model_path(model_name)
        .ok_or_else(|| format!("The model \"{model_name}\" isn't downloaded yet."))?;
    let running = start(role, model_name, &path, ctx).await?;
    let endpoint = running.endpoint.clone();
    *slot = Some(running);
    Ok(endpoint)
}

/// Starts the chat server on `model_name` with the largest context that
/// fits in graphics memory (llama.cpp's `--fit`), replacing a running one.
pub async fn start_fitted(model_name: &str) -> Result<Endpoint, String> {
    set_chat_model(model_name);
    let mut slot = server(Role::Chat).lock().await;
    *slot = None;
    let path = super::models::model_path(model_name)
        .ok_or_else(|| format!("The model \"{model_name}\" isn't downloaded yet."))?;
    let running = start(Role::Chat, model_name, &path, 0).await?;
    let endpoint = running.endpoint.clone();
    *slot = Some(running);
    Ok(endpoint)
}

/// Graphics cards llama.cpp can use ("Vulkan0: NVIDIA GeForce GTX 1070
/// (8281 MiB, 7508 MiB free)"), none on a computer without one. Asked once
/// per launch: cards don't come and go while Efitra runs.
pub async fn gpus() -> Vec<String> {
    static CARDS: tokio::sync::OnceCell<Vec<String>> = tokio::sync::OnceCell::const_new();
    CARDS.get_or_init(list_devices).await.clone()
}

async fn list_devices() -> Vec<String> {
    let Some(exe) = server_exe() else { return Vec::new() };
    if exe.parent().is_some_and(|dir| super::integrity::check_llama(dir).is_err()) {
        return Vec::new();
    }
    let out = tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(exe);
        cmd.arg("--list-devices").stdin(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.output()
    })
    .await;
    let Ok(Ok(out)) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    text.lines()
        .skip_while(|l| !l.starts_with("Available devices"))
        .skip(1)
        .filter(|l| l.starts_with(' ') && l.contains(':'))
        .map(|l| l.trim().to_string())
        .collect()
}

/// The running server, if any, without starting one.
pub async fn current(role: Role) -> Option<Endpoint> {
    let mut slot = server(role).lock().await;
    let r = slot.as_mut()?;
    matches!(r.child.try_wait(), Ok(None)).then(|| r.endpoint.clone())
}

pub async fn stop(role: Role) {
    *server(role).lock().await = None;
}

/// When Efitra quits.
pub fn stop_all() {
    for role in [Role::Chat, Role::Embedding] {
        if let Ok(mut slot) = server(role).try_lock() {
            *slot = None;
        }
    }
    // A server busy starting (its slot locked) is ended by its id.
    #[cfg(target_os = "macos")]
    leftovers::end_all();
}

/// Tests that start the chat server take turns: there is one per process.
#[cfg(test)]
pub(crate) static CHAT_TEST_LOCK: Mutex<()> = Mutex::const_new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dedicated_card_is_picked_over_built_in_graphics() {
        let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let one = pick_card(&lines(&["Vulkan0: NVIDIA GeForce GTX 1070 (8281 MiB, 7508 MiB free)"])).unwrap();
        assert_eq!((one.device.as_str(), one.name.as_str(), one.mib, one.several), ("Vulkan0", "NVIDIA GeForce GTX 1070", 8281, false));
        // A laptop: the built-in graphics report more (shared) memory.
        let laptop = pick_card(&lines(&[
            "Vulkan0: Intel(R) UHD Graphics 630 (16243 MiB, 15000 MiB free)",
            "Vulkan1: NVIDIA GeForce RTX 3050 Laptop GPU (4096 MiB, 3900 MiB free)",
        ]))
        .unwrap();
        assert_eq!((laptop.device.as_str(), laptop.mib, laptop.several), ("Vulkan1", 4096, true));
        // Built-in graphics only: still used.
        let igpu = pick_card(&lines(&["Vulkan0: AMD Radeon(TM) Graphics (8192 MiB, 7000 MiB free)"])).unwrap();
        assert_eq!(igpu.device, "Vulkan0");
        assert!(pick_card(&[]).is_none());
    }

    #[test]
    fn the_card_is_named_only_when_there_are_several() {
        let card = Card { device: "Vulkan1".into(), name: "RTX".into(), mib: 4096, several: true };
        let a = args(Role::Chat, Path::new("m.gguf"), 1, 0, true, false, Some(&card));
        assert!(a.windows(2).any(|w| w[0] == "--device" && w[1] == "Vulkan1"), "{a:?}");
        let a = args(Role::Chat, Path::new("m.gguf"), 1, 0, true, false, None);
        assert!(!a.contains(&"--device".to_string()), "{a:?}");
        // On the processor: "--device none" as before.
        let a = args(Role::Embedding, Path::new("e.gguf"), 1, 8192, false, false, Some(&card));
        assert!(a.windows(2).any(|w| w[0] == "--device" && w[1] == "none"), "{a:?}");
    }

    #[test]
    fn embeddings_go_on_the_card_only_next_to_the_whole_chat_model() {
        // Qwen 3.5 4B (2.6 GB file): needs 1 + 2 + 2.6 + 1 GB.
        assert!(embeddings_fit(8192, 2650));
        assert!(!embeddings_fit(6144, 2650));
        // A 7 GB model on the same 8 GB card: chat keeps the card.
        assert!(!embeddings_fit(8192, 7000));
        assert!(embeddings_fit(12288, 7000));
    }

    #[test]
    fn reads_the_cards_memory() {
        assert_eq!(total_mib("Vulkan0: NVIDIA GeForce GTX 1070 (8281 MiB, 7508 MiB free)"), Some(8281));
        assert_eq!(total_mib("Vulkan1: Intel(R) UHD Graphics (Intel) (4096 MiB, 4000 MiB free)"), Some(4096));
        assert_eq!(total_mib("no memory listed"), None);
    }

    async fn on_gpu(role: Role) -> Option<bool> {
        server(role).lock().await.as_ref().map(|r| r.gpu)
    }

    /// Both servers follow the Settings choice (needs the runtime, a
    /// graphics card of 6 GB or more, and the dev models).
    #[tokio::test]
    #[ignore]
    async fn servers_follow_the_choice() {
        let _turn = CHAT_TEST_LOCK.lock().await;
        let embed = super::super::models::EMBEDDING.tag;
        set_processor_only(false);
        ensure(Role::Embedding, embed, 8192).await.unwrap();
        ensure(Role::Chat, "qwen3.5:4b", 4096).await.unwrap();
        assert_eq!((on_gpu(Role::Chat).await, on_gpu(Role::Embedding).await), (Some(true), Some(true)));

        set_processor_only(true);
        let cpu_chat = ensure(Role::Chat, "qwen3.5:4b", 4096).await.unwrap();
        ensure(Role::Embedding, embed, 8192).await.unwrap();
        assert_eq!((on_gpu(Role::Chat).await, on_gpu(Role::Embedding).await), (Some(false), Some(false)));
        // Staying on the same choice keeps the running server.
        assert_eq!(ensure(Role::Chat, "qwen3.5:4b", 4096).await.unwrap().base_url, cpu_chat.base_url);

        set_processor_only(false);
        ensure(Role::Embedding, embed, 8192).await.unwrap();
        assert_eq!(on_gpu(Role::Embedding).await, Some(true));
        stop(Role::Chat).await;
        stop(Role::Embedding).await;
    }

    /// Starts the chat server on the dev machine's model and asks it
    /// something (needs the runtime and qwen3.5:4b in the models folder).
    #[tokio::test]
    #[ignore]
    async fn starts_and_answers() {
        let _turn = CHAT_TEST_LOCK.lock().await;
        let ep = ensure(Role::Chat, "qwen3.5:4b", 4096).await.unwrap();
        let resp: serde_json::Value = reqwest::Client::new()
            .post(format!("{}/v1/chat/completions", ep.base_url))
            .bearer_auth(&ep.key)
            .json(&serde_json::json!({
                "messages": [{ "role": "user", "content": "Reply with the word ok." }],
                "chat_template_kwargs": { "enable_thinking": false },
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(resp["choices"][0]["message"]["content"].as_str().unwrap().to_lowercase().contains("ok"));
        // A smaller context reuses it; another size above restarts it.
        assert_eq!(ensure(Role::Chat, "qwen3.5:4b", 2048).await.unwrap().base_url, ep.base_url);
        assert_ne!(ensure(Role::Chat, "qwen3.5:4b", 8192).await.unwrap().base_url, ep.base_url);
        stop(Role::Chat).await;
        assert!(current(Role::Chat).await.is_none());
    }
}
