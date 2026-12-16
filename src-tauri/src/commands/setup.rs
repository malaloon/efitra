//! First run: the models to download and their progress.

use super::*;

#[derive(Serialize, Clone)]
pub struct OnboardingStatus {
    /// The local model runtime ships with Efitra; false only if the
    /// install is broken. (Which models are there is the first-run
    /// screen's own question: first_run_models.)
    pub engine_ready: bool,
}

#[tauri::command]
pub async fn get_onboarding_status(
    state: tauri::State<'_, AppState>,
) -> Result<OnboardingStatus, String> {
    let llm = state.chat.lock().await.llm.clone();
    Ok(OnboardingStatus { engine_ready: llm.is_available().await.unwrap_or(false) })
}

#[derive(Serialize)]
pub struct FirstRunModel {
    pub tag: String,
    pub name: String,
    /// "qwen" or "mistral".
    pub note: String,
    pub size: u64,
}

#[derive(Serialize)]
pub struct FirstRun {
    pub machine: crate::engine::fit::Machine,
    /// The models that run comfortably here, smallest first.
    pub models: Vec<FirstRunModel>,
    pub recommended: String,
    pub slow: bool,
    /// What else the first run downloads (0 when already there).
    pub search_size: u64,
    pub private_size: u64,
    pub location: DataLocation,
}

/// The first-run screen: this computer, the models that suit it and the
/// one to pre-select.
#[tauri::command]
pub async fn first_run_models() -> Result<FirstRun, String> {
    use crate::engine::{fit, models, setup};
    let machine = fit::machine().await;
    let f = fit::fit(&machine, models::CATALOG, false);
    let part_size = |id| {
        if setup::installed(id, "") {
            0
        } else if id == setup::PartId::Search {
            models::EMBEDDING.size
        } else {
            models::PII_TRACER.iter().map(|p| p.3).sum()
        }
    };
    Ok(FirstRun {
        models: f
            .shown
            .iter()
            .filter_map(|t| models::catalog_model(t))
            .map(|m| FirstRunModel { tag: m.tag.into(), name: m.name.into(), note: m.note.into(), size: m.size })
            .collect(),
        recommended: f.recommended,
        slow: f.slow,
        search_size: part_size(setup::PartId::Search),
        private_size: part_size(setup::PartId::Private),
        location: tauri::async_runtime::spawn_blocking(data_location_now).await.map_err(|e| e.to_string())?,
        machine,
    })
}

/// Starts the first-run downloads (see engine::setup), sending
/// "setup-progress" events.
#[tauri::command]
pub fn start_setup(chat: Option<String>, app: tauri::AppHandle) -> Result<(), String> {
    crate::engine::setup::start(chat, move |st| {
        let _ = app.emit("setup-progress", st);
    })
}

#[tauri::command]
pub fn setup_status() -> crate::engine::setup::Status {
    crate::engine::setup::status()
}

#[tauri::command]
pub fn cancel_setup() {
    crate::engine::setup::cancel();
}
