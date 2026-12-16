//! API keys and tokens, stored in the OS credential store (Windows
//! Credential Manager, macOS Keychain, Secret Service on Linux) instead of
//! the SQLite file, so a copied or synced efitra.db never carries them.

use keyring::{Entry, Error};

const SERVICE: &str = crate::engine::rename::IDENTIFIER;

fn entry(name: &str) -> Result<Entry, String> {
    Entry::new(SERVICE, name).map_err(|e| format!("Credential store unavailable: {}", e))
}

pub fn set(name: &str, value: &str) -> Result<(), String> {
    entry(name)?
        .set_password(value)
        .map_err(|e| format!("Couldn't save to the system credential store: {}", e))
}

/// `Ok(None)` when nothing is stored under `name`.
pub fn get(name: &str) -> Result<Option<String>, String> {
    match entry(name)?.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(Error::NoEntry) => from_old_name(name),
        Err(e) => Err(format!("Couldn't read from the system credential store: {}", e)),
    }
}

/// A key saved while the app had an old name (Waraï, Vault): moved under the
/// new name the first time it's read. If saving it again fails, it stays
/// where it was.
fn from_old_name(name: &str) -> Result<Option<String>, String> {
    for (_, id) in crate::engine::rename::OLD_NAMES {
        let Ok(old) = Entry::new(id, name) else { continue };
        if let Ok(v) = old.get_password() {
            if set(name, &v).is_ok() {
                let _ = old.delete_credential();
            }
            return Ok(Some(v));
        }
    }
    Ok(None)
}

pub fn delete(name: &str) -> Result<(), String> {
    for (_, id) in crate::engine::rename::OLD_NAMES {
        if let Ok(old) = Entry::new(id, name) {
            let _ = old.delete_credential();
        }
    }
    match entry(name)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Couldn't remove from the system credential store: {}", e)),
    }
}

pub fn provider_key_name(provider_id: &str) -> String {
    format!("provider:{}", provider_id)
}

#[cfg(test)]
mod tests {
    // Talks to the real OS credential store.
    #[test]
    fn round_trip() {
        let name = "test:round-trip";
        super::set(name, "sk-test-1234").unwrap();
        assert_eq!(super::get(name).unwrap().as_deref(), Some("sk-test-1234"));
        super::delete(name).unwrap();
        assert_eq!(super::get(name).unwrap(), None);
        super::delete(name).unwrap(); // deleting twice is fine
    }
}
