//! A table's rows as text passages for search.

use super::*;

/// A spreadsheet's text in passages for search: cut between rows, never
/// inside one, with line breaks kept, and each passage starting with its
/// sheet and column names, so a passage from the middle still says what
/// its numbers are.
pub fn text_chunks(text: &str, tables: &[Table], max_words: usize) -> Vec<String> {
    let mut sheets: Vec<(String, Vec<&str>)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("[Sheet: ").and_then(|l| l.strip_suffix(']')) {
            sheets.push((name.to_string(), Vec::new()));
            continue;
        }
        if sheets.is_empty() {
            sheets.push((String::new(), Vec::new()));
        }
        if !line.trim().is_empty() {
            sheets.last_mut().unwrap().1.push(line);
        }
    }
    let mut chunks = Vec::new();
    for (name, lines) in sheets {
        let header = tables
            .iter()
            .find(|t| t.sheet == name)
            .map(|t| t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" | "));
        let mut prefix = String::new();
        if !name.is_empty() {
            prefix.push_str(&format!("[Sheet: {}]\n", name));
        }
        if let Some(h) = &header {
            prefix.push_str(&format!("Columns: {}\n", h));
        }
        let room = max_words.saturating_sub(prefix.split_whitespace().count()).max(50);
        let mut chunk: Vec<&str> = Vec::new();
        let mut words = 0;
        for line in lines {
            if header.as_deref() == Some(line.trim_start_matches(" | ").trim()) {
                continue;
            }
            let n = line.split_whitespace().count();
            if words + n > room && !chunk.is_empty() {
                chunks.push(format!("{}{}", prefix, chunk.join("\n")));
                chunk.clear();
                words = 0;
            }
            chunk.push(line);
            words += n;
        }
        if !chunk.is_empty() {
            chunks.push(format!("{}{}", prefix, chunk.join("\n")));
        }
    }
    chunks
}
