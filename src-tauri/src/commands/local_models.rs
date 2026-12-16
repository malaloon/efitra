//! Local models: the list, downloads, where they run, this computer.

use super::*;

#[tauri::command]
pub async fn get_hardware() -> Result<crate::engine::hardware::HardwareInfo, String> {
    // sysinfo and the GPU query block for a moment; keep them off the
    // async runtime's worker threads.
    tauri::async_runtime::spawn_blocking(crate::engine::hardware::read)
        .await
        .map_err(|e| e.to_string())
}

/// Whether the local model runtime (llama.cpp) is installed. It starts
/// with the first local message, so there's nothing to wait for.
#[tauri::command]
pub async fn check_local_runtime(
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    let llm = state.chat.lock().await.llm.clone();
    llm.is_available().await.map_err(|e| e.to_string())
}

#[derive(Serialize)]
pub struct RunOn {
    /// "auto" (graphics card when there is one) or "cpu".
    pub mode: String,
    /// Whether there is a graphics card to choose (the choice is hidden
    /// otherwise).
    pub has_gpu: bool,
}

/// Where the local models run (Settings > Models).
#[tauri::command]
pub async fn get_run_on() -> Result<RunOn, String> {
    let mode = if crate::engine::llama::processor_only() { "cpu" } else { "auto" };
    Ok(RunOn { mode: mode.into(), has_gpu: !crate::engine::llama::gpus().await.is_empty() })
}

/// Saves the choice. The models move on their next use (a running
/// server is restarted then); the app calls prepare_model next, which
/// measures the context for the new place the first time.
#[tauri::command]
pub async fn set_run_on(mode: String, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let cpu = match mode.as_str() {
        "cpu" => true,
        "auto" => false,
        _ => return Err(format!("Unknown choice: {mode}")),
    };
    state.db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        &[&crate::RUN_ON_KEY as &dyn rusqlite::types::ToSql, &mode],
    ).map_err(|e| e.to_string())?;
    crate::engine::llama::set_processor_only(cpu);
    Ok(())
}

#[tauri::command]
pub async fn list_models(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let llm = state.chat.lock().await.llm.clone();
    llm.list_models().await.map_err(|e| e.to_string())
}

/// Makes sure the local model has a context size measured for this
/// machine (see engine::context), measuring it the first time a model
/// is used, or when the memory or graphics card changed. Called by the
/// app when the local model is chosen; returns the size. The first
/// measurement takes up to about a minute, during which a message
/// waits rather than competing with it for the model.
#[tauri::command]
pub async fn prepare_model(
    model: String,
    state: tauri::State<'_, AppState>,
) -> Result<u32, String> {
    use crate::engine::context;
    if model.trim().is_empty() {
        return Err("No local model selected".to_string());
    }
    crate::engine::llama::set_chat_model(&model);
    let (signature, _) = tauri::async_runtime::spawn_blocking(context::machine_signature)
        .await
        .map_err(|e| e.to_string())?;

    let num_ctx = match context::saved_for(&state.db, &model, &signature) {
        Some(n) => n,
        None => {
            let _one_at_a_time = state.send_lock.lock().await;
            // Another call may have measured it while this one waited.
            match context::saved_for(&state.db, &model, &signature) {
                Some(n) => n,
                None => {
                    let n = context::measure(&model).await?;
                    context::save(&state.db, &model, n, &signature);
                    n
                }
            }
        }
    };

    let mut chat = state.chat.lock().await;
    if chat.llm.model == model && chat.llm.num_ctx != Some(num_ctx) {
        chat.llm.num_ctx = Some(num_ctx);
        let vector = state.vector.lock().await.clone();
        chat.sync_document_context(&vector)?;
    }
    Ok(num_ctx)
}

#[derive(Serialize)]
pub struct InstalledModel {
    pub name: String,
    /// The list's name ("Ministral 3 3B") for a model downloaded from
    /// it; none for one added by name.
    pub label: Option<String>,
    pub size: u64,
}

#[derive(Serialize)]
pub struct CatalogEntry {
    pub tag: String,
    pub name: String,
    pub note: String,
    pub size: u64,
    pub params: f32,
    pub recommendable: bool,
    pub installed: bool,
    /// Runs comfortably on this computer (engine::fit).
    pub fits: bool,
    pub recommended: bool,
}

#[derive(Serialize)]
pub struct LocalModelsReport {
    pub installed: Vec<InstalledModel>,
    /// Efitra's short list, smallest first.
    pub catalog: Vec<CatalogEntry>,
    pub total_ram_bytes: u64,
}

/// Settings > Models: installed local models and Efitra's short list.
/// The page keeps the ones this computer's memory runs comfortably.
#[tauri::command]
pub async fn local_models_report(
    state: tauri::State<'_, AppState>,
) -> Result<LocalModelsReport, String> {
    let llm = state.chat.lock().await.llm.clone();
    let installed: Vec<InstalledModel> = llm
        .list_models_with_size()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|(name, size)| InstalledModel {
            label: crate::engine::models::catalog_model(&name).map(|m| m.name.to_string()),
            name,
            size,
        })
        .collect();
    let total_ram_bytes = tauri::async_runtime::spawn_blocking(|| {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        sys.total_memory()
    })
    .await
    .map_err(|e| e.to_string())?;
    let machine = crate::engine::fit::machine().await;
    let fit = crate::engine::fit::fit(&machine, crate::engine::models::CATALOG, crate::engine::llama::processor_only());
    let catalog = crate::engine::models::CATALOG
        .iter()
        .map(|m| CatalogEntry {
            fits: fit.shown.iter().any(|t| t == m.tag),
            recommended: fit.recommended == m.tag,
            tag: m.tag.to_string(),
            name: m.name.to_string(),
            note: m.note.to_string(),
            size: m.size,
            params: m.params,
            recommendable: m.recommendable,
            installed: installed.iter().any(|i| i.name == m.tag),
        })
        .collect();
    Ok(LocalModelsReport { installed, catalog, total_ram_bytes })
}

/// Downloads a local model, sending "model-download" progress events.
/// Checks the name and the free disk space first. Err("cancelled")
/// after Cancel.
#[tauri::command]
pub async fn download_local_model(name: String, app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Emitter;
    let name = name.trim().to_string();
    let result = download_checked(&name, &app).await;
    // Also when the Settings page was left meanwhile: on return it
    // follows downloads through these events.
    let _ = app.emit(
        "model-download-done",
        serde_json::json!({ "model": name, "error": result.as_ref().err() }),
    );
    result
}

pub(crate) async fn download_checked(name: &str, app: &tauri::AppHandle) -> Result<(), String> {
    use crate::engine::models;
    use tauri::Emitter;
    let name = name.to_string();
    if name.is_empty() {
        return Err("Type a model name first.".to_string());
    }
    let size = models::find(&name)
        .map(|m| m.size)
        .ok_or_else(|| format!("Efitra can't download \"{}\": it isn't in its list.", name))?;
    {
        let free = tauri::async_runtime::spawn_blocking(|| {
            models::gguf_dir().as_deref().and_then(models::free_space)
        })
        .await
        .ok()
        .flatten();
        // Room for the model plus 1 GB, so the disk isn't left full.
        const MARGIN: u64 = 1024 * 1024 * 1024;
        if let Some(free) = free {
            if free < size + MARGIN {
                let gb = |b: u64| format!("{:.1} GB", b as f64 / (1024.0 * 1024.0 * 1024.0));
                return Err(format!(
                    "Not enough free disk space: {} needs {} and the disk has {} free. Free up some space and try again.",
                    name,
                    gb(size + MARGIN),
                    gb(free)
                ));
            }
        }
    }
    models::download(&name, |p| {
        let _ = app.emit("model-download", p);
    })
    .await
}

/// Settings > Models > "Add a model by name": looks a Hugging Face name
/// up and remembers it, then the page downloads it by the returned name.
#[tauri::command]
pub async fn add_local_model(name: String) -> Result<String, String> {
    crate::engine::models::add_by_name(&name).await
}

#[tauri::command]
pub fn cancel_model_download(name: String) {
    crate::engine::models::cancel(&name);
}

/// Removes a local chat model from this computer. The model Efitra
/// searches documents with isn't in the list and can't be removed here.
#[tauri::command]
pub async fn delete_local_model(name: String) -> Result<(), String> {
    if name == crate::engine::vector::EMBEDDING_MODEL {
        return Err("Efitra needs this model to search your documents.".to_string());
    }
    crate::engine::models::delete(&name).await
}
