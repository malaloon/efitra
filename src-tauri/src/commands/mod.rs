//! The commands the window calls, by area. Each file holds one area;
//! shared helpers stay here.

mod chat;
mod documents;
mod journal;
mod providers;
mod local_models;
mod app_lock;
mod data;
mod setup;
mod updates;

pub use chat::*;
pub use documents::*;
pub use journal::*;
pub use providers::*;
pub use local_models::*;
pub use app_lock::*;
pub use data::*;
pub use setup::*;
pub use updates::*;

use super::AppState;
use crate::engine::redaction::RedactResult;
use crate::engine::remote::RemoteProvider;
use crate::engine::secrets;
use serde::{Deserialize, Serialize};
use tauri::Emitter;

pub(super) fn get_setting(db: &crate::engine::db::Database, key: &str) -> Option<String> {
    db.query_rows(
        "SELECT value FROM settings WHERE key = ?1",
        &[&key as &dyn rusqlite::types::ToSql],
    )
    .ok()?
    .first()
    .and_then(|r| r["value"].as_str().map(|s| s.to_string()))
}
