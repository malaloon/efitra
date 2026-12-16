//! Saving the tables in the database, and listing them.

use super::*;

/// The original row number, kept in every saved table for "Show rows".
pub(crate) const ROW_COLUMN: &str = "__row";

pub fn init(db: &Database) -> Result<(), String> {
    db.execute(
        "CREATE TABLE IF NOT EXISTS document_tables (
            document_id TEXT NOT NULL,
            position INTEGER NOT NULL,
            sheet TEXT NOT NULL,
            table_name TEXT NOT NULL,
            columns TEXT NOT NULL,
            row_count INTEGER NOT NULL,
            header_row INTEGER NOT NULL,
            total_rows INTEGER NOT NULL,
            PRIMARY KEY (document_id, position)
        )",
        &[],
    )?;
    // 1 once a spreadsheet has been looked at for tables (found or not).
    let _ = db.execute("ALTER TABLE documents ADD COLUMN tables_checked INTEGER NOT NULL DEFAULT 0", &[]);
    Ok(())
}

pub(crate) fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Saves a document's tables (replacing any it had) and marks it checked,
/// also when there are none.
pub fn save(db: &Database, doc_id: &str, tables: &[Table]) -> Result<(), String> {
    delete(db, doc_id)?;
    let err = |e: rusqlite::Error| e.to_string();
    db.with_conn(|conn| {
        let tx = conn.unchecked_transaction().map_err(err)?;
        for (position, t) in tables.iter().enumerate() {
            let name = format!("sheet_{}", uuid::Uuid::new_v4().simple());
            let columns: Vec<String> = t
                .columns
                .iter()
                .map(|c| format!("{} {}", quote(&c.name), if c.kind == Kind::Number { "REAL" } else { "TEXT" }))
                .collect();
            tx.execute_batch(&format!("CREATE TABLE {} ({} INTEGER, {})", name, quote(ROW_COLUMN), columns.join(", ")))
                .map_err(err)?;
            let slots: Vec<String> = (1..=t.columns.len() + 1).map(|i| format!("?{}", i)).collect();
            {
                let mut insert = tx.prepare(&format!("INSERT INTO {} VALUES ({})", name, slots.join(", "))).map_err(err)?;
                for row in &t.rows {
                    let params = std::iter::once(SqlValue::Integer(row.line as i64)).chain(row.values.iter().map(|v| match v {
                        Value::Null => SqlValue::Null,
                        Value::Num(f) => SqlValue::Real(*f),
                        Value::Text(s) => SqlValue::Text(s.clone()),
                    }));
                    insert.execute(rusqlite::params_from_iter(params)).map_err(err)?;
                }
            }
            tx.execute(
                "INSERT INTO document_tables (document_id, position, sheet, table_name, columns, row_count, header_row, total_rows) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                rusqlite::params![
                    doc_id,
                    position as i64,
                    t.sheet,
                    name,
                    serde_json::to_string(&t.columns).map_err(|e| e.to_string())?,
                    t.rows.len() as i64,
                    t.header_row as i64,
                    t.total_rows as i64
                ],
            )
            .map_err(err)?;
        }
        tx.execute("UPDATE documents SET tables_checked = 1 WHERE id = ?1", [doc_id]).map_err(err)?;
        tx.commit().map_err(err)
    })
}

/// Removes a document's tables.
pub fn delete(db: &Database, doc_id: &str) -> Result<(), String> {
    db.with_conn(|conn| delete_in(conn, doc_id))
}

/// Same, on a connection already held (inside a caller's transaction).
pub fn delete_in(conn: &rusqlite::Connection, doc_id: &str) -> Result<(), String> {
    let err = |e: rusqlite::Error| e.to_string();
    let names: Vec<String> = conn
        .prepare("SELECT table_name FROM document_tables WHERE document_id = ?1")
        .map_err(err)?
        .query_map([doc_id], |r| r.get(0))
        .map_err(err)?
        .filter_map(|r| r.ok())
        .collect();
    for name in names {
        // Only names Efitra made ("sheet_" + hex), never anything else.
        if name.starts_with("sheet_") && name[6..].chars().all(|c| c.is_ascii_hexdigit()) {
            conn.execute_batch(&format!("DROP TABLE IF EXISTS {}", name)).map_err(err)?;
        }
    }
    conn.execute("DELETE FROM document_tables WHERE document_id = ?1", [doc_id]).map_err(err)?;
    Ok(())
}

/// Per document with tables: (sheets, rows, total rows left out).
pub fn summaries(conn: &rusqlite::Connection) -> Result<HashMap<String, (i64, i64, i64)>, String> {
    let err = |e: rusqlite::Error| e.to_string();
    let mut stmt = conn
        .prepare("SELECT document_id, COUNT(*), SUM(row_count), SUM(total_rows) FROM document_tables GROUP BY document_id")
        .map_err(err)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))
        .map_err(err)?
        .filter_map(|r| r.ok())
        .collect();
    Ok(rows)
}
