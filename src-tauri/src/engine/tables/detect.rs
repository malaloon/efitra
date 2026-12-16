//! Finding the header row and the records under it.

use super::*;

pub(crate) fn filled(row: &[Raw]) -> Vec<usize> {
    row.iter().enumerate().filter(|(_, c)| !c.is_empty()).map(|(i, _)| i).collect()
}

/// The sheet's table, if it has one.
pub fn detect(grid: &Grid) -> Option<Table> {
    let rows = &grid.rows;
    for h in 0..rows.len().min(HEADER_SEARCH) {
        let cols = filled(&rows[h]);
        if cols.len() < 2 {
            continue;
        }
        let (first, last) = (cols[0], cols[cols.len() - 1]);
        // Names side by side, with no gap (a gap is a layout, not a header).
        if last - first + 1 != cols.len() {
            continue;
        }
        let names: Option<Vec<String>> = rows[h][first..=last]
            .iter()
            .map(|c| match c {
                Raw::Text(s) if s.chars().count() <= 80 => Some(s.clone()),
                _ => None,
            })
            .collect();
        let Some(names) = names else { continue };
        // Each name once (SQLite column names ignore case): "Q1 Q2 Q1 Q2"
        // is a header over two rows.
        let mut lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
        lower.sort();
        lower.dedup();
        if lower.len() != names.len() || lower.iter().any(|n| n == ROW_COLUMN) {
            continue;
        }
        // Two or more filled cells just above, over these columns: the
        // header's upper row (years above quarters) or records.
        if let Some(prev) = rows[..h].iter().rev().find(|r| !filled(r).is_empty()) {
            if filled(prev).iter().filter(|&&i| i >= first && i <= last).count() >= 2 {
                continue;
            }
        }
        // The rows below are records of these columns: nothing outside
        // them, and at least half of them filled.
        let width = names.len();
        let below: Vec<&Vec<Raw>> = rows[h + 1..].iter().filter(|r| !filled(r).is_empty()).take(RECORDS_CHECKED).collect();
        let records = !below.is_empty()
            && below.iter().all(|r| {
                let f = filled(r);
                f.iter().all(|&i| i >= first && i <= last) && f.len() * 2 >= width
            });
        if !records {
            continue;
        }
        return Some(build(grid, h, first, names));
    }
    None
}

pub(crate) fn build(grid: &Grid, h: usize, first: usize, names: Vec<String>) -> Table {
    let width = names.len();
    let mut records: Vec<(usize, Vec<Raw>)> = Vec::new();
    let mut total_rows = 0;
    for (i, row) in grid.rows.iter().enumerate().skip(h + 1) {
        let cells: Vec<Raw> = (0..width).map(|j| row.get(first + j).cloned().unwrap_or(Raw::Empty)).collect();
        let Some(lead) = cells.iter().find(|c| !c.is_empty()) else { continue };
        if matches!(lead, Raw::Text(s) if is_total_label(s)) {
            total_rows += 1;
            continue;
        }
        records.push((grid.first_row + i, cells));
    }
    let mut columns = Vec::with_capacity(width);
    let mut values: Vec<Vec<Value>> = vec![Vec::with_capacity(width); records.len()];
    for (j, name) in names.into_iter().enumerate() {
        let cells: Vec<&Raw> = records.iter().map(|(_, c)| &c[j]).collect();
        let (column, column_values) = type_column(name, &cells);
        columns.push(column);
        for (k, v) in column_values.into_iter().enumerate() {
            values[k].push(v);
        }
    }
    Table {
        sheet: grid.sheet.clone(),
        header_row: grid.first_row + h,
        columns,
        rows: records.iter().map(|(line, _)| *line).zip(values).map(|(line, values)| Record { line, values }).collect(),
        total_rows,
    }
}

/// "Total", "Subtotal North", "Grand total", "Sous-total", "Totalt"...
/// in a row's first filled cell.
pub(crate) fn is_total_label(s: &str) -> bool {
    const LABELS: [&str; 16] = [
        "grand total", "sub-total", "sub total", "subtotal", "sous-total", "sous total", "total", "totals",
        "totaux", "totalt", "totale", "totaal", "summa", "summe", "somme", "suma",
    ];
    let lower = s.trim().to_lowercase();
    LABELS.iter().any(|l| {
        lower.strip_prefix(l).is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
    })
}

/// A column's type, from its filled cells (90% must read as a date or as a
/// number), and its values in that type.
pub(crate) fn type_column(name: String, cells: &[&Raw]) -> (Column, Vec<Value>) {
    let filled: Vec<&Raw> = cells.iter().copied().filter(|c| !c.is_empty()).collect();
    let texts: Vec<&str> = filled
        .iter()
        .filter_map(|c| if let Raw::Text(s) = c { Some(s.as_str()) } else { None })
        .collect();
    let comma = decimal_comma(&texts);
    let day_first = day_first(&texts);
    let is_date = |c: &Raw| match c {
        Raw::Date(_) => true,
        Raw::Text(s) => parse_date(s, day_first).is_some(),
        _ => false,
    };
    let is_number = |c: &Raw| match c {
        Raw::Num(_) => true,
        Raw::Text(s) => parse_number(s, comma).is_some(),
        _ => false,
    };
    let most = |k: usize| !filled.is_empty() && k * 10 >= filled.len() * 9;
    let kind = if most(filled.iter().filter(|c| is_date(c)).count()) {
        Kind::Date
    } else if most(filled.iter().filter(|c| is_number(c)).count()) {
        Kind::Number
    } else {
        Kind::Text
    };
    let unit = if kind == Kind::Number { unit_of(&texts) } else { None };
    let values = cells
        .iter()
        .map(|c| match (kind, c) {
            (_, Raw::Empty) => Value::Null,
            (Kind::Number, Raw::Num(f)) => Value::Num(*f),
            (Kind::Number, Raw::Text(s)) => parse_number(s, comma).map(Value::Num).unwrap_or(Value::Null),
            (Kind::Date, Raw::Date(d)) => Value::Text(d.clone()),
            (Kind::Date, Raw::Text(s)) => parse_date(s, day_first).map(Value::Text).unwrap_or(Value::Null),
            (Kind::Text, c) => Value::Text(display(c)),
            _ => Value::Null,
        })
        .collect();
    (Column { name, kind, unit }, values)
}

pub(crate) fn display(c: &Raw) -> String {
    match c {
        Raw::Empty => String::new(),
        Raw::Num(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Raw::Num(f) => f.to_string(),
        Raw::Date(s) | Raw::Text(s) => s.clone(),
    }
}
