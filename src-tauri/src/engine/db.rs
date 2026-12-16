use crate::engine::db_key::{self, Key};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// Efitra's database. Unencrypted while the App lock is off. While it's on,
/// encrypted with SQLCipher (see `db_key`) and not open until the password
/// or the recovery words unlock it: until then every query answers
/// "locked".
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Option<Connection>>>,
}

/// The first bytes of an unencrypted SQLite file. An encrypted file starts
/// with random bytes.
const PLAIN_HEADER: &[u8] = b"SQLite format 3\0";

impl Database {
    /// Not open yet: see `open_plain` and `open_with_key`.
    pub fn closed() -> Self {
        Self { conn: Arc::new(Mutex::new(None)) }
    }

    pub fn is_open(&self) -> bool {
        self.conn.lock().map(|c| c.is_some()).unwrap_or(false)
    }

    /// The unencrypted database (App lock off), created if needed.
    pub fn open_plain(&self, path: &Path) -> Result<(), String> {
        prepare_folder(path)?;
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        self.install(conn)
    }

    /// The encrypted database (App lock on), with its key.
    pub fn open_with_key(&self, path: &Path, key: &Key) -> Result<(), String> {
        prepare_folder(path)?;
        let conn = connect(path, key)?;
        self.install(conn)?;
        db_key::remember(Some(key));
        Ok(())
    }

    fn install(&self, conn: Connection) -> Result<(), String> {
        set_pragmas(&conn)?;
        *self.conn.lock().map_err(|e| e.to_string())? = Some(conn);
        self.init_core_tables().map_err(|e| e.to_string())
    }

    /// Encrypts the open database with `to`, or decrypts it (`to` = None),
    /// in place. `from` is its current key (None if unencrypted). While it
    /// runs, queries don't wait: they answer "locked" (a chat reply that
    /// couldn't be saved then says so in the chat). If anything fails, the
    /// database stays as it was and is opened again as before.
    pub fn convert(&self, path: &Path, from: Option<&Key>, to: Option<&Key>) -> Result<(), String> {
        let mut guard = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = guard.take().ok_or("locked")?;
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        drop(conn);
        let result = convert_file(path, from, to);
        let reopen = match (&result, to, from) {
            (Ok(()), Some(k), _) | (Err(_), _, Some(k)) => connect(path, k),
            _ => Connection::open(path).map_err(|e| e.to_string()),
        }?;
        set_pragmas(&reopen)?;
        *guard = Some(reopen);
        drop(guard);
        self.init_core_tables().map_err(|e| e.to_string())?;
        if result.is_ok() {
            db_key::remember(to);
        }
        result
    }

    /// Closes the database (moving the data folder): queries answer
    /// "locked" until it's opened again.
    pub fn close(&self) {
        if let Ok(mut guard) = self.conn.lock() {
            if let Some(conn) = guard.take() {
                let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
            }
        }
    }

    #[cfg(test)]
    pub fn open(db_path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let db = Self::closed();
        db.open_with_key(db_path, &db_key::new_key()?)?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("in-memory database");
        let db = Self { conn: Arc::new(Mutex::new(Some(conn))) };
        db.init_core_tables().expect("core tables");
        db
    }

    /// The open connection, or "locked" while the App lock keeps the key.
    fn conn(&self) -> Result<MutexGuard<'_, Option<Connection>>, String> {
        let guard = self.conn.lock().map_err(|e| e.to_string())?;
        if guard.is_none() {
            return Err("locked".into());
        }
        Ok(guard)
    }

    pub fn db_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
        let db = crate::engine::location::data_dir().ok_or("Could not find data directory")?.join("efitra.db");
        // Until the move from an old name has gone through (see rename.rs),
        // keep using the old file rather than starting an empty one.
        if !db.exists() && !crate::engine::location::is_moved() {
            let data_dir = dirs_next::data_dir().ok_or("Could not find data directory")?;
            if let Some(old) = crate::engine::rename::old_db(&data_dir) {
                return Ok(old);
            }
        }
        Ok(db)
    }

    fn init_core_tables(&self) -> Result<(), Box<dyn std::error::Error>> {
        let guard = self.conn()?;
        let conn = guard.as_ref().expect("checked by conn()");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS conversations (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                module TEXT,
                title TEXT
            );
            CREATE TABLE IF NOT EXISTS messages (
                id TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                tool_call TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (conversation_id) REFERENCES conversations(id)
            );
            CREATE TABLE IF NOT EXISTS module_migrations (
                module TEXT NOT NULL,
                version INTEGER NOT NULL,
                applied_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (module, version)
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )?;
        // Existing DBs from before `title` existed won't get it from
        // CREATE TABLE IF NOT EXISTS — add it, ignoring the "duplicate
        // column" error on every run after the first.
        let _ = conn.execute("ALTER TABLE conversations ADD COLUMN title TEXT", []);
        // Which model answered and in which mode (closed/private/open), so a
        // reopened chat shows each reply as it was.
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN model TEXT", []);
        let _ = conn.execute("ALTER TABLE messages ADD COLUMN mode TEXT", []);
        Ok(())
    }

    pub fn run_module_migration(
        &self,
        module: &str,
        version: i32,
        sql: &str,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let guard = self.conn()?;
        let conn = guard.as_ref().expect("checked by conn()");
        let already_applied: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM module_migrations WHERE module = ?1 AND version = ?2",
            [module, &version.to_string()],
            |row| row.get(0),
        )?;

        if !already_applied {
            conn.execute_batch(sql)?;
            conn.execute(
                "INSERT INTO module_migrations (module, version) VALUES (?1, ?2)",
                [module, &version.to_string()],
            )?;
        }
        Ok(())
    }

    pub fn execute(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::types::ToSql],
    ) -> Result<usize, String> {
        let guard = self.conn()?;
        let conn = guard.as_ref().expect("checked by conn()");
        conn.execute(sql, params).map_err(|e| e.to_string())
    }

    /// "Delete all data": empties every table in the file (spreadsheet
    /// tables are dropped) and keeps only the schema and the migration
    /// record, then rewrites the file so nothing deleted stays on disk.
    /// The list comes from the file itself, so a table added later can't be
    /// forgotten here.
    pub fn erase_all(&self) -> Result<(), String> {
        let err = |e: rusqlite::Error| e.to_string();
        self.with_conn(|conn| {
            let tables: Vec<(String, String)> = conn
                .prepare("SELECT name, COALESCE(sql, '') FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
                .map_err(err)?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(err)?
                .collect::<Result<_, _>>()
                .map_err(err)?;
            let virtuals: Vec<&str> = tables
                .iter()
                .filter(|(_, sql)| sql.trim_start().to_ascii_uppercase().starts_with("CREATE VIRTUAL"))
                .map(|(name, _)| name.as_str())
                .collect();
            let mut batch = String::from("BEGIN; PRAGMA defer_foreign_keys = ON;");
            for (name, _) in &tables {
                // A full-text index's own storage tables empty with it.
                let shadow = virtuals.iter().any(|v| name != v && name.starts_with(&format!("{v}_")));
                if name == "module_migrations" || shadow {
                    continue;
                }
                let quoted = format!("\"{}\"", name.replace('"', "\"\""));
                let sheet = name.strip_prefix("sheet_").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_hexdigit()));
                if sheet {
                    batch.push_str(&format!("DROP TABLE {quoted};"));
                } else {
                    batch.push_str(&format!("DELETE FROM {quoted};"));
                }
            }
            batch.push_str("COMMIT; PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
            conn.execute_batch(&batch).map_err(|e| {
                // Leave nothing half-erased behind an open transaction.
                let _ = conn.execute_batch("ROLLBACK");
                e.to_string()
            })
        })
    }

    /// Escape hatch for queries `query_rows` can't express (e.g. BLOB
    /// columns, which `query_rows` always coerces to String and silently
    /// nulls out on failure).
    pub fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let guard = self.conn()?;
        let conn = guard.as_ref().expect("checked by conn()");
        f(conn)
    }

    /// `with_conn`, for what changes the connection itself (an
    /// authorizer, a progress handler).
    pub fn with_conn_mut<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T, String>) -> Result<T, String> {
        let mut guard = self.conn()?;
        let conn = guard.as_mut().expect("checked by conn()");
        f(conn)
    }

    pub fn query_rows(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::types::ToSql],
    ) -> Result<Vec<serde_json::Value>, String> {
        let guard = self.conn()?;
        let conn = guard.as_ref().expect("checked by conn()");
        let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
        let column_names: Vec<String> = stmt
            .column_names()
            .map(|c| c.to_string())
            .collect();

        let rows = stmt
            .query_map(params, |row| {
                let mut map = serde_json::Map::new();
                // Each value as what it is: text as a string, numbers as
                // numbers. A BLOB is an error rather than a quiet null
                // (read those with `with_conn`).
                for (i, name) in column_names.iter().enumerate() {
                    use rusqlite::types::ValueRef;
                    let value = match row.get_ref(i)? {
                        ValueRef::Null => serde_json::Value::Null,
                        ValueRef::Integer(n) => n.into(),
                        ValueRef::Real(f) => serde_json::json!(f),
                        ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                        ValueRef::Blob(_) => {
                            return Err(rusqlite::Error::InvalidColumnType(i, name.clone(), rusqlite::types::Type::Blob))
                        }
                    };
                    map.insert(name.clone(), value);
                }
                Ok(serde_json::Value::Object(map))
            })
            .map_err(|e| e.to_string())?;

        let mut results = Vec::new();
        for row in rows {
            results.push(row.map_err(|e| e.to_string())?);
        }
        Ok(results)
    }
}

/// secure_delete zeroes deleted content instead of leaving it in free
/// pages, so a deleted chat, document or journal entry is really gone. A
/// bigger page cache keeps pages already decrypted: measured on a 27 MB
/// encrypted database, reads went from 74 to 23 ms. It's a ceiling: memory
/// is only used as pages are read.
fn set_pragmas(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON; PRAGMA cache_size = -65536;")
        .map_err(|e| e.to_string())
}

fn prepare_folder(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    restore_interrupted_conversion(path);
    Ok(())
}

fn sqlcipher_key(key: &Key) -> String {
    format!("x'{}'", db_key::to_hex(key))
}

/// Opens with the key and checks it's the right one (SQLCipher only
/// notices a wrong key on the first read).
fn connect(path: &Path, key: &Key) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| e.to_string())?;
    conn.pragma_update(None, "key", sqlcipher_key(key)).map_err(|e| e.to_string())?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
        .map_err(|_| "wrong_key".to_string())?;
    Ok(conn)
}

pub fn is_plain(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map(|_| head == PLAIN_HEADER)
        .unwrap_or(false)
}

/// A database file that exists and isn't plain SQLite: it needs its key.
pub fn is_encrypted(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false) && !is_plain(path)
}

/// Bytes the database takes on disk (with its write-ahead log).
pub fn size_on_disk(path: &Path) -> u64 {
    ["", "-wal"].iter().filter_map(|s| std::fs::metadata(with_suffix(path, s)).ok()).map(|m| m.len()).sum()
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// A crash between moving the old file aside and moving the converted
/// copy in leaves no database: put the old one back. If both are there,
/// the swap went through and only deleting the old file failed (another
/// program had it open, or the PC went off): it may be the unencrypted
/// copy, so delete it now.
fn restore_interrupted_conversion(path: &Path) {
    let previous = with_suffix(path, ".previous");
    if !path.exists() && previous.exists() {
        let _ = std::fs::rename(&previous, path);
    } else if path.exists() && previous.exists() {
        remove_with_retries(&previous);
    }
    let _ = std::fs::remove_file(with_suffix(path, ".converting"));
    let _ = std::fs::remove_file(with_suffix(path, ".converting-wal"));
}

/// Writes an encrypted (or decrypted) copy next to the database, checks it
/// table by table, swaps it in, and only then deletes the old file. If
/// anything fails before the swap, the old file is left as it was.
fn convert_file(path: &Path, from: Option<&Key>, to: Option<&Key>) -> Result<(), String> {
    let tmp = with_suffix(path, ".converting");
    let _ = std::fs::remove_file(&tmp);
    let counts = {
        let src = match from {
            Some(k) => connect(path, k)?,
            None => Connection::open(path).map_err(|e| e.to_string())?,
        };
        // Anything still in the write-ahead log goes into the file first.
        src.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(|e| e.to_string())?;
        let counts = row_counts(&src)?;
        // An empty key attaches an unencrypted database.
        let to_key = to.map(sqlcipher_key).unwrap_or_default();
        src.execute("ATTACH DATABASE ?1 AS converted KEY ?2", [tmp.to_string_lossy().to_string(), to_key])
            .map_err(|e| e.to_string())?;
        src.query_row("SELECT sqlcipher_export('converted')", [], |_| Ok(()))
            .map_err(|e| format!("Couldn't convert the database: {e}"))?;
        let version: i64 = src.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        src.execute_batch(&format!("PRAGMA converted.user_version = {version}; DETACH DATABASE converted;"))
            .map_err(|e| e.to_string())?;
        counts
    };
    // Check the copy before touching the original.
    let check = (|| {
        let copy = match to {
            Some(k) => connect(&tmp, k)?,
            None => Connection::open(&tmp).map_err(|e| e.to_string())?,
        };
        if row_counts(&copy)? != counts {
            return Err("The converted copy doesn't match.".to_string());
        }
        copy.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").map_err(|e| e.to_string())?;
        Ok(())
    })();
    if let Err(e) = check {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    for side in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(with_suffix(path, side));
        let _ = std::fs::remove_file(with_suffix(&tmp, side));
    }
    let previous = with_suffix(path, ".previous");
    std::fs::rename(path, &previous).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::rename(&previous, path);
        return Err(e.to_string());
    }
    // An antivirus or the search indexer can still have the old file open
    // for a moment; if it stays locked, the next launch deletes it.
    remove_with_retries(&previous);
    Ok(())
}

/// Deletes a file, trying again for about 3 seconds while another program
/// holds it.
fn remove_with_retries(file: &Path) {
    for attempt in 0..10 {
        match std::fs::remove_file(file) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                if attempt == 9 {
                    eprintln!("[db] couldn't delete {}: {e}", file.display());
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        }
    }
}

/// Rows in every ordinary table (FTS shadow tables included; the FTS table
/// itself is skipped, its rows live in those).
fn row_counts(conn: &Connection) -> Result<Vec<(String, i64)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table'
             AND name NOT LIKE 'sqlite_%' AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name",
        )
        .map_err(|e| e.to_string())?;
    let tables = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    tables
        .into_iter()
        .map(|t| {
            let sql = format!("SELECT count(*) FROM \"{}\"", t.replace('"', "\"\""));
            let n: i64 = conn.query_row(&sql, [], |r| r.get(0)).map_err(|e| e.to_string())?;
            Ok((t, n))
        })
        .collect()
}

#[cfg(test)]
mod query_tests {
    use super::*;

    #[test]
    fn query_rows_keeps_each_value_type() {
        let db = Database::in_memory();
        db.execute("CREATE TABLE t (n INTEGER, s TEXT, f REAL, b BLOB, z)", &[]).unwrap();
        db.execute("INSERT INTO t VALUES (42, 'text', 2.5, x'00ff', NULL)", &[]).unwrap();
        let rows = db.query_rows("SELECT n, s, f, z FROM t", &[]).unwrap();
        assert_eq!(rows[0], serde_json::json!({ "n": 42, "s": "text", "f": 2.5, "z": null }));
        // Not a quiet null: BLOBs are read with `with_conn`.
        assert!(db.query_rows("SELECT b FROM t", &[]).is_err());
    }
}

#[cfg(test)]
mod encryption_tests {
    use super::*;

    fn temp_db(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("efitra-enc-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("efitra.db")
    }

    fn on_disk(path: &Path, needle: &str) -> bool {
        ["", "-wal"].iter().any(|s| {
            let bytes = std::fs::read(with_suffix(path, s)).unwrap_or_default();
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        })
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.with_conn(|c| c.query_row(sql, [], |r| r.get(0)).map_err(|e| e.to_string())).unwrap()
    }

    #[test]
    fn closed_database_answers_locked() {
        let db = Database::closed();
        assert!(!db.is_open());
        assert_eq!(db.query_rows("SELECT 1", &[]).err().as_deref(), Some("locked"));
    }

    #[test]
    fn encrypt_then_decrypt_in_place_keeps_every_row() {
        let path = temp_db("convert");
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);
                 CREATE VIRTUAL TABLE notes_fts USING fts5(body);
                 PRAGMA user_version = 7;",
            )
            .map_err(|e| e.to_string())?;
            for i in 0..500 {
                let body = format!("private note {i}");
                c.execute("INSERT INTO notes (body) VALUES (?1)", [&body]).map_err(|e| e.to_string())?;
                c.execute("INSERT INTO notes_fts (body) VALUES (?1)", [&body]).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .unwrap();
        assert!(on_disk(&path, "private note"));

        let key = db_key::new_key().unwrap();
        db.convert(&path, None, Some(&key)).unwrap();
        assert!(is_encrypted(&path));
        assert!(!on_disk(&path, "private note"));
        assert!(!with_suffix(&path, ".previous").exists() && !with_suffix(&path, ".converting").exists());
        assert_eq!(count(&db, "SELECT count(*) FROM notes"), 500);
        assert_eq!(count(&db, "SELECT count(*) FROM notes_fts WHERE notes_fts MATCH '\"note 42\"'"), 1);
        assert_eq!(count(&db, "PRAGMA user_version"), 7);
        // New writes are encrypted too.
        db.execute("INSERT INTO settings (key, value) VALUES ('secret', 'dear diary 4242')", &[]).unwrap();
        assert!(!on_disk(&path, "dear diary 4242"));
        assert_eq!(connect(&path, &db_key::new_key().unwrap()).err().as_deref(), Some("wrong_key"));

        // Opening again needs the key.
        drop(db);
        let db = Database::closed();
        db.open_with_key(&path, &key).unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM notes"), 500);

        db.convert(&path, Some(&key), None).unwrap();
        assert!(is_plain(&path));
        assert_eq!(count(&db, "SELECT count(*) FROM notes"), 500);
        assert_eq!(count(&db, "SELECT count(*) FROM settings WHERE value = 'dear diary 4242'"), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn interrupted_conversion_puts_the_old_file_back() {
        let path = temp_db("interrupted");
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);").unwrap();
        std::fs::rename(&path, with_suffix(&path, ".previous")).unwrap();
        std::fs::write(with_suffix(&path, ".converting"), b"half written").unwrap();
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        assert_eq!(count(&db, "SELECT x FROM t"), 1);
        assert!(!with_suffix(&path, ".converting").exists());
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// The old file left after a finished swap (its delete failed) can be
    /// the unencrypted copy: the next open removes it, the database stays.
    #[test]
    fn leftover_old_copy_is_deleted_at_open() {
        let path = temp_db("leftover");
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);").unwrap();
        std::fs::write(with_suffix(&path, ".previous"), b"plain old copy").unwrap();
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        assert!(!with_suffix(&path, ".previous").exists());
        assert_eq!(count(&db, "SELECT x FROM t"), 1);
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

/// Encrypts a COPY of a real database and decrypts it back:
/// `EFITRA_CONVERT_COPY=<path to a copy of efitra.db> cargo test --lib
/// convert_a_real_copy -- --ignored --nocapture`. Never the live file.
#[cfg(test)]
#[test]
#[ignore]
fn convert_a_real_copy() {
    let path = PathBuf::from(std::env::var("EFITRA_CONVERT_COPY").expect("EFITRA_CONVERT_COPY"));
    let before = row_counts(&Connection::open(&path).unwrap()).unwrap();
    let key = match std::env::var("EFITRA_BENCH_KEY") {
        Ok(hex) => db_key::from_hex_for_tests(&hex),
        Err(_) => db_key::new_key().unwrap(),
    };
    let db = Database::closed();
    db.open_plain(&path).unwrap();
    let t = std::time::Instant::now();
    db.convert(&path, None, Some(&key)).unwrap();
    println!("encrypted in {:.2} s", t.elapsed().as_secs_f64());
    assert!(is_encrypted(&path));
    assert_eq!(before, db.with_conn(row_counts).unwrap());
    if std::env::var("EFITRA_BENCH_KEY").is_err() {
        let t = std::time::Instant::now();
        db.convert(&path, Some(&key), None).unwrap();
        println!("decrypted in {:.2} s", t.elapsed().as_secs_f64());
        assert!(is_plain(&path));
        assert_eq!(before, db.with_conn(row_counts).unwrap());
    }
}

/// Speed of the same reads on an unencrypted and an encrypted copy:
/// `EFITRA_BENCH_PLAIN=<copy> EFITRA_BENCH_ENCRYPTED=<encrypted copy>
/// EFITRA_BENCH_KEY=<hex> cargo test --lib encryption_speed -- --ignored --nocapture`.
#[cfg(test)]
#[test]
#[ignore]
fn encryption_speed() {
    fn run(conn: &Connection) -> f64 {
        let words = ["rent", "invoice", "total", "contract", "sweden", "salary", "report", "2013", "deposit", "tax"];
        let t = std::time::Instant::now();
        for _ in 0..5 {
            for w in words {
                let mut s = conn
                    .prepare("SELECT rowid FROM document_chunks_fts WHERE document_chunks_fts MATCH ?1 ORDER BY rank LIMIT 20")
                    .unwrap();
                let _: Vec<i64> = s.query_map([w], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
            }
            let _: i64 = conn.query_row("SELECT sum(length(content)) FROM messages", [], |r| r.get(0)).unwrap();
            let _: i64 = conn.query_row("SELECT count(*) FROM document_chunks WHERE length(content) > 10", [], |r| r.get(0)).unwrap();
        }
        t.elapsed().as_secs_f64() * 1000.0 / 5.0
    }
    let plain_path = std::env::var("EFITRA_BENCH_PLAIN").unwrap();
    let enc_path = std::env::var("EFITRA_BENCH_ENCRYPTED").unwrap();
    let key = db_key::from_hex_for_tests(&std::env::var("EFITRA_BENCH_KEY").unwrap());
    for round in 0..3 {
        let plain = Connection::open(&plain_path).unwrap();
        let enc = connect(Path::new(&enc_path), &key).unwrap();
        for c in [&plain, &enc] {
            c.execute_batch("PRAGMA cache_size = -65536;").unwrap();
        }
        println!("round {round}: reads {:.1} ms vs {:.1} ms (plain vs encrypted)", run(&plain), run(&enc));
    }
}
