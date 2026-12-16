//! App lock (Settings > Privacy).

use super::*;

#[tauri::command]
pub fn app_lock_status(state: tauri::State<'_, AppState>) -> crate::engine::app_lock::Status {
    crate::engine::app_lock::status(&state.db)
}

/// Runs a slow lock step (Argon2, encrypting) off the main thread.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

/// The lock kept the key at launch: what waits for the database runs
/// now that it's open.
pub(crate) async fn after_opened(app: tauri::AppHandle, state: &AppState) {
    let vector = state.vector.lock().await.clone();
    crate::prepare_db(&state.db, &vector);
    state.chat.lock().await.new_thread();
    crate::start_background(app, vector, state.journal.clone());
}

#[tauri::command]
pub async fn app_lock_unlock(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    password: String,
) -> Result<crate::engine::app_lock::UnlockResult, String> {
    let db = state.db.clone();
    let result = blocking(move || crate::engine::app_lock::unlock(&db, &password)).await?;
    if result.opened {
        after_opened(app, &state).await;
    }
    Ok(result)
}

/// Forgotten password: the recovery words and a new password.
#[tauri::command]
pub async fn app_lock_recover(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    words: Vec<String>,
    new_password: String,
) -> Result<crate::engine::app_lock::UnlockResult, String> {
    let db = state.db.clone();
    let result = blocking(move || crate::engine::app_lock::recover(&db, &words, &new_password)).await?;
    if result.opened {
        after_opened(app, &state).await;
    }
    Ok(result)
}

#[tauri::command]
pub fn app_lock_word_list() -> Vec<String> {
    crate::engine::app_lock::word_list()
}

#[tauri::command]
pub async fn app_lock_lock(app: tauri::AppHandle, state: tauri::State<'_, AppState>) -> Result<(), String> {
    crate::engine::app_lock::lock(&state.db)?;
    after_lock(app);
    Ok(())
}

/// The user did something in the window: counts as use for the
/// auto-lock (see app_lock::idle_lock_due).
#[tauri::command]
pub fn app_lock_touch() {
    crate::engine::app_lock::touch();
}

/// Once locked: forgets what's kept in memory, then, when the local
/// answer being written (if any) is saved, closes the database and
/// forgets its key. In the background, so the lock screen shows at once.
pub(crate) fn after_lock(app: tauri::AppHandle) {
    use tauri::Manager;
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        // The privacy checker's recent texts are personal details.
        state.redaction.lock().await.forget_recent_checks();
        let _turn = state.send_lock.lock().await;
        crate::engine::app_lock::close_when_locked(&state.db);
    });
}

#[tauri::command]
pub fn app_lock_new_words(lang: String) -> Result<Vec<String>, String> {
    crate::engine::app_lock::new_words(&lang)
}

#[tauri::command]
pub fn app_lock_save_words(path: String, heading: String, note: String) -> Result<(), String> {
    was_picked(&path)?;
    crate::engine::app_lock::save_words(&path, &heading, &note)
}

#[tauri::command]
pub async fn app_lock_enable(state: tauri::State<'_, AppState>, password: String) -> Result<(), String> {
    let db = state.db.clone();
    blocking(move || crate::engine::app_lock::enable(&db, &password)).await
}

#[tauri::command]
pub async fn app_lock_disable(state: tauri::State<'_, AppState>, password: String) -> Result<(), String> {
    let db = state.db.clone();
    blocking(move || crate::engine::app_lock::disable(&db, &password)).await
}

#[tauri::command]
pub async fn app_lock_change(
    state: tauri::State<'_, AppState>,
    current: String,
    new: String,
) -> Result<(), String> {
    let db = state.db.clone();
    blocking(move || crate::engine::app_lock::change(&db, &current, &new)).await
}

#[tauri::command]
pub async fn app_lock_replace_words(state: tauri::State<'_, AppState>, password: String) -> Result<(), String> {
    let db = state.db.clone();
    blocking(move || crate::engine::app_lock::replace_words(&db, &password)).await
}

#[tauri::command]
pub fn app_lock_set_after(state: tauri::State<'_, AppState>, minutes: u32) -> Result<(), String> {
    crate::engine::app_lock::set_after(&state.db, minutes)
}
