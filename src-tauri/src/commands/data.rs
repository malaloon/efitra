//! The data folder, file dialogs, and opening things with the system.

use super::*;

/// Paths picked in a dialog this session.
pub(crate) fn picked() -> &'static std::sync::Mutex<Vec<std::path::PathBuf>> {
    static PICKED: std::sync::OnceLock<std::sync::Mutex<Vec<std::path::PathBuf>>> = std::sync::OnceLock::new();
    PICKED.get_or_init(Default::default)
}

/// Err unless `path` was picked in a dialog (see `pick_paths`).
pub(crate) fn was_picked(path: &str) -> Result<(), String> {
    let path = std::path::Path::new(path);
    if picked().lock().map(|p| p.iter().any(|q| q == path)).unwrap_or(false) {
        Ok(())
    } else {
        Err("That file wasn't chosen in Efitra's file window.".to_string())
    }
}

/// Opens a file dialog: `kind` "files" (several to open), "folder" or
/// "save" (`default_name` filled in). Returns the paths picked, none if
/// the dialog was closed, and remembers them for the commands above.
#[tauri::command]
pub async fn pick_paths(
    kind: String,
    title: Option<String>,
    filter_name: Option<String>,
    extensions: Option<Vec<String>>,
    default_name: Option<String>,
    app: tauri::AppHandle,
) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let paths = tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = app.dialog().file();
        if let Some(title) = title {
            dialog = dialog.set_title(title);
        }
        if let (Some(name), Some(ext)) = (filter_name, extensions) {
            let ext: Vec<&str> = ext.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(name, &ext);
        }
        if let Some(name) = default_name {
            dialog = dialog.set_file_name(name);
        }
        let picked: Vec<tauri_plugin_dialog::FilePath> = match kind.as_str() {
            "files" => dialog.blocking_pick_files().unwrap_or_default(),
            "folder" => dialog.blocking_pick_folder().into_iter().collect(),
            "save" => dialog.blocking_save_file().into_iter().collect(),
            _ => Vec::new(),
        };
        picked.into_iter().filter_map(|p| p.into_path().ok()).collect::<Vec<_>>()
    })
    .await
    .map_err(|e| e.to_string())?;
    let mut list = picked().lock().map_err(|e| e.to_string())?;
    // A session picks a handful; old ones go first past a few hundred.
    let over = (list.len() + paths.len()).saturating_sub(500).min(list.len());
    list.drain(..over);
    list.extend(paths.iter().cloned());
    Ok(paths.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
}

/// The folder holding efitra.db (chats, documents, journals, settings).
/// API keys are not in it; they're in the OS credential store.
pub(crate) fn data_folder() -> Result<std::path::PathBuf, String> {
    let db = crate::engine::db::Database::db_path().map_err(|e| e.to_string())?;
    db.parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| "Couldn't find the data folder.".to_string())
}

#[tauri::command]
pub fn get_data_folder() -> Result<String, String> {
    Ok(data_folder()?.display().to_string())
}

/// Opens `target` (a folder, a file or an https link) with the system's
/// own program for it, as one argument, never through a shell.
pub(crate) fn open_with_system(target: impl AsRef<std::ffi::OsStr>, failed: &str) -> Result<(), String> {
    let program = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{failed}: {e}"))
}

/// Opens the data folder in the system file manager.
#[tauri::command]
pub fn open_data_folder() -> Result<(), String> {
    let dir = data_folder()?;
    open_with_system(&dir, "Couldn't open the folder")
}

/// Opens a link from a chat reply in the browser. Only plain https URLs
/// (no spaces, quotes or control characters), passed as one argument to
/// the system opener, never through a shell. Same opener as the key pages:
/// the shell plugin's `open` didn't open anything from the chat.
#[tauri::command]
pub fn open_link(url: String) -> Result<(), String> {
    let ok = url.len() <= 2048
        && url.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        && url.len() > 8
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\'' || c == '<' || c == '>');
    if !ok {
        return Err("Only https links can be opened.".to_string());
    }
    open_with_system(&url, "Couldn't open the browser")
}

/// Opens a cloud provider's API key page in the browser. Takes the
/// provider id, not a URL, so the page can't be made to open anything
/// else. Same system opener as the data folder.
#[tauri::command]
pub fn open_key_page(provider_id: String) -> Result<(), String> {
    let url = match provider_id.as_str() {
        "claude" => "https://console.anthropic.com/settings/keys",
        "openai" => "https://platform.openai.com/api-keys",
        "mistral" => "https://console.mistral.ai/api-keys",
        "ollama-cloud" => "https://ollama.com/settings/keys",
        // Not a key page: Settings > Models > "Add a model by name", to
        // find models.
        "hf-gguf" => "https://huggingface.co/models",
        _ => return Err("Unknown provider".to_string()),
    };
    open_with_system(url, "Couldn't open the browser")
}

/// Settings > About > Third-party licences: opens THIRD-PARTY-NOTICES.txt
/// (next to efitra.exe, from the installer; in a development build, the
/// one tools/package/stage.mjs wrote) in the system's text viewer.
#[tauri::command]
pub fn open_notices() -> Result<(), String> {
    const NAME: &str = "THIRD-PARTY-NOTICES.txt";
    let mut places: Vec<std::path::PathBuf> = Vec::new();
    if let Some(dir) = crate::engine::location::install_dir() {
        places.push(dir.join(NAME));
    }
    #[cfg(debug_assertions)]
    places.push(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("bundled").join("root").join(NAME));
    let path = places.into_iter().find(|p| p.is_file()).ok_or("The licences file is missing.")?;
    open_with_system(path, "Couldn't open the licences file")
}

/// Erases everything Efitra stored: chats, documents, journals, settings
/// and the API keys in the credential store. Schema and migration
/// records are kept so the app starts cleanly afterwards.
#[tauri::command]
pub async fn delete_all_data(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let secret_names: Vec<String> = state
        .db
        .query_rows("SELECT key FROM settings WHERE key LIKE 'provider:%'", &[])?
        .iter()
        .filter_map(|r| r["key"].as_str().map(str::to_string))
        .collect();
    for name in &secret_names {
        secrets::delete(name)?;
    }
    state.db.erase_all()?;
    // The chat engine still points at a conversation that's now gone.
    state.chat.lock().await.new_thread();
    Ok(())
}

#[derive(Serialize)]
pub struct DataLocation {
    /// Where everything is kept (database, key file, models).
    pub dir: String,
    /// Free space on that drive, if known.
    pub free: Option<u64>,
}

pub(crate) fn data_location_now() -> DataLocation {
    let dir = crate::engine::location::data_dir().unwrap_or_default();
    DataLocation { free: crate::engine::models::free_space(&dir), dir: dir.to_string_lossy().into_owned() }
}

#[derive(Serialize)]
pub struct DataMove {
    /// The folder a move would use ("Efitra" inside the one picked).
    pub target: String,
    /// What would be copied, in bytes.
    pub size: u64,
}

/// Settings > Your data > Move, first-run screen > Change: where the
/// data would go, or why it can't.
#[tauri::command]
pub async fn check_data_move(parent: String) -> Result<DataMove, String> {
    was_picked(&parent)?;
    tauri::async_runtime::spawn_blocking(move || {
        let target = crate::engine::location::target_for(std::path::Path::new(&parent));
        crate::engine::location::check(&target)?;
        Ok(DataMove { target: target.to_string_lossy().into_owned(), size: crate::engine::location::size() })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Moves the data folder into an "Efitra" folder inside `parent`, then
/// restarts Efitra. Stops the model servers and closes the database
/// first; sends "data-move" progress ({done, total}). On failure the
/// database is opened again where it was and nothing has changed.
#[tauri::command]
pub async fn move_data(parent: String, app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    use crate::engine::{db_key, llama, location};
    was_picked(&parent)?;
    if crate::engine::setup::status().running {
        return Err("Wait for the downloads to finish, or cancel them, first.".to_string());
    }
    let target = location::target_for(std::path::Path::new(&parent));
    llama::stop(llama::Role::Chat).await;
    llama::stop(llama::Role::Embedding).await;
    let _turn = state.send_lock.lock().await;
    state.db.close();
    let emitter = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let mut last = std::time::Instant::now();
        location::move_to(&target, |done, total| {
            if last.elapsed().as_millis() >= 200 || done == total {
                last = std::time::Instant::now();
                let _ = emitter.emit("data-move", serde_json::json!({ "done": done, "total": total }));
            }
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(e) = result {
        // Open it again where it was.
        let path = crate::engine::db::Database::db_path().map_err(|e| e.to_string())?;
        let reopened = match db_key::current() {
            Some(key) => state.db.open_with_key(&path, &key),
            None => state.db.open_plain(&path),
        };
        if let Err(re) = reopened {
            eprintln!("Reopening the database after a failed move: {re}");
        }
        return Err(e);
    }
    app.restart();
}

/// "Open an existing data folder" (first run and Settings > Your data):
/// whether the folder picked holds Efitra's data. Err "not_efitra_data"
/// or "already_in_use", said in the window's language.
#[tauri::command]
pub fn check_existing_data(path: String) -> Result<(), String> {
    was_picked(&path)?;
    crate::engine::location::check_existing(std::path::Path::new(&path))
}

/// Uses the data folder picked from now on, then restarts: nothing is
/// copied or deleted, only where Efitra looks changes.
#[tauri::command]
pub async fn use_existing_data(path: String, app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    use crate::engine::{llama, location};
    was_picked(&path)?;
    if crate::engine::setup::status().running {
        return Err("Wait for the downloads to finish, or cancel them, first.".to_string());
    }
    location::check_existing(std::path::Path::new(&path))?;
    llama::stop(llama::Role::Chat).await;
    llama::stop(llama::Role::Embedding).await;
    let _turn = state.send_lock.lock().await;
    state.db.close();
    if let Err(e) = location::use_existing(std::path::Path::new(&path)) {
        let db_path = crate::engine::db::Database::db_path().map_err(|e| e.to_string())?;
        let reopened = match crate::engine::db_key::current() {
            Some(key) => state.db.open_with_key(&db_path, &key),
            None => state.db.open_plain(&db_path),
        };
        if let Err(re) = reopened {
            eprintln!("Reopening the database: {re}");
        }
        return Err(e);
    }
    app.restart();
}
