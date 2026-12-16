//! The database key, used only while the App lock is on.
//!
//! Turning the lock on makes a random 256-bit key and encrypts the
//! database with it (SQLCipher). The key is never saved as itself: the
//! file `efitra.key`, next to the database, holds it locked twice, once
//! with the password and once with the recovery words. Each lock is
//! Argon2id (slow on purpose, so guessing is slow) then XChaCha20-Poly1305.
//! Without the password or the words, the database can't be read.
//!
//! Changing the password or the words only locks the same key again, so
//! it's instant. With the lock off there is no key and no encryption.

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub type Key = [u8; 32];

/// The key of the open database, kept while Efitra runs (an auto-lock
/// doesn't drop it, so work already running can finish).
static CURRENT: Mutex<Option<Key>> = Mutex::new(None);

pub fn remember(key: Option<&Key>) {
    if let Ok(mut k) = CURRENT.lock() {
        *k = key.copied();
    }
}

/// The key in memory (to open the database again after a failed move of
/// the data folder; the security eval checks what it can open).
pub fn current() -> Option<Key> {
    CURRENT.lock().ok().and_then(|k| *k)
}

pub fn new_key() -> Result<Key, String> {
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
    Ok(key)
}

pub fn to_hex(key: &Key) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub fn from_hex_for_tests(s: &str) -> Key {
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex");
    }
    key
}

/// The two ways to open the key.
#[derive(Clone, Copy)]
pub enum Slot {
    Password,
    Recovery,
}

#[derive(Serialize, Deserialize, Clone)]
struct Locked {
    /// Argon2id settings, kept so they can be raised later without
    /// breaking older files.
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String,
    nonce: String,
    /// The database key, locked (ciphertext + tag).
    key: String,
}

#[derive(Serialize, Deserialize)]
struct KeyFile {
    version: u32,
    password: Locked,
    recovery: Locked,
}

pub fn key_file_path(db_path: &Path) -> PathBuf {
    db_path.with_extension("key")
}

/// Written while the lock is being turned on, renamed to `efitra.key` once
/// the database is encrypted. A crash in between leaves this one, never a
/// key file next to a database it doesn't open.
pub fn pending_key_file_path(db_path: &Path) -> PathBuf {
    db_path.with_extension("key.pending")
}

pub fn key_file_exists(db_path: &Path) -> bool {
    key_file_path(db_path).is_file()
}

const M_KIB: u32 = 64 * 1024;
const T: u32 = 3;
const P: u32 = 1;

fn derive(secret: &[u8], salt: &[u8], m_kib: u32, t: u32, p: u32) -> Result<Key, String> {
    let params = Params::new(m_kib, t, p, Some(32)).map_err(|e| e.to_string())?;
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(secret, salt, &mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn lock(key: &Key, secret: &[u8]) -> Result<Locked, String> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 24];
    getrandom::getrandom(&mut salt).map_err(|e| e.to_string())?;
    getrandom::getrandom(&mut nonce).map_err(|e| e.to_string())?;
    let wrap = derive(secret, &salt, M_KIB, T, P)?;
    let locked = XChaCha20Poly1305::new((&wrap).into())
        .encrypt(XNonce::from_slice(&nonce), key.as_slice())
        .map_err(|_| "Couldn't lock the database key.".to_string())?;
    Ok(Locked { m_kib: M_KIB, t: T, p: P, salt: B64.encode(salt), nonce: B64.encode(nonce), key: B64.encode(locked) })
}

fn open(locked: &Locked, secret: &[u8]) -> Result<Option<Key>, String> {
    let damaged = || "The key file is damaged.".to_string();
    let salt = B64.decode(&locked.salt).map_err(|_| damaged())?;
    let nonce = B64.decode(&locked.nonce).map_err(|_| damaged())?;
    let data = B64.decode(&locked.key).map_err(|_| damaged())?;
    if nonce.len() != 24 {
        return Err(damaged());
    }
    let wrap = derive(secret, &salt, locked.m_kib, locked.t, locked.p)?;
    match XChaCha20Poly1305::new((&wrap).into()).decrypt(XNonce::from_slice(&nonce), data.as_slice()) {
        Ok(plain) => plain.try_into().map(Some).map_err(|_| damaged()),
        Err(_) => Ok(None), // wrong password or words
    }
}

fn read(path: &Path) -> Result<KeyFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Couldn't read the key file: {e}"))?;
    serde_json::from_str(&text).map_err(|_| "The key file is damaged.".to_string())
}

/// Written to a temporary file first, so a crash never leaves half a key
/// file.
fn write(path: &Path, file: &KeyFile) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let json = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).map_err(|e| format!("Couldn't save the key file: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("Couldn't save the key file: {e}"))
}

/// A new key file at `path` (the pending one while turning the lock on).
pub fn create(path: &Path, key: &Key, password: &str, recovery: &[u8]) -> Result<(), String> {
    let file = KeyFile { version: 2, password: lock(key, password.as_bytes())?, recovery: lock(key, recovery)? };
    write(path, &file)
}

/// The key, if `secret` (password, or recovery-word bits) opens that slot.
pub fn unlock(db_path: &Path, slot: Slot, secret: &[u8]) -> Result<Option<Key>, String> {
    let file = read(&key_file_path(db_path))?;
    match slot {
        Slot::Password => open(&file.password, secret),
        Slot::Recovery => open(&file.recovery, secret),
    }
}

/// Locks the same key again with a new password or new words.
pub fn relock(db_path: &Path, slot: Slot, key: &Key, secret: &[u8]) -> Result<(), String> {
    let path = key_file_path(db_path);
    let mut file = read(&path)?;
    match slot {
        Slot::Password => file.password = lock(key, secret)?,
        Slot::Recovery => file.recovery = lock(key, secret)?,
    }
    write(&path, &file)
}

pub fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Couldn't remove the key file: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_slot_opens_only_with_its_secret() {
        let dir = std::env::temp_dir().join(format!("efitra-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("efitra.db");
        let key = new_key().unwrap();
        let words = [7u8; 16];
        create(&key_file_path(&db), &key, "correct horse", &words).unwrap();
        let text = std::fs::read_to_string(key_file_path(&db)).unwrap();
        assert!(!text.contains(&to_hex(&key)) && !text.contains("correct horse"));
        assert_eq!(unlock(&db, Slot::Password, b"correct horse").unwrap(), Some(key));
        assert_eq!(unlock(&db, Slot::Password, b"correct hors").unwrap(), None);
        assert_eq!(unlock(&db, Slot::Recovery, &words).unwrap(), Some(key));
        assert_eq!(unlock(&db, Slot::Recovery, &[8u8; 16]).unwrap(), None);
        // A new password: the words still work, the old password doesn't.
        relock(&db, Slot::Password, &key, b"battery staple").unwrap();
        assert_eq!(unlock(&db, Slot::Password, b"correct horse").unwrap(), None);
        assert_eq!(unlock(&db, Slot::Password, b"battery staple").unwrap(), Some(key));
        assert_eq!(unlock(&db, Slot::Recovery, &words).unwrap(), Some(key));
        remove(&key_file_path(&db)).unwrap();
        assert!(!key_file_exists(&db));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
