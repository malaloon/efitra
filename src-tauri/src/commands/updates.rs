//! Updates: Efitra asks where new versions are published (the address in
//! tauri.conf.json, plugins.updater.endpoints) whether there is a newer
//! one, only when the user clicks Check for updates, or at start when they
//! turned that on. An update is installed only if it carries the signature
//! of Malaloon Studio's update key (its public half is in tauri.conf.json):
//! a file changed on the way, or published by someone else, is refused.
//! The data folder is never touched: only the program is replaced.

use super::*;
use std::sync::Mutex as StdMutex;
use tauri_plugin_updater::{Update, UpdaterExt};

/// Settings key: check for a new version when Efitra starts ("1"). Off
/// unless the user turns it on: a check is a request to the internet.
const CHECK_AT_START_KEY: &str = "update_check_at_start";

/// The update found by the last check, kept for Update and restart.
static FOUND: StdMutex<Option<Update>> = StdMutex::new(None);

#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub current: String,
    /// What's new, as written for the release.
    pub notes: String,
}

#[derive(Serialize, Clone)]
struct UpdateProgress {
    done: u64,
    total: Option<u64>,
}

fn updater(app: &tauri::AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    #[allow(unused_mut)]
    let mut builder = app.updater_builder();
    // Development and tests only: try an update from a local address.
    #[cfg(any(debug_assertions, test))]
    if let Ok(url) = std::env::var("EFITRA_UPDATE_URL") {
        let url = url.parse().map_err(|e| format!("EFITRA_UPDATE_URL: {e}"))?;
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    builder.build().map_err(|e| e.to_string())
}

/// Asks whether a newer version is published. None: this is the latest.
#[tauri::command]
pub async fn update_check(app: tauri::AppHandle) -> Result<Option<UpdateInfo>, String> {
    let found = updater(&app)?.check().await.map_err(|e| e.to_string())?;
    let info = found.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone().unwrap_or_default(),
    });
    *FOUND.lock().unwrap_or_else(|p| p.into_inner()) = found;
    Ok(info)
}

/// Downloads the update found by update_check, checks its signature,
/// then installs it and restarts Efitra. On Windows the installer takes
/// over (Efitra closes, the new version opens when it's done).
#[tauri::command]
pub async fn update_install(app: tauri::AppHandle) -> Result<(), String> {
    let update = FOUND
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or("No update to install. Check for updates first.")?;
    let mut done: u64 = 0;
    let progress = app.clone();
    // download() checks the signature: an unsigned or changed file is
    // an error here and nothing is installed.
    let bytes = update
        .download(
            move |chunk, total| {
                done += chunk as u64;
                let _ = progress.emit("update-progress", UpdateProgress { done, total });
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;
    // The local models must not hold the program files while they are replaced.
    crate::engine::llama::stop_all();
    update.install(bytes).map_err(|e| e.to_string())?;
    app.restart();
}

#[tauri::command]
pub async fn update_check_at_start(state: tauri::State<'_, AppState>) -> Result<bool, String> {
    Ok(get_setting(&state.db, CHECK_AT_START_KEY).as_deref() == Some("1"))
}

#[tauri::command]
pub async fn set_update_check_at_start(on: bool, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let value = if on { "1" } else { "0" };
    state
        .db
        .execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            &[&CHECK_AT_START_KEY as &dyn rusqlite::types::ToSql, &value],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}
