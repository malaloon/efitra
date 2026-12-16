//! Spreadsheets as tables. Besides their text, the sheets of an imported
//! spreadsheet or CSV are saved as real SQLite tables, so a question about
//! numbers is computed by Efitra over every row instead of being added up
//! by the model from the passages a search happened to find.
//!
//! A sheet becomes a table when it has one header row (within its first 20
//! rows, under any title lines) and records under it. A free-form sheet, a
//! header over two rows or several tables side by side give no table: the
//! file is then answered from its text, as before.

use super::db::Database;
use rusqlite::types::Value as SqlValue;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

mod read;
mod detect;
mod values;
mod storage;
mod query;
mod chunks;
#[cfg(test)]
mod tests;

pub use read::*;
pub use detect::*;
pub use values::*;
pub use storage::*;
pub use query::*;
pub use chunks::*;

/// Rows searched for the header, under title lines and notes.
const HEADER_SEARCH: usize = 20;
/// Records looked at to decide that a row is a header.
const RECORDS_CHECKED: usize = 5;

/// One cell as read from the file.
#[derive(Clone, Debug, PartialEq)]
pub enum Raw {
    Empty,
    Num(f64),
    /// ISO date ("2026-03-01") or date and time.
    Date(String),
    Text(String),
}

impl Raw {
    fn is_empty(&self) -> bool {
        matches!(self, Raw::Empty)
    }
}

/// A sheet's cells. `first_row` is the sheet's row number of `rows[0]`.
pub struct Grid {
    pub sheet: String,
    pub first_row: usize,
    pub rows: Vec<Vec<Raw>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Number,
    Date,
    Text,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    /// "%" or a currency sign written in the cells ("15 %", "35,50 €").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Num(f64),
    Text(String),
}

pub struct Record {
    /// The row's number in the sheet, as the spreadsheet app shows it.
    pub line: usize,
    pub values: Vec<Value>,
}

pub struct Table {
    pub sheet: String,
    pub header_row: usize,
    pub columns: Vec<Column>,
    pub rows: Vec<Record>,
    /// Total and subtotal rows left out, so nothing is counted twice.
    pub total_rows: usize,
}

pub fn is_spreadsheet(path: &str) -> bool {
    matches!(extension(path).as_deref(), Some("xlsx" | "xlsm" | "xls" | "ods" | "csv"))
}

fn extension(path: &str) -> Option<String> {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase())
}

/// The tables found in a spreadsheet or CSV file. None found is not an
/// error: the file is then answered from its text.
pub fn tables_of_file(path: &str) -> Vec<Table> {
    match read(path) {
        Ok(grids) => grids.iter().filter_map(detect).collect(),
        Err(e) => {
            eprintln!("[tables] couldn't read {}: {}", path, e);
            Vec::new()
        }
    }
}
