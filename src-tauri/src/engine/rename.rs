//! The app was called Vault, then Waraï, before it became Efitra. On start,
//! before the database opens, this moves what an old name left on this
//! computer so an existing install keeps everything:
//! - the data folder: warai/warai.db or vault/vault.db (and their -wal,
//!   -shm) to efitra/efitra.db
//! - on Windows, the webview folder named after the old app identifier,
//!   which holds the display preferences (theme, language, sidebar)
//!
//! API keys move one by one the first time they're read (see secrets.rs).
//! A step that fails (an old copy of the app still running, say) changes
//! nothing and is tried again next start; until then Database::db_path
//! keeps using the old file.

use std::fs;
use std::path::{Path, PathBuf};

/// Same as "identifier" in tauri.conf.json.
pub const IDENTIFIER: &str = "app.efitra";

const NAME: &str = "efitra";

/// Earlier names, newest first: (data folder and db file name, identifier).
pub const OLD_NAMES: [(&str, &str); 2] = [("warai", "app.warai"), ("vault", "com.vault.app")];

pub fn migrate() {
    if let Some(data_dir) = dirs_next::data_dir() {
        let _ = move_data_folder(&data_dir);
    }
    #[cfg(windows)]
    if let Some(local) = dirs_next::data_local_dir() {
        let new = local.join(IDENTIFIER);
        if let Some(old) = OLD_NAMES
            .iter()
            .map(|(_, id)| local.join(id))
            .find(|old| old.is_dir())
        {
            if !new.exists() {
                let _ = fs::rename(old, new);
            }
        }
    }
}

/// The database under an old name, newest first, if there is one.
pub fn old_db(data_dir: &Path) -> Option<PathBuf> {
    OLD_NAMES
        .iter()
        .map(|(name, _)| data_dir.join(name).join(format!("{name}.db")))
        .find(|db| db.is_file())
}

/// All or nothing: if any rename fails, the ones already done are put back.
fn move_data_folder(data_dir: &Path) -> std::io::Result<()> {
    let new = data_dir.join(NAME);
    if new.exists() {
        return Ok(());
    }
    let Some((name, _)) = OLD_NAMES
        .iter()
        .find(|(name, _)| data_dir.join(name).join(format!("{name}.db")).is_file())
    else {
        return Ok(());
    };
    let old = data_dir.join(name);
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let undo = |done: &[(PathBuf, PathBuf)]| {
        for (from, to) in done.iter().rev() {
            let _ = fs::rename(to, from);
        }
    };
    for suffix in ["db", "db-wal", "db-shm"] {
        let from = old.join(format!("{name}.{suffix}"));
        let to = old.join(format!("{NAME}.{suffix}"));
        if !from.exists() {
            continue;
        }
        if let Err(e) = fs::rename(&from, &to) {
            undo(&done);
            return Err(e);
        }
        done.push((from, to));
    }
    if let Err(e) = fs::rename(&old, &new) {
        undo(&done);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("efitra-rename-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn moves_the_warai_data_folder() {
        let base = temp_dir();
        fs::create_dir_all(base.join("warai")).unwrap();
        fs::write(base.join("warai/warai.db"), "db").unwrap();
        fs::write(base.join("warai/warai.db-wal"), "wal").unwrap();

        move_data_folder(&base).unwrap();

        assert!(!base.join("warai").exists());
        assert_eq!(fs::read_to_string(base.join("efitra/efitra.db")).unwrap(), "db");
        assert_eq!(fs::read_to_string(base.join("efitra/efitra.db-wal")).unwrap(), "wal");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn moves_the_vault_data_folder() {
        let base = temp_dir();
        fs::create_dir_all(base.join("vault")).unwrap();
        fs::write(base.join("vault/vault.db"), "db").unwrap();

        move_data_folder(&base).unwrap();

        assert!(!base.join("vault").exists());
        assert_eq!(fs::read_to_string(base.join("efitra/efitra.db")).unwrap(), "db");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn prefers_the_newest_old_name() {
        let base = temp_dir();
        fs::create_dir_all(base.join("vault")).unwrap();
        fs::create_dir_all(base.join("warai")).unwrap();
        fs::write(base.join("vault/vault.db"), "older").unwrap();
        fs::write(base.join("warai/warai.db"), "newer").unwrap();

        move_data_folder(&base).unwrap();

        assert_eq!(fs::read_to_string(base.join("efitra/efitra.db")).unwrap(), "newer");
        assert!(base.join("vault/vault.db").exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn leaves_an_existing_new_folder_alone() {
        let base = temp_dir();
        fs::create_dir_all(base.join("warai")).unwrap();
        fs::create_dir_all(base.join("efitra")).unwrap();
        fs::write(base.join("warai/warai.db"), "old").unwrap();
        fs::write(base.join("efitra/efitra.db"), "new").unwrap();

        move_data_folder(&base).unwrap();

        assert_eq!(fs::read_to_string(base.join("warai/warai.db")).unwrap(), "old");
        assert_eq!(fs::read_to_string(base.join("efitra/efitra.db")).unwrap(), "new");
        fs::remove_dir_all(base).unwrap();
    }
}
