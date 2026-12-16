//! Settings > Models > "Download more models": Efitra's own short list of
//! local models, and downloading (with progress, Cancel and resume) and
//! removing them. Which ones suit this computer is decided on the page,
//! with the same memory guide as Settings > Hardware.
//!
//! Each model is one GGUF file, pinned to a commit of a Hugging Face repo
//! and checked against its SHA-256 before it's used. Efitra keeps them in
//! its own folder: models an earlier Ollama install downloaded are left
//! where they are (llama.cpp can't reliably read Ollama's files anyway).

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::AsyncWriteExt;
use tokio::sync::Notify;

pub struct CatalogModel {
    /// Efitra's id for the model, e.g. "qwen3.5:4b": the Ollama tag it had
    /// before llama.cpp, kept so saved choices and context sizes still apply.
    pub tag: &'static str,
    /// Shown to the user.
    pub name: &'static str,
    /// Key for the one-line "good for" note (frontend text).
    pub note: &'static str,
    /// Size in billions of parameters, what the memory guide goes by.
    pub params: f32,
    /// Download size in bytes.
    pub size: u64,
    /// Can be shown as "Recommended". Only the family Efitra's prompts were
    /// tuned and tested on.
    pub recommendable: bool,
    /// Where the GGUF file comes from: a Hugging Face repo pinned to one
    /// commit, and the file's SHA-256, checked after download.
    pub repo: &'static str,
    pub revision: &'static str,
    pub file: &'static str,
    pub sha256: &'static str,
}

/// What downloading and running a model needs: one of the list, or one the
/// user added by its Hugging Face name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub tag: String,
    pub repo: String,
    pub revision: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    /// A folder of the models folder the file goes in (PII-Tracer's files
    /// sit together in `pii-tracer`). None: the models folder itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

impl ModelSpec {
    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.repo, self.revision, self.file)
    }

    /// Where the file goes, inside the models folder.
    pub fn local_file(&self) -> std::path::PathBuf {
        match &self.folder {
            Some(folder) => std::path::Path::new(folder).join(&self.file),
            None => self.file.clone().into(),
        }
    }
}

impl From<&CatalogModel> for ModelSpec {
    fn from(m: &CatalogModel) -> Self {
        ModelSpec {
            tag: m.tag.into(),
            repo: m.repo.into(),
            revision: m.revision.into(),
            file: m.file.into(),
            sha256: m.sha256.into(),
            size: m.size,
            folder: None,
        }
    }
}

macro_rules! model {
    ($tag:expr, $name:expr, $note:expr, $params:expr, $rec:expr, $repo:expr, $rev:expr, $file:expr, $sha:expr, $size:expr) => {
        CatalogModel {
            tag: $tag, name: $name, note: $note, params: $params, size: $size, recommendable: $rec,
            repo: $repo, revision: $rev, file: $file, sha256: $sha,
        }
    };
}

/// Smallest first. Starts low on purpose: a computer with 8 GB of memory
/// or less should still have a few to choose from. All Q4_K_M, the
/// quantization Ollama used for these. From the publisher where it has its
/// own GGUF files (Mistral), else unsloth (2026-11-03).
/// Only Apache-2.0 models (Qwen, Ministral), so everything Efitra offers is
/// open source; Gemma and Llama (licences with usage rules) were dropped
/// 2026-11-09. People can still add any model from Hugging Face.
pub const CATALOG: &[CatalogModel] = &[
    model!("qwen3.5:0.8b", "Qwen 3.5 0.8B", "qwen", 0.8, true, "unsloth/Qwen3.5-0.8B-GGUF", "6ab461498e2023f6e3c1baea90a8f0fe38ab64d0",
        "Qwen3.5-0.8B-Q4_K_M.gguf", "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517", 532_517_120),
    model!("qwen3.5:2b", "Qwen 3.5 2B", "qwen", 2.0, true, "unsloth/Qwen3.5-2B-GGUF", "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        "Qwen3.5-2B-Q4_K_M.gguf", "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223", 1_280_835_840),
    model!("ministral-3:3b", "Ministral 3 3B", "mistral", 3.0, false, "mistralai/Ministral-3-3B-Instruct-2512-GGUF", "eb599d408350ea2bb60452cb86be7c7b2fc28227",
        "Ministral-3-3B-Instruct-2512-Q4_K_M.gguf", "9ed150d4367e68df0ac8e1540f6ddc65b42d0ee26378329d1ecbca60f93fc5f8", 2_147_023_008),
    model!("qwen3.5:4b", "Qwen 3.5 4B", "qwen", 4.0, true, "unsloth/Qwen3.5-4B-GGUF", "e87f176479d0855a907a41277aca2f8ee7a09523",
        "Qwen3.5-4B-Q4_K_M.gguf", "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4", 2_740_937_888),
    model!("ministral-3:8b", "Ministral 3 8B", "mistral", 8.0, false, "mistralai/Ministral-3-8B-Instruct-2512-GGUF", "0102285ad796bd99af90f58de616092e5630e970",
        "Ministral-3-8B-Instruct-2512-Q4_K_M.gguf", "33e7a72cf5e6e2cfc2f2847075acc013d68bba023e35310cef86b5cf8fdca761", 5_198_911_904),
    model!("qwen3.5:9b", "Qwen 3.5 9B", "qwen", 9.0, true, "unsloth/Qwen3.5-9B-GGUF", "3885219b6810b007914f3a7950a8d1b469d598a5",
        "Qwen3.5-9B-Q4_K_M.gguf", "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8", 5_680_522_464),
    model!("ministral-3:14b", "Ministral 3 14B", "mistral", 14.0, false, "mistralai/Ministral-3-14B-Instruct-2512-GGUF", "74fac473c43357d7fb2671713608183cc72496d0",
        "Ministral-3-14B-Instruct-2512-Q4_K_M.gguf", "824e0f3373e69b84f2cae46fdcb9bd1ebc6ab3bfc7acc125d818b7b8178cc613", 8_239_593_024),
    model!("qwen3.5:27b", "Qwen 3.5 27B", "qwen", 27.0, true, "unsloth/Qwen3.5-27B-GGUF", "3221f178a6b842d04f1fb42f1c413534adcc0a6a",
        "Qwen3.5-27B-Q4_K_M.gguf", "84b5f7f112156d63836a01a69dc3f11a6ba63b10a23b8ca7a7efaf52d5a2d806", 16_740_812_704),
];

/// The one embedding model, for document and journal search. Not in the
/// list above: it can't be chosen or removed.
pub const EMBEDDING: CatalogModel = model!("qwen3-embedding:0.6b", "Qwen3 Embedding 0.6B", "", 0.6, false,
    "Qwen/Qwen3-Embedding-0.6B-GGUF", "370f27d7550e0def9b39c1f16d3fbaa13aa67728",
    "Qwen3-Embedding-0.6B-Q8_0.gguf", "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439", 639_150_592);

/// PII-Tracer (Perplexity, MIT), the model that finds personal details in
/// Private mode, converted by Efitra to 8-bit ONNX and published on the
/// Malaloon Hugging Face page (the original is only in full precision).
/// Three files, downloaded on the first run into the `pii-tracer` folder:
/// (tag, file, SHA-256, size).
const PII_TRACER_REPO: &str = "malaloon/PII-Tracer-ONNX-Q8";
const PII_TRACER_REVISION: &str = "ee335f22355457c320fd270c1a80e05648c6be67";
const PII_TRACER_FOLDER: &str = "pii-tracer";
pub const PII_TRACER: [(&str, &str, &str, u64); 3] = [
    ("pii-tracer:model", "pii_tracer.onnx", "ab1fd2b4cb2dced8b32ef784d0e07559984fd641566ee12b7e608ee7c45c73d2", 4_054_418),
    ("pii-tracer:weights", "pii_tracer.onnx.data", "d93b74fd12582c084e790c11224e448fc277ffc5a5739df0ab035164d4d59d37", 675_624_576),
    ("pii-tracer:tokenizer", "tokenizer.json", "cae14d1c8dda080f23792355b0692b826bf1f1da3c86ebc1b37548a391cf6526", 11_422_936),
];

/// One of PII-Tracer's files, with its name, SHA-256 and size.
pub fn pii_tracer_spec(tag: &str) -> Option<ModelSpec> {
    let (tag, file, sha256, size) = PII_TRACER.iter().find(|p| p.0 == tag)?;
    Some(ModelSpec {
        tag: tag.to_string(),
        repo: PII_TRACER_REPO.into(),
        revision: PII_TRACER_REVISION.into(),
        file: file.to_string(),
        sha256: sha256.to_string(),
        size: *size,
        folder: Some(PII_TRACER_FOLDER.into()),
    })
}

pub fn catalog_model(tag: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.tag == tag).or((tag == EMBEDDING.tag).then_some(&EMBEDDING))
}

/// Efitra's own models folder (GGUF files). EFITRA_MODELS_DIR if set (development and
/// tests only); in a
/// development build, the folder set at build time in `.cargo/config.toml`
/// (the dev machine's C drive is full); else `models` in the data folder
/// (see location.rs: the user can move it).
pub fn gguf_dir() -> Option<std::path::PathBuf> {
    // Development and tests only: the shipped app never takes its files
    // from a folder named in the environment.
    #[cfg(any(debug_assertions, test))]
    if let Some(dir) = std::env::var_os("EFITRA_MODELS_DIR").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    #[cfg(debug_assertions)]
    if let Some(dir) = option_env!("EFITRA_DEV_MODELS_DIR") {
        return Some(dir.into());
    }
    super::location::data_dir().map(|d| d.join("models"))
}

/// Where the Windows installer puts PII-Tracer: `pii-tracer` next to
/// efitra.exe (see install_helper.rs).
pub fn installed_pii_tracer_dir() -> Option<std::path::PathBuf> {
    Some(super::location::install_dir()?.join(PII_TRACER_FOLDER))
}

/// Where the Windows installer puts the document search model: `search`
/// next to efitra.exe (see install_helper.rs).
pub fn installed_search_dir() -> Option<std::path::PathBuf> {
    Some(super::location::install_dir()?.join(SEARCH_FOLDER))
}

const SEARCH_FOLDER: &str = "search";

/// PII-Tracer, the model that finds personal details in Private mode (8-bit
/// ONNX, see engine::pii_tracer): its model file and tokenizer. Next to
/// efitra.exe first (the installer downloads it there), else the
/// `pii-tracer` folder of the models folder (development builds, installs
/// from before, or downloaded again by the app if it went missing). None
/// if it isn't in either.
pub fn pii_tracer_files() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let complete = |dir: std::path::PathBuf| {
        let (model, tokenizer) = (dir.join("pii_tracer.onnx"), dir.join("tokenizer.json"));
        (model.is_file() && dir.join("pii_tracer.onnx.data").is_file() && tokenizer.is_file()).then_some((model, tokenizer))
    };
    installed_pii_tracer_dir()
        .and_then(complete)
        .or_else(|| complete(gguf_dir()?.join(PII_TRACER_FOLDER)))
}

/// PII-Tracer's files in `dir` whose SHA-256 isn't the one pinned above
/// (damaged, or swapped for another model): a checker that finds nothing
/// mustn't pass for the real one. Checked before each use (seconds, on the
/// loading thread). A file that can't be read is left for the load to
/// report.
pub fn changed_pii_tracer_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut changed = Vec::new();
    for (_, file, sha256, size) in PII_TRACER {
        let path = dir.join(file);
        if std::fs::metadata(&path).map(|m| m.len()).ok() != Some(size) {
            if path.is_file() {
                changed.push(path);
            }
            continue;
        }
        if sha256_hex(&path).is_ok_and(|digest| digest != sha256) {
            changed.push(path);
        }
    }
    changed
}

/// What Private mode says after removing changed files (see above): the
/// next launch downloads them again, as for missing ones.
pub const PII_TRACER_CHANGED: &str = "Private mode is off: the privacy checker's files had changed since they were downloaded, so Efitra removed them. Restart Efitra to download them again.";

fn sha256_hex(path: &std::path::Path) -> std::io::Result<String> {
    super::integrity::sha256_hex(path)
}

/// A model of the list, or one the user added.
pub fn find(tag: &str) -> Option<ModelSpec> {
    catalog_model(tag)
        .map(ModelSpec::from)
        .or_else(|| pii_tracer_spec(tag))
        .or_else(|| custom_models().into_iter().find(|m| m.tag == tag))
}

/// The GGUF file of a model, if it's downloaded. The document search model
/// is looked for next to efitra.exe first (the installer downloads it
/// there), then in the models folder (development builds, or downloaded
/// again by the app if it went missing).
pub fn model_path(tag: &str) -> Option<std::path::PathBuf> {
    if tag == EMBEDDING.tag {
        if let Some(path) = installed_search_dir().map(|d| d.join(EMBEDDING.file)).filter(|p| p.is_file()) {
            return Some(path);
        }
    }
    let path = gguf_dir()?.join(find(tag)?.local_file());
    path.is_file().then_some(path)
}

// ── Models the user added by name ──
//
// Settings > Models > "Add a model by name" takes a Hugging Face repo with
// GGUF files ("unsloth/Phi-4-mini-instruct-GGUF", optionally ":Q8_0" for
// another quantization), the way Ollama took "phi4-mini:3.8b". The file is
// pinned like the listed ones and remembered in `custom_models.json` next
// to the models, so the list survives a reinstall of Efitra.

/// Quantization picked when the name doesn't give one, as for the list.
const DEFAULT_QUANT: &str = "Q4_K_M";

fn custom_list_path() -> Option<std::path::PathBuf> {
    Some(gguf_dir()?.join("custom_models.json"))
}

pub fn custom_models() -> Vec<ModelSpec> {
    custom_list_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<ModelSpec>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        // A file named "../x" would be downloaded or deleted outside the
        // models folder: such an entry is ignored.
        .filter(|m| inside_folder(&m.local_file()))
        .collect()
}

/// A plain relative path ("a/b.gguf"): no "..", no drive or root.
fn inside_folder(path: &std::path::Path) -> bool {
    use std::path::Component;
    path.components().count() > 0 && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn save_custom_models(list: &[ModelSpec]) -> Result<(), String> {
    let path = custom_list_path().ok_or("Efitra couldn't find its models folder.")?;
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(path, serde_json::to_string_pretty(list).unwrap()).map_err(|e| e.to_string())
}

/// "unsloth/Phi-4-mini-instruct-GGUF:Q8_0" as (repo, quantization). Also
/// takes the repo's address ("https://huggingface.co/...", "hf.co/...").
fn parse_hf_name(input: &str) -> Result<(String, String), String> {
    let s = input.trim();
    let s = ["https://huggingface.co/", "http://huggingface.co/", "huggingface.co/", "hf.co/"]
        .iter()
        .find_map(|p| s.strip_prefix(p))
        .unwrap_or(s);
    let (repo, quant) = match s.rsplit_once(':') {
        Some((r, q)) if !q.is_empty() => (r, q.to_string()),
        _ => (s.trim_end_matches(':'), DEFAULT_QUANT.to_string()),
    };
    let repo = repo.trim_end_matches('/');
    let ok = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    match repo.split_once('/') {
        Some((owner, name)) if ok(owner) && ok(name) => Ok((repo.to_string(), quant)),
        _ => Err(format!(
            "\"{}\" isn't a Hugging Face model name. It looks like \"unsloth/Phi-4-mini-instruct-GGUF\".",
            input.trim()
        )),
    }
}

/// The Efitra name of a model added from Hugging Face.
fn hf_tag(repo: &str, quant: &str) -> String {
    format!("hf.co/{}:{}", repo, quant.to_uppercase())
}

async fn hf_get(client: &reqwest::Client, url: String, repo: &str) -> Result<serde_json::Value, String> {
    let resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|_| "Efitra couldn't reach huggingface.co. Check your internet connection.".to_string())?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND || resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(format!("There is no public model called \"{repo}\" on huggingface.co."));
    }
    resp.json().await.map_err(|_| "huggingface.co sent an answer Efitra couldn't read.".to_string())
}

/// Looks a Hugging Face model up and picks its file: pinned to the repo's
/// current commit, with its checksum. Refuses what Efitra can't run or
/// download alone: gated repos, models split over several files.
pub async fn resolve_hf(input: &str) -> Result<ModelSpec, String> {
    let (repo, quant) = parse_hf_name(input)?;
    let client = reqwest::Client::new();
    let info = hf_get(&client, format!("https://huggingface.co/api/models/{repo}"), &repo).await?;
    if !matches!(info["gated"], serde_json::Value::Bool(false) | serde_json::Value::Null) {
        return Err(format!(
            "{repo} asks you to accept its terms on huggingface.co before downloading, which Efitra can't do for you. Pick another copy of the model."
        ));
    }
    let revision = info["sha"].as_str().ok_or("huggingface.co didn't say which version to download.")?.to_string();
    let tree = hf_get(&client, format!("https://huggingface.co/api/models/{repo}/tree/{revision}?recursive=true"), &repo).await?;
    let ggufs: Vec<&serde_json::Value> = tree
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|f| {
                    let path = f["path"].as_str().unwrap_or("").to_lowercase();
                    // The image part of a vision model isn't a model of its own.
                    path.ends_with(".gguf") && !path.contains("mmproj")
                })
                .collect()
        })
        .unwrap_or_default();
    if ggufs.is_empty() {
        return Err(format!("{repo} has no GGUF file, the format Efitra runs. Look for a copy of the model with \"GGUF\" in its name."));
    }
    let wanted = quant.to_lowercase();
    let matching: Vec<&&serde_json::Value> = ggufs
        .iter()
        .filter(|f| f["path"].as_str().unwrap_or("").to_lowercase().contains(&wanted))
        .collect();
    // A model split over several files ("-00001-of-00003") needs them all.
    let split = |f: &serde_json::Value| f["path"].as_str().unwrap_or("").contains("-of-0");
    let Some(file) = matching.iter().find(|f| !split(f)) else {
        if !matching.is_empty() {
            return Err(format!("{repo} splits its {quant} model over several files, which Efitra can't use yet. Pick a smaller one."));
        }
        let mut quants: Vec<String> = ggufs
            .iter()
            .filter_map(|f| {
                let name = f["path"].as_str()?.rsplit('/').next()?.trim_end_matches(".gguf");
                Some(name.rsplit(['-', '.']).next()?.to_string())
            })
            .collect();
        quants.sort();
        quants.dedup();
        return Err(format!("{repo} has no {quant} file. Add one of these after a colon, e.g. \"{repo}:{}\": {}", quants[0], quants.join(", ")));
    };
    let path = file["path"].as_str().unwrap_or_default();
    if !inside_folder(std::path::Path::new(path)) {
        return Err("huggingface.co gave a file name Efitra can't use.".to_string());
    }
    let (Some(sha256), Some(size)) = (file["lfs"]["oid"].as_str(), file["lfs"]["size"].as_u64()) else {
        return Err("huggingface.co didn't give the file's checksum.".to_string());
    };
    Ok(ModelSpec {
        tag: hf_tag(&repo, &quant),
        repo: repo.clone(),
        revision,
        // A file in a folder of the repo keeps the folder in Efitra's.
        file: path.to_string(),
        sha256: sha256.to_string(),
        size,
        folder: None,
    })
}

/// Makes a name typed in Settings downloadable: a model of the list as is,
/// a Hugging Face name looked up and remembered. Returns the model's tag.
pub async fn add_by_name(input: &str) -> Result<String, String> {
    let name = input.trim();
    if find(name).is_some() {
        return Ok(name.to_string());
    }
    let spec = resolve_hf(name).await?;
    let tag = spec.tag.clone();
    let mut list = custom_models();
    if !list.iter().any(|m| m.tag == tag) {
        list.push(spec);
        save_custom_models(&list)?;
    }
    Ok(tag)
}

/// Free space on the disk holding `path` (the disk whose mount point is the
/// longest match).
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let path = path.to_string_lossy().to_lowercase();
    disks
        .iter()
        .filter(|d| path.starts_with(&d.mount_point().to_string_lossy().to_lowercase()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
}

/// Downloads in progress, so Cancel can reach them.
fn running() -> &'static Mutex<HashMap<String, Arc<Notify>>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, Arc<Notify>>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

pub fn cancel(name: &str) {
    if let Some(n) = running().lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        n.notify_one();
    }
}

#[derive(Serialize, Clone)]
pub struct Progress {
    pub model: String,
    pub completed: u64,
    pub total: u64,
    /// Download done, Efitra is checking the file.
    pub finishing: bool,
}

pub const CANCELLED: &str = "cancelled";

/// Where a download in progress is written; kept after a Cancel or a lost
/// connection, so the next try carries on from there.
fn part_path(path: &std::path::Path) -> std::path::PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    path.with_file_name(name)
}

/// SHA-256 state of what's already in a file, read in the background.
async fn hash_file(path: std::path::PathBuf) -> Result<(Sha256, u64), String> {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        let mut hasher = Sha256::new();
        let mut file = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 1 << 20];
        let mut len = 0u64;
        loop {
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Ok((hasher, len));
            }
            hasher.update(&buf[..n]);
            len += n as u64;
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Downloads a model from the list into Efitra's models folder, calling
/// `on_progress` as it goes (at most a few times a second). Cancel stops it,
/// Err(CANCELLED) then. The file only takes its real name once its checksum
/// matches, so a broken download is never loaded.
pub async fn download(name: &str, on_progress: impl FnMut(Progress)) -> Result<(), String> {
    let model = find(name).ok_or_else(|| format!("Efitra can't download \"{}\": it isn't in its list.", name))?;
    let dir = gguf_dir().ok_or("Efitra couldn't find a folder for its models.")?;
    download_to(&dir.join(model.local_file()), &model, on_progress).await
}

/// Whether a file is complete and unchanged (its SHA-256 matches).
pub async fn file_matches(path: &std::path::Path, model: &ModelSpec) -> bool {
    if std::fs::metadata(path).map(|m| m.len()).ok() != Some(model.size) {
        return false;
    }
    match hash_file(path.to_path_buf()).await {
        Ok((hasher, _)) => hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == model.sha256,
        Err(_) => false,
    }
}

/// Downloads `model` to `path` (see `download`).
pub async fn download_to(path: &std::path::Path, model: &ModelSpec, mut on_progress: impl FnMut(Progress)) -> Result<(), String> {
    use futures_util::StreamExt;

    let name = model.tag.as_str();
    let path = path.to_path_buf();
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| format!("Efitra couldn't create its models folder: {e}"))?;
    }
    if path.is_file() {
        return Ok(());
    }

    let stop = Arc::new(Notify::new());
    {
        let mut map = running().lock().unwrap_or_else(|e| e.into_inner());
        if map.contains_key(name) {
            return Err(format!("{} is already downloading.", name));
        }
        map.insert(name.to_string(), stop.clone());
    }
    struct Done<'a>(&'a str);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            running().lock().unwrap_or_else(|e| e.into_inner()).remove(self.0);
        }
    }
    let _done = Done(name);

    let part = part_path(&path);
    let work = async {
        let progress = |completed, finishing| Progress { model: name.to_string(), completed, total: model.size, finishing };
        // Carry on from an earlier try: hash what's there, ask for the rest.
        let (mut hasher, mut have) = if part.is_file() {
            on_progress(progress(0, true));
            hash_file(part.clone()).await?
        } else {
            (Sha256::new(), 0)
        };
        if have > model.size {
            // Not this file: start over.
            let _ = tokio::fs::remove_file(&part).await;
            (hasher, have) = (Sha256::new(), 0);
        }
        if have < model.size {
            let mut request = super::http::client(super::http::DOWNLOAD).get(model.url());
            if have > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let resp = request
                .send()
                .await
                .map_err(|_| "Efitra couldn't reach huggingface.co. Check your internet connection.".to_string())?;
            let resumed = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
            if !resp.status().is_success() {
                return Err(format!("huggingface.co refused the download ({}).", resp.status()));
            }
            if have > 0 && !resumed {
                // The server sent the whole file again.
                (hasher, have) = (Sha256::new(), 0);
            }
            let mut file = tokio::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(have > 0)
                .truncate(have == 0)
                .open(&part)
                .await
                .map_err(|e| format!("Efitra couldn't write the model file: {e}"))?;
            let mut stream = resp.bytes_stream();
            let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| "The download was interrupted. Try again to carry on.".to_string())?;
                file.write_all(&chunk).await.map_err(|e| format!("Efitra couldn't write the model file: {e}"))?;
                hasher.update(&chunk);
                have += chunk.len() as u64;
                if last_emit.elapsed().as_millis() >= 250 {
                    last_emit = std::time::Instant::now();
                    on_progress(progress(have, false));
                }
            }
            file.flush().await.map_err(|e| e.to_string())?;
        }
        on_progress(progress(have, true));
        let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if have != model.size || digest != model.sha256 {
            let _ = tokio::fs::remove_file(&part).await;
            return Err("The downloaded file was damaged. Try again.".to_string());
        }
        tokio::fs::rename(&part, &path).await.map_err(|e| format!("Efitra couldn't save the model file: {e}"))?;
        Ok(())
    };

    tokio::select! {
        r = work => r,
        _ = stop.notified() => Err(CANCELLED.to_string()),
    }
}

/// Removes a model from this computer, and any unfinished download of it.
pub async fn delete(name: &str) -> Result<(), String> {
    let model = find(name).ok_or_else(|| format!("\"{}\" isn't one of Efitra's models.", name))?;
    let path = gguf_dir().ok_or("Efitra couldn't find its models folder.")?.join(model.local_file());
    // A running server keeps the file open, and Windows won't delete it then.
    if super::llama::current(super::llama::Role::Chat).await.is_some_and(|ep| ep.model == name) {
        super::llama::stop(super::llama::Role::Chat).await;
    }
    let _ = tokio::fs::remove_file(part_path(&path)).await;
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Efitra couldn't remove {}: {e}", model.tag)),
    }
    let list = custom_models();
    if list.iter().any(|m| m.tag == name) {
        save_custom_models(&list.into_iter().filter(|m| m.tag != name).collect::<Vec<_>>())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hugging_face_names() {
        let ok = |s: &str| parse_hf_name(s).unwrap();
        assert_eq!(ok("unsloth/Phi-4-mini-instruct-GGUF"), ("unsloth/Phi-4-mini-instruct-GGUF".into(), "Q4_K_M".into()));
        assert_eq!(ok(" hf.co/bartowski/x-GGUF:q8_0 "), ("bartowski/x-GGUF".into(), "q8_0".into()));
        assert_eq!(ok("https://huggingface.co/a/b/"), ("a/b".into(), "Q4_K_M".into()));
        assert!(parse_hf_name("phi4-mini:3.8b").is_err());
        assert!(parse_hf_name("a/b/c").is_err());
        assert_eq!(hf_tag("a/b", "q8_0"), "hf.co/a/b:Q8_0");
    }

    /// Looks up real repos (needs the internet).
    #[tokio::test]
    #[ignore]
    async fn resolves_hugging_face_models() {
        let spec = resolve_hf("unsloth/Phi-4-mini-instruct-GGUF").await.unwrap();
        assert_eq!(spec.tag, "hf.co/unsloth/Phi-4-mini-instruct-GGUF:Q4_K_M");
        assert!(spec.file.ends_with("Q4_K_M.gguf") && spec.sha256.len() == 64 && spec.size > 1_000_000_000);
        let other = resolve_hf("unsloth/Phi-4-mini-instruct-GGUF:Q8_0").await.unwrap();
        assert!(other.file.contains("Q8_0"));
        let no_quant = resolve_hf("unsloth/Phi-4-mini-instruct-GGUF:Q9_X").await.unwrap_err();
        assert!(no_quant.contains("Q8_0"), "{no_quant}");
        assert!(resolve_hf("google/gemma-3-4b-it").await.unwrap_err().contains("terms"));
        assert!(resolve_hf("Qwen/Qwen3-4B").await.unwrap_err().contains("GGUF"));
        assert!(resolve_hf("nobody-here/nothing-like-this").await.unwrap_err().contains("no public model"));
    }

    #[test]
    fn catalog_is_smallest_first() {
        assert!(CATALOG.windows(2).all(|w| w[0].size <= w[1].size));
    }

    /// Downloads the smallest model, cancels, resumes, checks and removes
    /// it (needs the internet; uses the dev models folder).
    #[tokio::test]
    #[ignore]
    async fn downloads_resumes_and_removes() {
        let tag = CATALOG[0].tag;
        delete(tag).await.unwrap();
        let path = gguf_dir().unwrap().join(CATALOG[0].file);
        // Cancel once some of it is in.
        let cancel = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            cancel(tag);
        });
        assert_eq!(download(tag, |_| {}).await, Err(CANCELLED.to_string()));
        cancel.await.unwrap();
        let partial = std::fs::metadata(part_path(&path)).unwrap().len();
        assert!(partial > 0 && partial < CATALOG[0].size);
        // Carries on and checks the whole file.
        let mut resumed_from = None;
        download(tag, |p| {
            if !p.finishing && resumed_from.is_none() {
                resumed_from = Some(p.completed);
            }
        })
        .await
        .unwrap();
        assert!(resumed_from.unwrap() > partial, "started again from 0");
        assert!(model_path(tag).is_some() && !part_path(&path).exists());
        delete(tag).await.unwrap();
        assert!(model_path(tag).is_none());
    }
}

#[cfg(test)]
mod pii_download_tests {
    /// Downloads PII-Tracer's three files from Hugging Face and checks them
    /// (needs the internet, ~690 MB). Run alone, with EFITRA_MODELS_DIR set
    /// to an empty folder.
    #[tokio::test]
    #[ignore]
    async fn downloads_pii_tracer() {
        assert!(std::env::var_os("EFITRA_MODELS_DIR").is_some(), "set EFITRA_MODELS_DIR");
        for (tag, ..) in super::PII_TRACER {
            super::download(tag, |_| {}).await.unwrap();
        }
        assert!(super::pii_tracer_files().is_some());
    }

    #[test]
    fn custom_files_stay_in_the_models_folder() {
        use std::path::Path;
        assert!(super::inside_folder(Path::new("model-Q4_K_M.gguf")));
        assert!(super::inside_folder(Path::new("Q8_0/model.gguf")));
        assert!(!super::inside_folder(Path::new("../evil.gguf")));
        assert!(!super::inside_folder(Path::new("a/../../evil.gguf")));
        assert!(!super::inside_folder(Path::new("/etc/evil.gguf")));
        assert!(!super::inside_folder(Path::new("C:/evil.gguf")));
        assert!(!super::inside_folder(Path::new("")));
    }

    /// A changed PII-Tracer file is found; the real ones pass, timed (needs
    /// them downloaded: run alone, with --ignored).
    #[test]
    #[ignore]
    fn pii_tracer_check() {
        let (model, _) = super::pii_tracer_files().expect("PII-Tracer downloaded");
        let dir = model.parent().unwrap();
        let start = std::time::Instant::now();
        assert!(super::changed_pii_tracer_files(dir).is_empty());
        eprintln!("checked in {:?}", start.elapsed());

        // Next to the real files (the dev machine's temp folder is on a full C).
        let copy = dir.parent().unwrap().join(format!("efitra-pii-check-{}", std::process::id()));
        std::fs::create_dir_all(&copy).unwrap();
        for (_, file, ..) in super::PII_TRACER {
            std::fs::copy(dir.join(file), copy.join(file)).unwrap();
        }
        // Same size, one byte different.
        let tok = copy.join("tokenizer.json");
        let mut bytes = std::fs::read(&tok).unwrap();
        bytes[0] ^= 1;
        std::fs::write(&tok, bytes).unwrap();
        assert_eq!(super::changed_pii_tracer_files(&copy), vec![tok]);
        std::fs::remove_dir_all(&copy).unwrap();
    }
}
