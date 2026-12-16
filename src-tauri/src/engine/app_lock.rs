//! App lock (Settings > Privacy). Off by default.
//!
//! - Off: no password, and the database isn't encrypted.
//! - On: a password and 12 recovery words, and the database is encrypted
//!   (see `db_key`). The password or the words open it; without either,
//!   nobody can read it, not even the user.
//!
//! While locked, the backend refuses every request except those in
//! `ALLOWED_WHILE_LOCKED`. A local answer being written is finished and
//! saved first; then the database is closed and its key forgotten
//! (`close_when_locked`), so a locked Efitra holds neither in memory.
//! Locking after a time without use is decided here too (`touch`,
//! `idle_lock_due`), not by a timer in the window, which can be slowed
//! down while the window is hidden.
//!
//! Builds from 2026-11-13 had a lock without encryption, kept as an
//! Argon2id hash in the settings table ("legacy"). It still unlocks, and
//! Efitra then offers to set up the words and encrypt.

use crate::engine::db::{self, Database};
use crate::engine::db_key::{self, Key, Slot};
use crate::engine::recovery::{self, Entropy, Lang, ParseError};
use argon2::password_hash::{PasswordHash, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const LEGACY_HASH_KEY: &str = "app_lock_hash";
const AFTER_KEY: &str = "app_lock_after";
/// Left by builds that had a recovery-word reminder: removed when the
/// lock is turned on or off, or the words are replaced.
const OLD_REMINDER_KEYS: [&str; 3] = ["recovery_checks", "recovery_next_check", "recovery_reminder"];
/// Minutes without use before locking; 0 = only when Efitra opens.
pub const DEFAULT_AFTER_MINUTES: u32 = 15;
const AFTER_CHOICES: [u32; 5] = [5, 15, 30, 60, 0];
pub const MIN_PASSWORD_CHARS: usize = 8;
/// Wrong passwords allowed before each new try has to wait.
const FREE_TRIES: u32 = 5;
const MAX_WAIT_SECS: u64 = 30;

/// The only commands that work while locked.
pub const ALLOWED_WHILE_LOCKED: [&str; 4] =
    ["app_lock_status", "app_lock_unlock", "app_lock_recover", "app_lock_word_list"];

/// When the user last used Efitra (the window reports it, see `touch`), in
/// seconds since 1970: the wall clock, so time asleep counts too.
static LAST_USE: Mutex<u64> = Mutex::new(0);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The user did something in the window.
pub fn touch() {
    if let Ok(mut last) = LAST_USE.lock() {
        *last = now_secs();
    }
}

/// True when the lock is on, open, and the time without use chosen in
/// Settings has passed.
pub fn idle_lock_due(db: &Database) -> bool {
    if is_locked() || !enabled(db) {
        return false;
    }
    let minutes = after_minutes(db) as u64;
    let last = LAST_USE.lock().map(|l| *l).unwrap_or(0);
    if last == 0 {
        // Not used yet since launch: counts from now.
        touch();
        return false;
    }
    minutes > 0 && now_secs().saturating_sub(last) >= minutes * 60
}

/// Once locked: closes the encrypted database and forgets its key. Called
/// when nothing is being written to it any more (see lib.rs). Unlocking
/// opens it again. A lock without encryption (from older builds) has
/// nothing to close.
pub fn close_when_locked(db: &Database) {
    if is_locked() && encrypted() {
        db.close();
        db_key::remember(None);
    }
}

static LOCKED: AtomicBool = AtomicBool::new(false);
/// Why the database couldn't be opened at launch, if it couldn't (shown on
/// the lock screen instead of the password field).
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);
static DB_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Words shown while turning the lock on or making new ones, until saved.
static PENDING_WORDS: Mutex<Option<(Entropy, Lang)>> = Mutex::new(None);

struct Tries {
    wrong: u32,
    next_try: Option<Instant>,
}
static TRIES: Mutex<Tries> = Mutex::new(Tries { wrong: 0, next_try: None });

#[derive(Serialize)]
pub struct Status {
    pub enabled: bool,
    pub locked: bool,
    /// The data is encrypted (lock on with a key file).
    pub encrypted: bool,
    /// Lock from before encryption: words and encryption still to set up.
    pub legacy: bool,
    pub after_minutes: u32,
    /// Seconds before the next password can be tried (0 = now).
    pub retry_in: u64,
    /// "missing_key" when the database is encrypted but its key file is
    /// gone, or another reason it couldn't be opened.
    pub problem: Option<String>,
}

#[derive(Serialize)]
pub struct UnlockResult {
    pub ok: bool,
    pub retry_in: u64,
    /// For recovery words: "count", "unknown:<position>", "checksum" or
    /// "wrong" when they didn't open it.
    pub error: Option<String>,
    /// True when this unlock opened the database (the lock was on at
    /// launch): what waits for the database runs now.
    #[serde(skip)]
    pub opened: bool,
}

impl UnlockResult {
    fn refused(retry_in: u64, error: Option<String>) -> Self {
        UnlockResult { ok: false, retry_in, error, opened: false }
    }
}

fn db_path() -> Result<PathBuf, String> {
    DB_PATH.lock().ok().and_then(|p| p.clone()).ok_or_else(|| "Database path not set".to_string())
}

fn set_problem(problem: &str) {
    if let Ok(mut p) = PROBLEM.lock() {
        *p = Some(problem.to_string());
    }
    LOCKED.store(true, Ordering::SeqCst);
}

fn problem() -> Option<String> {
    PROBLEM.lock().ok().and_then(|p| p.clone())
}

/// At launch. Lock off: opens the database. Lock on: leaves it closed until
/// unlocked. Also finishes what a crash may have interrupted while the lock
/// was being turned on or off.
pub fn start(path: &Path, db: &Database) {
    if let Ok(mut p) = DB_PATH.lock() {
        *p = Some(path.to_path_buf());
    }
    let pending = db_key::pending_key_file_path(path);
    if pending.exists() {
        if db::is_encrypted(path) {
            // Encrypted, but stopped before the key file got its name.
            let _ = std::fs::rename(&pending, db_key::key_file_path(path));
        } else {
            let _ = db_key::remove(&pending);
        }
    }
    if db_key::key_file_exists(path) {
        if db::is_plain(path) {
            // Decrypted, but stopped before the key file was removed.
            let _ = db_key::remove(&db_key::key_file_path(path));
        } else {
            LOCKED.store(true, Ordering::SeqCst);
            return;
        }
    }
    if db::is_encrypted(path) {
        return set_problem("missing_key");
    }
    if let Err(e) = db.open_plain(path) {
        return set_problem(&e);
    }
    LOCKED.store(legacy_hash(db).is_some(), Ordering::SeqCst);
}

pub fn is_locked() -> bool {
    LOCKED.load(Ordering::SeqCst)
}

fn encrypted() -> bool {
    db_path().map(|p| db_key::key_file_exists(&p)).unwrap_or(false)
}

fn enabled(db: &Database) -> bool {
    encrypted() || legacy_hash(db).is_some()
}

pub fn status(db: &Database) -> Status {
    Status {
        enabled: enabled(db),
        locked: is_locked(),
        encrypted: encrypted(),
        legacy: !encrypted() && legacy_hash(db).is_some(),
        after_minutes: after_minutes(db),
        retry_in: retry_in(),
        problem: problem(),
    }
}

pub fn lock(db: &Database) -> Result<(), String> {
    if !enabled(db) {
        return Err("no_password".into());
    }
    LOCKED.store(true, Ordering::SeqCst);
    Ok(())
}

/// Opens the database with the key if it isn't open yet; true if it was
/// opened now.
fn open_with(db: &Database, key: &Key) -> Result<bool, String> {
    if db.is_open() {
        return Ok(false);
    }
    db.open_with_key(&db_path()?, key)?;
    Ok(true)
}

pub fn unlock(db: &Database, password: &str) -> Result<UnlockResult, String> {
    if problem().is_some() {
        return Err("problem".into());
    }
    let wait = retry_in();
    if wait > 0 {
        return Ok(UnlockResult::refused(wait, None));
    }
    if !enabled(db) {
        // No password any more: nothing to unlock.
        LOCKED.store(false, Ordering::SeqCst);
        return Ok(UnlockResult { ok: true, retry_in: 0, error: None, opened: false });
    }
    let opened = if encrypted() {
        match db_key::unlock(&db_path()?, Slot::Password, password.as_bytes())? {
            Some(key) => open_with(db, &key)?,
            None => return Ok(UnlockResult::refused(count_wrong(), None)),
        }
    } else {
        match legacy_hash(db) {
            Some(hash) if verify_legacy(&hash, password) => false,
            _ => return Ok(UnlockResult::refused(count_wrong(), None)),
        }
    };
    count_right();
    LOCKED.store(false, Ordering::SeqCst);
    Ok(UnlockResult { ok: true, retry_in: 0, error: None, opened })
}

/// Forgotten password: the recovery words open the key, then a new
/// password locks it.
pub fn recover(db: &Database, words: &[String], new_password: &str) -> Result<UnlockResult, String> {
    if problem().is_some() {
        return Err("problem".into());
    }
    check_length(new_password)?;
    let wait = retry_in();
    if wait > 0 {
        return Ok(UnlockResult::refused(wait, None));
    }
    if !encrypted() {
        return Err("no_words".into());
    }
    let entropy = match recovery::parse(words) {
        Ok(e) => e,
        // Typing mistakes are caught before trying, and don't count.
        Err(ParseError::Count) => return Ok(UnlockResult::refused(0, Some("count".into()))),
        Err(ParseError::Unknown(n)) => return Ok(UnlockResult::refused(0, Some(format!("unknown:{n}")))),
        Err(ParseError::Checksum) => return Ok(UnlockResult::refused(0, Some("checksum".into()))),
    };
    let path = db_path()?;
    let Some(key) = db_key::unlock(&path, Slot::Recovery, &entropy)? else {
        return Ok(UnlockResult::refused(count_wrong(), Some("wrong".into())));
    };
    count_right();
    db_key::relock(&path, Slot::Password, &key, new_password.as_bytes())?;
    let opened = open_with(db, &key)?;
    LOCKED.store(false, Ordering::SeqCst);
    Ok(UnlockResult { ok: true, retry_in: 0, error: None, opened })
}

/// New recovery words to show (kept until `enable` or `replace_words`).
pub fn new_words(lang: &str) -> Result<Vec<String>, String> {
    let entropy = recovery::new_entropy()?;
    let lang = Lang::from_code(lang);
    *PENDING_WORDS.lock().map_err(|e| e.to_string())? = Some((entropy, lang));
    Ok(recovery::words(&entropy, lang))
}

fn pending_words() -> Result<(Entropy, Lang), String> {
    PENDING_WORDS.lock().map_err(|e| e.to_string())?.ok_or_else(|| "no_words".to_string())
}

/// The words being shown, as a text file the user chose to save.
pub fn save_words(path: &str, heading: &str, note: &str) -> Result<(), String> {
    let (entropy, lang) = pending_words()?;
    let list = recovery::words(&entropy, lang);
    let mut text = format!("{heading}\r\n{}\r\n\r\n", chrono::Local::now().format("%Y-%m-%d"));
    for (i, w) in list.iter().enumerate() {
        text.push_str(&format!("{:>2}. {w}\r\n", i + 1));
    }
    text.push_str(&format!("\r\n{note}\r\n"));
    std::fs::write(path, text).map_err(|e| format!("Couldn't write the file: {e}"))
}

/// Turning the lock on (or finishing a lock from before encryption): makes
/// the key, encrypts the database, keeps the key locked with the password
/// and the words shown by `new_words`.
pub fn enable(db: &Database, password: &str) -> Result<(), String> {
    if encrypted() {
        return Err("already_on".into());
    }
    check_length(password)?;
    let (entropy, _) = pending_words()?;
    let path = db_path()?;
    check_free_space(&path)?;
    let key = db_key::new_key()?;
    // The key file is written first under a temporary name, so the
    // database is never encrypted without a way to open it.
    let pending = db_key::pending_key_file_path(&path);
    db_key::create(&pending, &key, password, &entropy)?;
    if let Err(e) = db.convert(&path, None, Some(&key)) {
        let _ = db_key::remove(&pending);
        return Err(e);
    }
    std::fs::rename(&pending, db_key::key_file_path(&path)).map_err(|e| e.to_string())?;
    drop_legacy_hash(db)?;
    drop_old_reminder(db)?;
    clear_pending();
    Ok(())
}

/// Turning the lock off: decrypts the database and removes the key file.
pub fn disable(db: &Database, password: &str) -> Result<(), String> {
    if !encrypted() {
        // Lock from before encryption: only the hash to remove.
        check_legacy(db, password)?;
        drop_legacy_hash(db)?;
        LOCKED.store(false, Ordering::SeqCst);
        return Ok(());
    }
    let key = check_password(password)?;
    let path = db_path()?;
    check_free_space(&path)?;
    db.convert(&path, Some(&key), None)?;
    db_key::remove(&db_key::key_file_path(&path))?;
    drop_old_reminder(db)?;
    LOCKED.store(false, Ordering::SeqCst);
    Ok(())
}

pub fn change(db: &Database, current: &str, new: &str) -> Result<(), String> {
    check_length(new)?;
    if !encrypted() {
        return Err("legacy".into());
    }
    let key = check_password(current)?;
    let _ = db;
    db_key::relock(&db_path()?, Slot::Password, &key, new.as_bytes())
}

/// New recovery words (from `new_words`): the old ones stop working.
pub fn replace_words(db: &Database, password: &str) -> Result<(), String> {
    let key = check_password(password)?;
    let (entropy, _) = pending_words()?;
    db_key::relock(&db_path()?, Slot::Recovery, &key, &entropy)?;
    drop_old_reminder(db)?;
    clear_pending();
    Ok(())
}

pub fn set_after(db: &Database, minutes: u32) -> Result<(), String> {
    if !AFTER_CHOICES.contains(&minutes) {
        return Err("bad_choice".into());
    }
    set_setting(db, AFTER_KEY, &minutes.to_string())
}

fn drop_old_reminder(db: &Database) -> Result<(), String> {
    for k in OLD_REMINDER_KEYS {
        db.execute("DELETE FROM settings WHERE key = ?1", &[&k])?;
    }
    Ok(())
}

/// Every word of the three lists, accents removed, so the recovery screen
/// can mark unknown words as they're typed.
pub fn word_list() -> Vec<String> {
    recovery::all_normalized()
}

// ---- Helpers ----

fn clear_pending() {
    if let Ok(mut p) = PENDING_WORDS.lock() {
        *p = None;
    }
}

fn check_length(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err("too_short".into());
    }
    Ok(())
}

/// Encrypting or decrypting writes a full copy before the old file goes:
/// that much free space is needed, plus a margin.
fn check_free_space(path: &Path) -> Result<(), String> {
    let needed = db::size_on_disk(path) + db::size_on_disk(path) / 10 + 50 * 1024 * 1024;
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let free = disks
        .list()
        .iter()
        .filter(|d| path.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space());
    match free {
        Some(free) if free < needed => Err(format!("no_space:{}", needed)),
        _ => Ok(()),
    }
}

/// The key, if `password` opens it; wrong answers count like on the lock
/// screen.
fn check_password(password: &str) -> Result<Key, String> {
    if retry_in() > 0 {
        return Err("wait".into());
    }
    match db_key::unlock(&db_path()?, Slot::Password, password.as_bytes())? {
        Some(key) => {
            count_right();
            Ok(key)
        }
        None => {
            count_wrong();
            Err("wrong_password".into())
        }
    }
}

fn check_legacy(db: &Database, password: &str) -> Result<(), String> {
    if retry_in() > 0 {
        return Err("wait".into());
    }
    let hash = legacy_hash(db).ok_or("no_password")?;
    if verify_legacy(&hash, password) {
        count_right();
        Ok(())
    } else {
        count_wrong();
        Err("wrong_password".into())
    }
}

fn count_right() {
    if let Ok(mut tries) = TRIES.lock() {
        tries.wrong = 0;
        tries.next_try = None;
    }
}

/// Counts a wrong password; returns the wait before the next try.
fn count_wrong() -> u64 {
    let Ok(mut tries) = TRIES.lock() else { return 0 };
    tries.wrong += 1;
    let wait = wait_after(tries.wrong);
    tries.next_try = (wait > 0).then(|| Instant::now() + Duration::from_secs(wait));
    wait
}

fn legacy_hash(db: &Database) -> Option<String> {
    setting(db, LEGACY_HASH_KEY).filter(|h| !h.is_empty())
}

fn drop_legacy_hash(db: &Database) -> Result<(), String> {
    db.execute("DELETE FROM settings WHERE key = ?1", &[&LEGACY_HASH_KEY]).map(|_| ())
}

fn after_minutes(db: &Database) -> u32 {
    setting(db, AFTER_KEY)
        .and_then(|v| v.parse().ok())
        .filter(|m| AFTER_CHOICES.contains(m))
        .unwrap_or(DEFAULT_AFTER_MINUTES)
}

fn setting(db: &Database, key: &str) -> Option<String> {
    db.query_rows("SELECT value FROM settings WHERE key = ?1", &[&key])
        .ok()?
        .first()
        .and_then(|r| r["value"].as_str().map(|s| s.to_string()))
}

fn set_setting(db: &Database, key: &str, value: &str) -> Result<(), String> {
    db.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", &[&key, &value]).map(|_| ())
}

/// 0 for the first five wrong tries, then 2, 4, 8, 16, 30, 30... seconds.
fn wait_after(wrong: u32) -> u64 {
    if wrong < FREE_TRIES {
        return 0;
    }
    let step = (wrong - FREE_TRIES).min(5);
    (2u64 << step).min(MAX_WAIT_SECS)
}

fn retry_in() -> u64 {
    let Ok(tries) = TRIES.lock() else { return 0 };
    match tries.next_try {
        Some(t) => t.saturating_duration_since(Instant::now()).as_secs_f64().ceil() as u64,
        None => 0,
    }
}

/// The hash a lock from before encryption was saved as (Argon2id, 64 MiB,
/// 3 passes; the settings are in the hash itself).
fn verify_legacy(hash: &str, password: &str) -> bool {
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(64 * 1024, 3, 1, None).expect("argon2 params"));
    PasswordHash::new(hash)
        .map(|parsed| argon.verify_password(password.as_bytes(), &parsed).is_ok())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_hash_still_checks() {
        use argon2::password_hash::{PasswordHasher, SaltString};
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(64 * 1024, 3, 1, None).unwrap());
        let salt = SaltString::encode_b64(uuid::Uuid::new_v4().as_bytes()).unwrap();
        let h = argon.hash_password(b"correct horse", &salt).unwrap().to_string();
        assert!(verify_legacy(&h, "correct horse"));
        assert!(!verify_legacy(&h, "correct hors"));
        assert!(!verify_legacy("not a hash", "correct horse"));
    }

    #[test]
    fn waits_grow_after_five_wrong_tries() {
        let waits: Vec<u64> = (1..=11).map(wait_after).collect();
        assert_eq!(waits, vec![0, 0, 0, 0, 2, 4, 8, 16, 30, 30, 30]);
    }

    /// The whole lifecycle on a temporary database. One test, because the
    /// lock's state is global to the process.
    #[test]
    fn turn_on_unlock_recover_change_turn_off() {
        let dir = std::env::temp_dir().join(format!("efitra-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("efitra.db");

        let db = Database::closed();
        start(&path, &db);
        assert!(db.is_open() && !is_locked() && !status(&db).enabled);
        db.execute("INSERT INTO settings (key, value) VALUES ('diary', 'dear diary 4242')", &[]).unwrap();

        // On: words, then encryption.
        assert_eq!(enable(&db, "longenough").err().as_deref(), Some("no_words"));
        let words = new_words("fr").unwrap();
        assert_eq!(enable(&db, "short").err().as_deref(), Some("too_short"));
        enable(&db, "longenough").unwrap();
        assert!(db::is_encrypted(&path) && status(&db).encrypted);

        // Next launch: locked, closed until the password.
        drop(db);
        let db = Database::closed();
        start(&path, &db);
        assert!(is_locked() && !db.is_open());
        let r = unlock(&db, "wrongwrong").unwrap();
        assert!(!r.ok);
        let r = unlock(&db, "longenough").unwrap();
        assert!(r.ok && r.opened && db.is_open() && !is_locked());
        assert_eq!(setting(&db, "diary").as_deref(), Some("dear diary 4242"));

        // Forgotten password: the words (sloppy) and a new password.
        drop(db);
        let db = Database::closed();
        start(&path, &db);
        let mut typed = words.clone();
        typed[2] = "zzzzq".into();
        let r = recover(&db, &typed, "brandnewpw").unwrap();
        assert_eq!(r.error.as_deref(), Some("unknown:3"));
        let typed: Vec<String> = words.iter().map(|w| recovery::normalize(w).chars().take(4).collect()).collect();
        let r = recover(&db, &typed, "brandnewpw").unwrap();
        assert!(r.ok && r.opened);
        assert_eq!(check_password("longenough").err().as_deref(), Some("wrong_password"));
        count_right();

        // Change password, new words (the old ones stop working).
        change(&db, "brandnewpw", "thirdpassword").unwrap();
        let new = new_words("en").unwrap();
        replace_words(&db, "thirdpassword").unwrap();
        let p = db_path().unwrap();
        let old_bits = recovery::parse(&words).unwrap();
        assert!(db_key::unlock(&p, Slot::Recovery, &old_bits).unwrap().is_none());
        let new_bits = recovery::parse(&new).unwrap();
        assert!(db_key::unlock(&p, Slot::Recovery, &new_bits).unwrap().is_some());

        // Off: decrypted, no key file.
        disable(&db, "thirdpassword").unwrap();
        assert!(db::is_plain(&path) && !db_key::key_file_exists(&path) && !status(&db).enabled);
        assert_eq!(setting(&db, "diary").as_deref(), Some("dear diary 4242"));
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
