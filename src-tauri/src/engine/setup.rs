//! The first-run downloads: the chat model the user picked, the document
//! search model, then PII-Tracer for Private mode. One after the other, in
//! the background: the chat opens once the first two are in, and Private
//! mode finishes meanwhile.
//!
//! What was asked for is written to `setup.json` in the models folder until
//! everything is in, so closing Efitra halfway carries on at the next
//! launch (each download resumes where it stopped). Cancel forgets it.

use super::models;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum PartId {
    Chat,
    Search,
    Private,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum PartState {
    Waiting,
    Downloading,
    /// Downloaded, checking the file.
    Checking,
    Done,
    Failed,
}

#[derive(Serialize, Clone, Debug)]
pub struct Part {
    pub id: PartId,
    /// The model's tag (the chat model's is shown by name).
    pub model: String,
    pub completed: u64,
    pub total: u64,
    pub state: PartState,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Status {
    pub parts: Vec<Part>,
    pub running: bool,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Plan {
    chat: Option<String>,
}

static STATUS: Mutex<Status> = Mutex::new(Status { parts: Vec::new(), running: false, error: None });
/// The file downloading now, so Cancel can stop it.
static CURRENT: Mutex<Option<String>> = Mutex::new(None);
/// Set by Cancel, so a press between two files (when nothing is
/// downloading) still stops the next one from starting.
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// The lock, even if a thread panicked while holding it: the status is
/// plain data, still usable.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn status() -> Status {
    lock(&STATUS).clone()
}

/// The files of a part, as model tags.
fn files(id: PartId, chat: &str) -> Vec<String> {
    match id {
        PartId::Chat => vec![chat.to_string()],
        PartId::Search => vec![models::EMBEDDING.tag.to_string()],
        PartId::Private => models::PII_TRACER.iter().map(|p| p.0.to_string()).collect(),
    }
}

fn size(tag: &str) -> u64 {
    models::find(tag).map(|m| m.size).unwrap_or(0)
}

pub fn installed(id: PartId, chat: &str) -> bool {
    match id {
        // The installer puts it next to efitra.exe, see models::pii_tracer_files.
        PartId::Private => models::pii_tracer_files().is_some(),
        _ => files(id, chat).iter().all(|t| models::model_path(t).is_some()),
    }
}

fn plan_path() -> Option<std::path::PathBuf> {
    Some(models::gguf_dir()?.join("setup.json"))
}

fn forget_plan() {
    if let Some(p) = plan_path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Starts the downloads still missing (`chat`: the picked model, None when
/// one is already there). Returns at once; `emit` gets the status as it
/// changes. Err before anything starts: unknown model, not enough disk.
pub fn start(chat: Option<String>, emit: impl Fn(&Status) + Send + Sync + 'static) -> Result<(), String> {
    if let Some(tag) = &chat {
        if models::catalog_model(tag).is_none() {
            return Err(format!("\"{tag}\" isn't one of Efitra's models."));
        }
    }
    let chat_tag = chat.clone().unwrap_or_default();
    let mut ids = Vec::new();
    if chat.is_some() && !installed(PartId::Chat, &chat_tag) {
        ids.push(PartId::Chat);
    }
    for id in [PartId::Search, PartId::Private] {
        if !installed(id, &chat_tag) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        forget_plan();
        return Ok(());
    }
    run(ids, chat, true, emit)
}

/// At launch: if document search or Private mode's checker is missing
/// (deleted, or the installer couldn't fetch it during an update),
/// downloads it again in the background. The installer normally puts both
/// in; this is the safety net.
pub fn ensure_installed(emit: impl Fn(&Status) + Send + Sync + 'static) {
    // No chat model yet: the first-run screen opens and fetches them with
    // the chat model.
    let first_run = !models::CATALOG.iter().any(|m| models::model_path(m.tag).is_some())
        && !models::custom_models().iter().any(|m| models::model_path(&m.tag).is_some());
    if first_run || lock(&STATUS).running {
        return;
    }
    let ids: Vec<PartId> = [PartId::Search, PartId::Private].into_iter().filter(|&id| !installed(id, "")).collect();
    if ids.is_empty() {
        return;
    }
    if let Err(e) = run(ids, None, false, emit) {
        eprintln!("Model download: {e}");
    }
}

/// Downloads `ids` one after the other. `keep_plan`: remember them in
/// setup.json until done (first run), so the next launch carries on.
fn run(ids: Vec<PartId>, chat: Option<String>, keep_plan: bool, emit: impl Fn(&Status) + Send + Sync + 'static) -> Result<(), String> {
    let chat_tag = chat.clone().unwrap_or_default();

    {
        let mut st = lock(&STATUS);
        if st.running {
            return Ok(());
        }
        let parts: Vec<Part> = ids
            .iter()
            .map(|&id| Part {
                id,
                model: if id == PartId::Chat { chat_tag.clone() } else { String::new() },
                completed: 0,
                total: files(id, &chat_tag).iter().map(|t| size(t)).sum(),
                state: PartState::Waiting,
            })
            .collect();
        // Room for everything plus 1 GB, so the disk isn't left full.
        let needed: u64 = parts.iter().map(|p| p.total).sum::<u64>() + (1 << 30);
        if let Some(free) = models::gguf_dir().as_deref().and_then(models::free_space) {
            if free < needed {
                let gb = |b: u64| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64);
                return Err(format!(
                    "Not enough free disk space: Efitra needs {} and the disk has {} free. Free up some space and try again.",
                    gb(needed),
                    gb(free)
                ));
            }
        }
        *st = Status { parts, running: true, error: None };
        CANCELLED.store(false, Ordering::SeqCst);
    }
    if let Some(p) = plan_path().filter(|_| keep_plan) {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, serde_json::to_string(&Plan { chat: chat.clone() }).unwrap());
    }
    emit(&status());

    tauri::async_runtime::spawn(async move {
        let update = |f: &dyn Fn(&mut Status)| {
            let mut st = lock(&STATUS);
            f(&mut st);
        };
        for (i, &id) in ids.iter().enumerate() {
            let mut offset = 0;
            for tag in files(id, &chat_tag) {
                if CANCELLED.load(Ordering::SeqCst) {
                    update(&|st| st.running = false);
                    emit(&status());
                    return;
                }
                *lock(&CURRENT) = Some(tag.clone());
                let result = models::download(&tag, |p| {
                    update(&|st| {
                        st.parts[i].completed = offset + p.completed;
                        st.parts[i].state = if p.finishing { PartState::Checking } else { PartState::Downloading };
                    });
                    emit(&status());
                })
                .await;
                *lock(&CURRENT) = None;
                if let Err(e) = result {
                    let cancelled = e == models::CANCELLED;
                    update(&|st| {
                        st.running = false;
                        if !cancelled {
                            st.parts[i].state = PartState::Failed;
                            st.error = Some(e.clone());
                        }
                    });
                    emit(&status());
                    return;
                }
                offset += size(&tag);
            }
            update(&|st| {
                st.parts[i].completed = st.parts[i].total;
                st.parts[i].state = PartState::Done;
            });
            emit(&status());
        }
        if keep_plan {
            forget_plan();
        }
        update(&|st| st.running = false);
        emit(&status());
    });
    Ok(())
}

/// Stops the downloads and forgets them (what's in is kept, and a later
/// start carries on from there).
pub fn cancel() {
    CANCELLED.store(true, Ordering::SeqCst);
    forget_plan();
    if let Some(tag) = lock(&CURRENT).clone() {
        models::cancel(&tag);
    }
}

/// At launch: carries on with downloads a closed Efitra left unfinished.
pub fn resume_if_planned(emit: impl Fn(&Status) + Send + Sync + 'static) {
    let Some(plan) = plan_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Plan>(&s).ok())
    else {
        return;
    };
    if let Err(e) = start(plan.chat, emit) {
        eprintln!("First-run downloads: {e}");
    }
}

/// While Private mode's checker is still downloading, what Private mode
/// says instead of answering.
pub fn private_waiting_message() -> Option<String> {
    let st = lock(&STATUS);
    let part = st.parts.iter().find(|p| p.id == PartId::Private && p.state != PartState::Done)?;
    if !st.running {
        return None;
    }
    let pct = if part.total > 0 { part.completed * 100 / part.total } else { 0 };
    Some(format!(
        "Private mode is getting ready ({pct} %): its privacy checker is still downloading. Use Closed mode meanwhile, or try again in a few minutes."
    ))
}
