//! Cloud providers: keys, models, sending to them.

use super::*;

/// Where each provider's key is sent. Fixed here rather than taken from
/// the UI, so nothing running in the webview can point a stored key at
/// another server.
pub(crate) fn provider_api_url(id: &str) -> Option<&'static str> {
    match id {
        "claude" => Some("https://api.anthropic.com/v1/messages"),
        "openai" => Some("https://api.openai.com/v1/chat/completions"),
        "mistral" => Some("https://api.mistral.ai/v1/chat/completions"),
        "ollama-cloud" => Some("https://ollama.com/v1/chat/completions"),
        _ => None,
    }
}

/// Each provider's default model and its display name. Kept here (not
/// in the saved row) so a retired default or an outdated name gets
/// replaced for existing users by an app update. The user can pick
/// another model per provider (`model_choice_key`).
pub(crate) fn provider_model_and_name(id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        "claude" => Some(("claude-haiku-4-5","Claude (Anthropic)")),
        "openai" => Some(("gpt-5", "ChatGPT (OpenAI)")),
        "mistral" => Some(("ministral-3b-2512", "Mistral")),
        "ollama-cloud" => Some(("gpt-oss:20b", "Ollama Cloud")),
        _ => None,
    }
}

/// The models offered in each provider's dropdown, cheapest/fastest
/// first. A short tested list reads better than a provider's full
/// catalog, but such lists go stale, so `list_provider_models` only
/// shows the entries the provider still lists. That also makes it safe
/// to include an ID that may not exist (Mistral's docs give both
/// "ministral-3-3b-2512" and "ministral-3b-2512"): it just won't show.
/// Sources (2026-10-01): Anthropic's model table, LibreChat's
/// `sharedOpenAIModels` (chat-completions compatible), Mistral's models
/// page, Ollama's live /v1/models.
pub(crate) fn provider_curated_models(id: &str) -> &'static [&'static str] {
    match id {
        "claude" => &["claude-haiku-4-5", "claude-sonnet-5", "claude-opus-5"],
        "openai" => &["gpt-5-mini", "gpt-5", "gpt-5.4-mini", "gpt-5.4", "gpt-5.5", "gpt-5.6"],
        "mistral" => &[
            "ministral-3b-2512", "ministral-3-3b-2512",
            "ministral-8b-2512", "ministral-3-8b-2512",
            "ministral-14b-2512", "ministral-3-14b-2512",
            "mistral-small-latest", "mistral-medium-latest", "mistral-large-latest",
        ],
        "ollama-cloud" => &[
            "gpt-oss:20b", "gpt-oss:120b", "gemma4:31b", "deepseek-v4.1-flash",
            "kimi-k2.6", "mistral-large-3:675b",
        ],
        _ => &[],
    }
}

/// `api_key` is optional so the UI can update a provider's other fields
/// (e.g. its model) without ever having seen the key; the stored key is
/// kept when it's omitted.
#[tauri::command]
pub async fn save_provider(
    id: String,
    name: String,
    api_key: Option<String>,
    model: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let api_url = provider_api_url(&id)
        .ok_or_else(|| format!("Unknown provider: {}", id))?
        .to_string();
    let secret_name = secrets::provider_key_name(&id);
    match api_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => secrets::set(&secret_name, k)?,
        None if secrets::get(&secret_name)?.is_none() => {
            return Err("An API key is required.".to_string());
        }
        None => {}
    }
    let provider = RemoteProvider { id, name, api_url, api_key: String::new(), model };
    let json = serde_json::to_string(&provider).map_err(|e| e.to_string())?;
    state.db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        &[&secret_name as &dyn rusqlite::types::ToSql, &json],
    )?;
    Ok(())
}

/// Saved providers with their keys filled in from the credential store.
/// A provider whose key is missing there is still listed (with an empty
/// key) so the user can see and remove it.
pub(crate) fn load_providers(db: &crate::engine::db::Database) -> Result<Vec<RemoteProvider>, String> {
    let rows = db.query_rows(
        "SELECT value FROM settings WHERE key LIKE 'provider:%'",
        &[],
    )?;
    let mut providers = Vec::new();
    for row in rows {
        if let Some(val) = row["value"].as_str() {
            if let Ok(mut p) = serde_json::from_str::<RemoteProvider>(val) {
                if let Some(url) = provider_api_url(&p.id) {
                    p.api_url = url.to_string();
                }
                if let Some((model, name)) = provider_model_and_name(&p.id) {
                    p.model = get_setting(db, &model_choice_key(&p.id))
                        .unwrap_or_else(|| model.to_string());
                    p.name = name.to_string();
                }
                p.api_key = secrets::get(&secrets::provider_key_name(&p.id))
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                providers.push(p);
            }
        }
    }
    Ok(providers)
}

/// Moves keys saved in plaintext by older builds out of the settings
/// table and into the credential store, then VACUUMs so the old values
/// don't linger in free pages. A key is only removed from SQLite after
/// it was stored successfully, so a failing credential store never
/// loses it.
pub fn migrate_plaintext_secrets(db: &crate::engine::db::Database) {
    let Ok(rows) = db.query_rows(
        "SELECT key, value FROM settings WHERE key LIKE 'provider:%'",
        &[],
    ) else {
        return;
    };
    let mut moved = false;
    for row in rows {
        let (Some(key), Some(val)) = (row["key"].as_str(), row["value"].as_str()) else {
            continue;
        };
        let Ok(p) = serde_json::from_str::<RemoteProvider>(val) else { continue };
        if p.api_key.is_empty() || secrets::set(key, &p.api_key).is_err() {
            continue;
        }
        // Serializing skips api_key, so this rewrites the row without it.
        if let Ok(json) = serde_json::to_string(&p) {
            moved |= db
                .execute(
                    "UPDATE settings SET value = ?2 WHERE key = ?1",
                    &[&key as &dyn rusqlite::types::ToSql, &json],
                )
                .is_ok();
        }
    }
    if moved {
        let _ = db.with_conn(|c| {
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")
                .map_err(|e| e.to_string())
        });
    }
}

/// What the Settings page gets for a saved provider: everything except
/// the key itself.
#[derive(Serialize)]
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    pub api_url: String,
    pub model: String,
    /// Last 4 characters of the key, or empty if the key is missing.
    pub key_hint: String,
}

/// Providers Efitra no longer supports (the removed ChatGPT sign-in,
/// or Perplexity) can
/// still be saved in the DB — they stay listed so the user can remove
/// them, but are never picked as the provider to send to.
pub(crate) fn provider_usable(p: &RemoteProvider) -> bool {
    !p.api_key.is_empty() && provider_api_url(&p.id).is_some()
}

/// Settings key for the model the user picked for a provider. Absent
/// means the provider's default.
pub(crate) fn model_choice_key(id: &str) -> String {
    format!("model_choice:{}", id)
}

pub(crate) fn clear_model_choice(db: &crate::engine::db::Database, id: &str) -> Result<(), String> {
    let key = model_choice_key(id);
    db.execute("DELETE FROM settings WHERE key = ?1", &[&key as &dyn rusqlite::types::ToSql])?;
    Ok(())
}

/// Sends to a cloud provider. If the provider no longer knows the model
/// the user picked (retired or renamed), forgets that choice and
/// retries once with the provider's default, so a stale pick never
/// leaves the user stuck on an error. Returns the provider as actually
/// used, so the reply is labelled with the right model. `on_piece` gets
/// the reply as it streams in; an unknown model fails before anything
/// streams, so the retry never repeats text.
pub(crate) async fn send_remote(
    state: &AppState,
    mut provider: RemoteProvider,
    message: &str,
    on_piece: &mut (dyn FnMut(&str) + Send),
) -> Result<(String, RemoteProvider), String> {
    let default = provider_model_and_name(&provider.id).map(|(m, _)| m.to_string());
    // Scoped so the (non-Send) boxed error is gone before the next await.
    let (first, unknown_model) = {
        let result = state
            .remote
            .chat_stream(&provider, message, &mut *on_piece)
            .await;
        let unknown = matches!(&result, Err(e) if e
            .downcast_ref::<crate::engine::remote::ApiError>()
            .is_some_and(|a| a.is_unknown_model()));
        (result.map_err(|e| e.to_string()), unknown)
    };
    match default {
        Some(default) if unknown_model && provider.model != default => {
            clear_model_choice(&state.db, &provider.id)?;
            provider.model = default;
            let text = state
                .remote
                .chat_stream(&provider, message, on_piece)
                .await
                .map_err(|e| e.to_string())?;
            Ok((text, provider))
        }
        _ => first.map(|text| (text, provider)),
    }
}

// ── App lock (Settings > Privacy) ──

/// The cloud provider Open and Private mode send to: the one the user
/// picked in Settings, or the first usable saved one if they haven't
/// picked (or the picked one was removed).
pub(crate) fn active_provider(db: &crate::engine::db::Database) -> Result<RemoteProvider, String> {
    let usable: Vec<RemoteProvider> = load_providers(db)?
        .into_iter()
        .filter(provider_usable)
        .collect();
    let chosen = get_setting(db, "active_provider");
    chosen
        .and_then(|id| usable.iter().find(|p| p.id == id).cloned())
        .or_else(|| usable.into_iter().next())
        .ok_or_else(|| "No cloud model configured. Go to Settings to add one.".to_string())
}

#[tauri::command]
pub async fn get_providers(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<ProviderInfo>, String> {
    Ok(load_providers(&state.db)?
        .into_iter()
        .map(|p| {
            let chars: Vec<char> = p.api_key.chars().collect();
            let key_hint = chars[chars.len().saturating_sub(4)..].iter().collect();
            ProviderInfo { id: p.id, name: p.name, api_url: p.api_url, model: p.model, key_hint }
        })
        .collect())
}

#[tauri::command]
pub async fn get_active_provider(
    state: tauri::State<'_, AppState>,
) -> Result<Option<String>, String> {
    Ok(active_provider(&state.db).ok().map(|p| p.id))
}

#[tauri::command]
pub async fn set_active_provider(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('active_provider', ?1)",
        &[&id as &dyn rusqlite::types::ToSql],
    )?;
    Ok(())
}

#[tauri::command]
pub async fn remove_provider(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let key = secrets::provider_key_name(&id);
    secrets::delete(&key)?;
    state.db.execute(
        "DELETE FROM settings WHERE key = ?1",
        &[&key as &dyn rusqlite::types::ToSql],
    )?;
    clear_model_choice(&state.db, &id)?;
    // active_provider() falls back to the first remaining one, so a
    // dangling 'active_provider' pointing here is harmless — but drop it
    // anyway so the setting never names a provider that doesn't exist.
    if get_setting(&state.db, "active_provider").as_deref() == Some(id.as_str()) {
        state.db.execute(
            "DELETE FROM settings WHERE key = 'active_provider'",
            &[],
        )?;
    }
    Ok(())
}

/// Tests a saved provider using the key from the credential store, so
/// the key never has to round-trip through the UI.
#[tauri::command]
pub async fn test_provider(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    let provider = load_providers(&state.db)?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| "This provider isn't saved.".to_string())?;
    if provider.api_key.is_empty() {
        return Err("The API key is missing. Remove this provider and add it again.".to_string());
    }
    // A one-word reply: a minute without one means it isn't working.
    tokio::time::timeout(
        std::time::Duration::from_secs(60),
        send_remote(&state, provider, "Reply with just the word 'ok'.", &mut |_| {}),
    )
    .await
    .map_err(|_| "The provider didn't answer within a minute. Try again later.".to_string())??;
    Ok(true)
}

#[derive(Serialize)]
pub struct ProviderModels {
    /// Efitra's curated models that the provider still lists.
    pub models: Vec<String>,
    pub default_model: String,
    /// The user's pick, or None when the default is used.
    pub selected: Option<String>,
    /// True when the user's pick was no longer offered by the provider
    /// and has just been reset to the default.
    pub reset: bool,
}

#[tauri::command]
pub async fn list_provider_models(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<ProviderModels, String> {
    let provider = load_providers(&state.db)?
        .into_iter()
        .find(|p| p.id == id && provider_usable(p))
        .ok_or_else(|| "This provider isn't saved.".to_string())?;
    let default_model = provider_model_and_name(&id)
        .map(|(m, _)| m.to_string())
        .ok_or_else(|| format!("Unknown provider: {}", id))?;
    let listed = tokio::time::timeout(std::time::Duration::from_secs(30), state.remote.list_models(&provider))
        .await
        .map_err(|_| "The provider didn't answer within 30 seconds. Try again later.".to_string())?
        .map_err(|e| e.to_string())?;
    let models: Vec<String> = provider_curated_models(&id)
        .iter()
        .filter(|m| listed.iter().any(|l| l == *m))
        .map(|m| m.to_string())
        .collect();
    let mut selected = get_setting(&state.db, &model_choice_key(&id));
    let mut reset = false;
    if let Some(choice) = &selected {
        if !listed.is_empty() && !listed.contains(choice) {
            clear_model_choice(&state.db, &id)?;
            selected = None;
            reset = true;
        }
    }
    Ok(ProviderModels { models, default_model, selected, reset })
}

/// `model: None` (or the default itself) goes back to the default, so
/// future changes to the default apply again. Any other model is tried
/// with a tiny request first and only saved if it answers: a provider
/// can list a model the key's plan can't use (e.g. Mistral's free tier
/// returns 403 tier_not_allowed).
#[tauri::command]
pub async fn set_provider_model(
    id: String,
    model: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let (default, _) = provider_model_and_name(&id)
        .ok_or_else(|| format!("Unknown provider: {}", id))?;
    match model.as_deref().map(str::trim).filter(|m| !m.is_empty() && *m != default) {
        None => clear_model_choice(&state.db, &id),
        Some(m) => {
            let mut provider = load_providers(&state.db)?
                .into_iter()
                .find(|p| p.id == id && provider_usable(p))
                .ok_or_else(|| "This provider isn't saved.".to_string())?;
            provider.model = m.to_string();
            state
                .remote
                .chat(&provider, "Reply with just the word 'ok'.")
                .await
                .map_err(|e| e.to_string())?;
            let key = model_choice_key(&id);
            state.db.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                &[&key as &dyn rusqlite::types::ToSql, &m],
            )?;
            Ok(())
        }
    }
}
