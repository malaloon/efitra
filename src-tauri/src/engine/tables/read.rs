//! Reading a sheet: every cell as text, a number or a date.

use super::*;

pub fn read(path: &str) -> Result<Vec<Grid>, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    match extension(path).as_deref() {
        Some("csv") => Ok(vec![csv_grid(&data)]),
        Some("xlsx" | "xlsm" | "xls" | "ods") => workbook_grids(&data),
        _ => Err("not a spreadsheet".to_string()),
    }
}

pub(crate) fn csv_grid(data: &[u8]) -> Grid {
    let text = crate::engine::parse::decode_text(data);
    let rows = crate::engine::parse::csv_rows(&text, crate::engine::parse::csv_separator(&text))
        .into_iter()
        .map(|row| row.iter().map(|c| text_cell(c)).collect())
        .collect();
    Grid { sheet: String::new(), first_row: 1, rows }
}

pub(crate) fn text_cell(s: &str) -> Raw {
    let t = s.trim();
    if t.is_empty() {
        Raw::Empty
    } else {
        Raw::Text(t.to_string())
    }
}

pub(crate) fn workbook_grids(data: &[u8]) -> Result<Vec<Grid>, String> {
    use calamine::Reader;
    let mut book = crate::engine::parse::open_spreadsheet(data).map_err(|e| match e {
        "file_too_large" => "The spreadsheet is too big to read safely.".to_string(),
        _ => "The file isn't a spreadsheet Efitra can read.".to_string(),
    })?;
    let mut grids = Vec::new();
    for name in book.sheet_names() {
        let Ok(range) = book.worksheet_range(&name) else { continue };
        let (row0, col0) = range.start().map(|(r, c)| (r as usize, c as usize)).unwrap_or((0, 0));
        let rows = range
            .rows()
            .map(|row| std::iter::repeat_n(Raw::Empty, col0).chain(row.iter().map(raw_of)).collect())
            .collect();
        grids.push(Grid { sheet: name.clone(), first_row: row0 + 1, rows });
    }
    Ok(grids)
}

pub(crate) fn raw_of(cell: &calamine::Data) -> Raw {
    use calamine::Data;
    match cell {
        Data::Empty | Data::Error(_) => Raw::Empty,
        Data::String(s) => text_cell(s),
        Data::Int(i) => Raw::Num(*i as f64),
        Data::Float(f) => Raw::Num(*f),
        Data::Bool(b) => Raw::Text(b.to_string()),
        Data::DateTime(d) => match d.as_datetime() {
            Some(dt) if d.is_duration() => Raw::Text(dt.format("%H:%M:%S").to_string()),
            Some(dt) => Raw::Date(iso(dt)),
            None => Raw::Num(d.as_f64()),
        },
        Data::DateTimeIso(s) => parse_date(s, true).map(Raw::Date).unwrap_or_else(|| text_cell(s)),
        Data::DurationIso(s) => text_cell(s),
    }
}

pub(crate) fn iso(dt: chrono::NaiveDateTime) -> String {
    if dt.time() == chrono::NaiveTime::MIN {
        dt.format("%Y-%m-%d").to_string()
    } else {
        dt.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}
