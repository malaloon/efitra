//! Answering questions about a table: query_table and query_sql.

use super::*;

/// The tools that work on tables (modules::documents registers them).
pub const TABLE_TOOLS: [&str; 3] = ["query_table", "describe_table", "query_sql"];

/// Most rows a result carries back (for "Show rows" and `list`).
pub const ROWS_SHOWN: usize = 50;
/// Values of a text column named to the model, in the prompt and in errors.
pub(crate) const VALUES_NAMED: usize = 20;
/// When a filter matched nothing, more values are named while they fit in
/// this many characters (100 country codes do).
pub(crate) const ERROR_VALUES_CHARS: usize = 800;
/// The same in the table list before the first call, kept shorter: it is
/// in the prompt of every question while the table is selected.
pub(crate) const PROMPT_VALUES_CHARS: usize = 200;

/// A saved table, as the tools see it.
#[derive(Clone, Debug, Serialize)]
pub struct TableInfo {
    pub doc_id: String,
    pub filename: String,
    pub sheet: String,
    #[serde(skip)]
    pub table_name: String,
    pub columns: Vec<Column>,
    pub rows: i64,
}

/// The tables of these documents (of all documents when none are given).
pub fn list(db: &Database, doc_ids: &[String]) -> Result<Vec<TableInfo>, String> {
    let err = |e: rusqlite::Error| e.to_string();
    db.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT t.document_id, d.filename, t.sheet, t.table_name, t.columns, t.row_count \
                 FROM document_tables t JOIN documents d ON d.id = t.document_id \
                 ORDER BY d.created_at, t.position",
            )
            .map_err(err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(err)?
            .filter_map(|r| r.ok())
            .filter(|(id, ..)| doc_ids.is_empty() || doc_ids.contains(id))
            .filter_map(|(doc_id, filename, sheet, table_name, columns, rows)| {
                Some(TableInfo { doc_id, filename, sheet, table_name, columns: serde_json::from_str(&columns).ok()?, rows })
            })
            .collect();
        Ok(rows)
    })
}

/// Lower case, without accents or quotes: how names and values are matched.
pub(crate) fn fold(s: &str) -> String {
    s.trim()
        .trim_matches(|c| c == '"' || c == '`' || c == '\'' || c == '[' || c == ']')
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

/// The column a name means: the same name (any case, accents or not), else
/// the only column whose name holds it or is held by it ("date" for
/// "Date opération"), else the only date column for a date-like word.
pub(crate) fn find_column<'a>(t: &'a TableInfo, name: &str) -> Option<&'a Column> {
    let n = fold(name);
    if n.is_empty() {
        return None;
    }
    if let Some(c) = t.columns.iter().find(|c| fold(&c.name) == n) {
        return Some(c);
    }
    let close: Vec<&Column> = t
        .columns
        .iter()
        .filter(|c| {
            let c = fold(&c.name);
            (n.chars().count() >= 3 && c.contains(&n)) || (c.chars().count() >= 3 && n.contains(&c))
        })
        .collect();
    if let [only] = close.as_slice() {
        return Some(only);
    }
    const DATE_WORDS: [&str; 7] = ["date", "day", "month", "year", "fecha", "datum", "jour"];
    let dates: Vec<&Column> = t.columns.iter().filter(|c| c.kind == Kind::Date).collect();
    match dates.as_slice() {
        [only] if DATE_WORDS.iter().any(|w| n.contains(w)) => Some(only),
        _ => None,
    }
}

pub(crate) fn column_names(t: &TableInfo) -> String {
    t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
}

pub(crate) fn table_label(t: &TableInfo) -> String {
    if t.sheet.is_empty() {
        t.filename.clone()
    } else {
        format!("{} (sheet {})", t.filename, t.sheet)
    }
}

/// The table a tool call means: the only one, or the one its "file" and
/// "sheet" name, or the only one with every column the call uses.
pub fn pick<'a>(tables: &'a [TableInfo], args: &serde_json::Value, columns: &[String]) -> Result<&'a TableInfo, String> {
    if tables.is_empty() {
        return Err("No table in the selected documents.".to_string());
    }
    let file = ["file", "filename", "document", "table"].iter().find_map(|k| args[*k].as_str()).map(fold);
    let sheet = args["sheet"].as_str().map(fold).or_else(|| args["sheet"].as_i64().map(|n| n.to_string()));
    let matches: Vec<&TableInfo> = tables
        .iter()
        .filter(|t| file.as_ref().is_none_or(|f| fold(&t.filename).contains(f.as_str()) || f.contains(&fold(&t.filename))))
        .filter(|t| sheet.as_ref().is_none_or(|s| s.is_empty() || fold(&t.sheet) == *s))
        .collect();
    let candidates: Vec<&TableInfo> = if matches.is_empty() { tables.iter().collect() } else { matches };
    if candidates.len() == 1 {
        return Ok(candidates[0]);
    }
    let with_columns: Vec<&TableInfo> =
        candidates.iter().copied().filter(|t| columns.iter().all(|c| find_column(t, c).is_some())).collect();
    if with_columns.len() == 1 {
        return Ok(with_columns[0]);
    }
    let names: Vec<String> = candidates.iter().map(|t| table_label(t)).collect();
    Err(format!("Say which table with \"file\" and \"sheet\". Tables: {}.", names.join("; ")))
}

/// What the model is told about the selected tables, before it decides.
pub fn prompt(db: &Database, tables: &[TableInfo]) -> String {
    let mut out = String::new();
    for t in tables {
        let cols: Vec<String> = t.columns.iter().map(|c| column_summary(db, t, c, 8)).collect();
        out.push_str(&format!("- {}, {} rows: {}\n", table_label(t), t.rows, cols.join("; ")));
    }
    out
}

pub(crate) fn column_summary(db: &Database, t: &TableInfo, c: &Column, values: usize) -> String {
    let q = quote(&c.name);
    match c.kind {
        Kind::Text => {
            // At least `values` of them, more while they're short (all 30
            // country codes fit), most common first.
            let mut top: Vec<String> = Vec::new();
            let mut length = 0;
            for (v, _) in top_values(db, t, &c.name, 100) {
                length += v.chars().count() + 2;
                if top.len() >= values && length > PROMPT_VALUES_CHARS {
                    break;
                }
                top.push(v);
            }
            let distinct = distinct_count(db, t, &c.name);
            let more = if distinct > top.len() as i64 { ", ..." } else { "" };
            format!("{} (text: {}{}{})", c.name, top.join(", "), more, empty_note(db, t, &q))
        }
        Kind::Date | Kind::Number => {
            let (lo, hi) = range(db, t, &q);
            let kind = if c.kind == Kind::Date { "date" } else { "number" };
            let unit = c.unit.as_deref().map(|u| format!(" in {}", u)).unwrap_or_default();
            // Spending in a bank statement is its negative amounts.
            let signs = if c.kind == Kind::Number && lo.starts_with('-') && !hi.starts_with('-') {
                "; negative and positive: money out is < 0, money in is > 0"
            } else {
                ""
            };
            format!("{} ({}{}, {} to {}{}{})", c.name, kind, unit, lo, hi, signs, empty_note(db, t, &q))
        }
    }
}

/// "; 6 empty": blank cells are often what a question is about ("items
/// with no stock recorded"), and they are not 0.
pub(crate) fn empty_note(db: &Database, t: &TableInfo, q: &str) -> String {
    let n = count_where(db, t, &format!("WHERE {q} IS NULL OR {q} = ''"), &[]).unwrap_or(0);
    if n > 0 {
        format!("; {} empty", n)
    } else {
        String::new()
    }
}

pub(crate) fn sql_text(v: SqlValue) -> String {
    match v {
        SqlValue::Null => "empty".to_string(),
        SqlValue::Integer(i) => i.to_string(),
        SqlValue::Real(f) => format_number(f),
        SqlValue::Text(s) => s,
        SqlValue::Blob(_) => String::new(),
    }
}

pub(crate) fn range(db: &Database, t: &TableInfo, q: &str) -> (String, String) {
    db.with_conn(|c| {
        c.query_row(&format!("SELECT MIN({q}), MAX({q}) FROM {}", t.table_name), [], |r| {
            Ok((sql_text(r.get(0)?), sql_text(r.get(1)?)))
        })
        .map_err(|e| e.to_string())
    })
    .unwrap_or_default()
}

pub(crate) fn top_values(db: &Database, t: &TableInfo, column: &str, n: usize) -> Vec<(String, i64)> {
    let q = quote(column);
    db.with_conn(|c| {
        let mut stmt = c
            .prepare(&format!(
                "SELECT {q}, COUNT(*) FROM {} WHERE {q} IS NOT NULL GROUP BY {q} ORDER BY COUNT(*) DESC, {q} LIMIT {n}",
                t.table_name
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| Ok((sql_text(r.get(0)?), r.get(1)?)))
            .map_err(|e| e.to_string())?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })
    .unwrap_or_default()
}

pub(crate) fn distinct_count(db: &Database, t: &TableInfo, column: &str) -> i64 {
    db.with_conn(|c| {
        c.query_row(&format!("SELECT COUNT(DISTINCT {}) FROM {}", quote(column), t.table_name), [], |r| r.get(0))
            .map_err(|e| e.to_string())
    })
    .unwrap_or(0)
}

/// describe_table: every column with its type and range or values, and a
/// few rows, so the model knows what to filter on.
pub fn describe(db: &Database, t: &TableInfo) -> serde_json::Value {
    let columns: Vec<serde_json::Value> = t
        .columns
        .iter()
        .map(|c| match c.kind {
            Kind::Text => {
                let values: Vec<serde_json::Value> = top_values(db, t, &c.name, VALUES_NAMED)
                    .into_iter()
                    .map(|(v, n)| serde_json::json!({ "value": v, "rows": n }))
                    .collect();
                serde_json::json!({ "name": c.name, "type": "text", "distinct_values": distinct_count(db, t, &c.name), "most_common": values })
            }
            _ => {
                let (lo, hi) = range(db, t, &quote(&c.name));
                serde_json::json!({ "name": c.name, "type": c.kind, "unit": c.unit, "min": lo, "max": hi })
            }
        })
        .collect();
    let sample = select_rows(db, t, &format!("SELECT * FROM {} ORDER BY {} LIMIT 3", t.table_name, quote(ROW_COLUMN)), &[])
        .unwrap_or_default();
    serde_json::json!({ "file": t.filename, "sheet": t.sheet, "rows": t.rows, "columns": columns, "first_rows": sample })
}

pub(crate) fn count_where(db: &Database, t: &TableInfo, where_sql: &str, params: &[SqlValue]) -> Result<i64, String> {
    db.with_conn(|c| {
        c.query_row(&format!("SELECT COUNT(*) FROM {} {}", t.table_name, where_sql), rusqlite::params_from_iter(params), |r| r.get(0))
            .map_err(|e| e.to_string())
    })
}

pub(crate) fn json_of(v: SqlValue) -> serde_json::Value {
    match v {
        SqlValue::Null | SqlValue::Blob(_) => serde_json::Value::Null,
        SqlValue::Integer(i) => i.into(),
        SqlValue::Real(f) if f.fract() == 0.0 && f.abs() < 1e15 => (f as i64).into(),
        SqlValue::Real(f) => serde_json::json!(round2(f)),
        SqlValue::Text(s) => s.into(),
    }
}

pub(crate) fn round2(f: f64) -> f64 {
    (f * 100.0).round() / 100.0
}

/// 29706958971 -> "29,706,958,971"; 713.5833 -> "713.58".
pub fn format_number(f: f64) -> String {
    let f = round2(f);
    let negative = f < 0.0;
    let whole = f.abs().trunc() as u64;
    let cents = ((f.abs() - f.abs().trunc()) * 100.0).round() as u64;
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let sign = if negative { "-" } else { "" };
    if cents == 0 {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{cents:02}")
    }
}

/// One condition on a column, as the model wrote it, normalized.
#[derive(Clone, Debug, Serialize)]
pub struct Filter {
    pub column: String,
    pub op: String,
    pub value: serde_json::Value,
}

/// query_table's arguments, normalized.
#[derive(Clone, Debug, Serialize)]
pub struct Query {
    pub filters: Vec<Filter>,
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    /// "year" or "month" of a date column grouped by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_part: Option<String>,
    /// "desc" or "asc": groups or listed rows by value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

pub(crate) const OPERATIONS: &str = "sum, average, min, max, count, list, distinct";

pub(crate) fn operation_of(s: &str) -> Option<&'static str> {
    Some(match fold(s).as_str() {
        "sum" | "total" | "add" => "sum",
        "average" | "avg" | "mean" => "average",
        "min" | "minimum" | "lowest" | "smallest" | "cheapest" => "min",
        "max" | "maximum" | "highest" | "largest" | "biggest" => "max",
        "count" | "number" | "how many" | "rows" => "count",
        "list" | "show" | "select" | "find" | "lookup" => "list",
        "distinct" | "unique" | "values" => "distinct",
        _ => return None,
    })
}

pub(crate) fn op_of(s: &str) -> Option<&'static str> {
    Some(match fold(s).as_str() {
        "=" | "==" | "eq" | "equals" | "is" | "equal" => "=",
        "!=" | "<>" | "ne" | "not" | "not equals" | "is not" => "!=",
        ">" | "gt" => ">",
        "<" | "lt" => "<",
        ">=" | "gte" | "=>" => ">=",
        "<=" | "lte" | "=<" => "<=",
        "contains" | "like" | "includes" | "has" => "contains",
        "in" | "one of" => "in",
        "between" | "range" => "between",
        "empty" | "is empty" | "is_empty" | "is null" | "null" | "blank" | "missing" => "empty",
        "not_empty" | "not empty" | "is not null" | "not null" | "filled" => "not_empty",
        "year" | "in year" => "year",
        "month" | "in month" => "month",
        _ => return None,
    })
}

/// Reads query_table's arguments, forgiving the ways a small model writes
/// them: {"country": "AT"} for a filter, "total" for sum, "==" for =,
/// "year(start_date)" for grouping by year.
pub fn parse_query(args: &serde_json::Value) -> Result<Query, String> {
    let operation = ["operation", "aggregate", "function"].iter().find_map(|k| args[*k].as_str()).unwrap_or("list");
    let operation =
        operation_of(operation).ok_or_else(|| format!("Unknown operation \"{}\". Use one of: {}.", operation, OPERATIONS))?;
    let mut filters = Vec::new();
    let raw = ["filters", "where", "filter", "conditions"].iter().map(|k| &args[*k]).find(|v| !v.is_null());
    match raw {
        Some(serde_json::Value::Array(items)) => {
            for f in items {
                let column = ["column", "col", "field", "name"]
                    .iter()
                    .find_map(|k| f[*k].as_str())
                    .ok_or("Each filter needs a \"column\".")?;
                let op_text = ["op", "operator", "operation", "condition"].iter().find_map(|k| f[*k].as_str()).unwrap_or("=");
                let op = op_of(op_text).ok_or_else(|| format!("Unknown filter \"{}\" on {}.", op_text, column))?;
                let value = ["value", "values", "val"]
                    .iter()
                    .map(|k| f[*k].clone())
                    .find(|v| !v.is_null())
                    .unwrap_or(serde_json::Value::Null);
                filters.push(Filter { column: column.to_string(), op: op.to_string(), value });
            }
        }
        Some(serde_json::Value::Object(map)) => {
            for (column, value) in map {
                filters.push(Filter { column: column.clone(), op: "=".to_string(), value: value.clone() });
            }
        }
        _ => {}
    }
    let mut group_by = args["group_by"].as_str().or_else(|| args["group"].as_str()).map(str::to_string);
    let mut group_part = args["group_part"].as_str().or_else(|| args["by"].as_str()).map(fold);
    if let Some(g) = group_by.clone() {
        // "year(start_date)", "start_date:year", "year of start_date"
        let lower = fold(&g);
        for part in ["year", "month"] {
            let open = format!("{part}(");
            let suffix = format!(":{part}");
            let of = format!("{part} of ");
            let inner = lower
                .strip_prefix(open.as_str())
                .and_then(|r| r.strip_suffix(')'))
                .or_else(|| lower.strip_suffix(suffix.as_str()))
                .or_else(|| lower.strip_prefix(of.as_str()));
            if let Some(inner) = inner {
                group_by = Some(inner.trim().to_string());
                group_part = Some(part.to_string());
            }
        }
    }
    let group_part = group_part.filter(|p| p == "year" || p == "month");
    let order = args["order"]
        .as_str()
        .or_else(|| args["sort"].as_str())
        .map(|s| if fold(s).starts_with("asc") { "asc".to_string() } else { "desc".to_string() });
    Ok(Query {
        filters,
        operation: operation.to_string(),
        column: ["column", "value_column", "field", "operation_on", "on", "of", "target", "measure"]
            .iter()
            .find_map(|k| args[*k].as_str())
            .map(str::to_string),
        group_by,
        group_part,
        order,
        limit: args["limit"].as_u64().map(|n| n as usize),
    })
}

pub(crate) fn number_arg(v: &serde_json::Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| parse_number(s, false).or_else(|| parse_number(s, true))))
}

pub(crate) fn text_arg(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// A date value as the model may write it: "2013", "2013-03", "2013-03-01",
/// "03/2013", "March 2013" -> an ISO date or its start.
pub(crate) fn date_arg(v: &serde_json::Value) -> Option<String> {
    let s = text_arg(v);
    if s.len() == 4 && s.chars().all(|c| c.is_ascii_digit()) {
        return Some(s);
    }
    if s.len() == 7 && s.as_bytes()[4] == b'-' {
        return Some(s);
    }
    if let Some((m, y)) = s.split_once('/') {
        if y.len() == 4 {
            if let (Ok(m), Ok(y)) = (m.parse::<u32>(), y.parse::<i32>()) {
                return Some(format!("{y}-{m:02}"));
            }
        }
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(&format!("1 {}", s), "%d %B %Y") {
        return Some(d.format("%Y-%m").to_string());
    }
    parse_date(&s, true)
}

/// One filter as SQL, with its parameters.
/// A LIKE pattern (with `ESCAPE '\'`) for text containing `value` as
/// written: its "%" and "_" are themselves, not wildcards ("100%").
pub(crate) fn like_containing(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

pub(crate) fn filter_sql(t: &TableInfo, f: &Filter) -> Result<(String, Vec<SqlValue>), String> {
    let col = find_column(t, &f.column)
        .ok_or_else(|| format!("No column \"{}\" in {}. Columns: {}.", f.column, table_label(t), column_names(t)))?;
    let q = quote(&col.name);
    let bad = |what: &str| format!("Filter on {}: {}.", col.name, what);
    let number = |v: &serde_json::Value| {
        number_arg(v).map(SqlValue::Real).ok_or_else(|| bad(&format!("\"{}\" isn't a number", text_arg(v))))
    };
    Ok(match (f.op.as_str(), col.kind) {
        ("empty", _) => (format!("({q} IS NULL OR {q} = '')"), vec![]),
        ("not_empty", _) => (format!("({q} IS NOT NULL AND {q} <> '')"), vec![]),
        ("year", _) => {
            let y: String = text_arg(&f.value).chars().take(4).collect();
            (format!("substr({q}, 1, 4) = ?"), vec![SqlValue::Text(y)])
        }
        ("month", _) => match date_arg(&f.value) {
            Some(d) if d.len() >= 7 => (format!("substr({q}, 1, 7) = ?"), vec![SqlValue::Text(d[..7].to_string())]),
            _ => {
                let m = number_arg(&f.value)
                    .filter(|m| (1.0..=12.0).contains(m))
                    .ok_or_else(|| bad("a month is 1 to 12 or 2013-03"))?;
                (format!("substr({q}, 6, 2) = ?"), vec![SqlValue::Text(format!("{:02}", m as u32))])
            }
        },
        // "%" and "_" in the value are themselves, not wildcards ("100%").
        ("contains", _) => (format!("{q} LIKE ? ESCAPE '\\'"), vec![SqlValue::Text(like_containing(&text_arg(&f.value)))]),
        ("in", kind) => {
            let items = f.value.as_array().cloned().unwrap_or_else(|| vec![f.value.clone()]);
            if items.is_empty() {
                return Err(bad("\"in\" needs a list of values"));
            }
            let slots = vec!["?"; items.len()].join(", ");
            let params = items
                .iter()
                .map(|v| if kind == Kind::Number { number(v) } else { Ok(SqlValue::Text(text_arg(v))) })
                .collect::<Result<_, _>>()?;
            let collate = if kind == Kind::Text { " COLLATE NOCASE" } else { "" };
            (format!("{q}{collate} IN ({slots})"), params)
        }
        ("between", kind) => {
            let pair = f.value.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad("\"between\" needs [low, high]"))?;
            if kind == Kind::Date {
                let (Some(a), Some(b)) = (date_arg(&pair[0]), date_arg(&pair[1])) else {
                    return Err(bad("\"between\" needs two dates"));
                };
                // Each end on its own length: 2013 to 2014-06 includes June.
                (
                    format!("substr({q}, 1, {}) >= ? AND substr({q}, 1, {}) <= ?", a.len(), b.len()),
                    vec![SqlValue::Text(a), SqlValue::Text(b)],
                )
            } else {
                (format!("{q} BETWEEN ? AND ?"), vec![number(&pair[0])?, number(&pair[1])?])
            }
        }
        // A date compared on its first characters: "2013" or "2013-03"
        // stand for the whole year or month.
        (op, Kind::Date) => {
            let d = date_arg(&f.value)
                .ok_or_else(|| bad(&format!("\"{}\" isn't a date (write 2013, 2013-03 or 2013-03-01)", text_arg(&f.value))))?;
            (format!("substr({q}, 1, {}) {op} ?", d.len()), vec![SqlValue::Text(d)])
        }
        (op, Kind::Number) => (format!("{q} {op} ?"), vec![number(&f.value)?]),
        ("=" | "!=", Kind::Text) => (format!("{q} {} ? COLLATE NOCASE", f.op), vec![SqlValue::Text(text_arg(&f.value))]),
        (op, Kind::Text) => (format!("{q} {op} ?"), vec![SqlValue::Text(text_arg(&f.value))]),
    })
}

/// Why nothing matched, filter by filter, with what the data does hold, so
/// the model can try again ("Austria" -> "AT") or say it isn't there.
pub(crate) fn explain_no_rows(db: &Database, t: &TableInfo, parts: &[(String, Vec<SqlValue>)], filters: &[Filter]) -> String {
    let mut lines = Vec::new();
    for ((sql, params), f) in parts.iter().zip(filters) {
        if count_where(db, t, &format!("WHERE {}", sql), params).unwrap_or(0) > 0 {
            continue;
        }
        let Some(col) = find_column(t, &f.column) else { continue };
        let line = match col.kind {
            Kind::Text => {
                let wanted = fold(&text_arg(&f.value));
                let mut values = top_values(db, t, &col.name, 1000);
                // Values close to the one asked first ("North" ~ "North
                // region"); not two letters inside a word ("de" in "Sweden").
                values.sort_by_key(|(v, _)| {
                    let v = fold(v);
                    !(v.contains(&wanted) || (v.chars().count() >= 3 && wanted.contains(&v)))
                });
                let total = values.len();
                // All of them when they're short (country codes, regions):
                // the one meant must be there for the model to pick it.
                let mut shown: Vec<String> = Vec::new();
                let mut length = 0;
                for (v, _) in values {
                    length += v.chars().count() + 2;
                    if shown.len() >= VALUES_NAMED && length > ERROR_VALUES_CHARS {
                        break;
                    }
                    shown.push(v);
                }
                let more = if total > shown.len() { format!(" (and {} more)", total - shown.len()) } else { String::new() };
                format!(
                    "No row has {} {} {}. Values in {}: {}{}.",
                    col.name, f.op, text_arg(&f.value), col.name, shown.join(", "), more
                )
            }
            _ => {
                let (lo, hi) = range(db, t, &quote(&col.name));
                format!("No row has {} {} {}. {} goes from {} to {}.", col.name, f.op, text_arg(&f.value), col.name, lo, hi)
            }
        };
        lines.push(line);
    }
    if lines.is_empty() {
        lines.push("Each condition matches rows, but no row matches all of them together.".to_string());
    }
    // Only a date or number outside the data's range: there's nothing to
    // fix, the table doesn't hold it. Said up front so no other year is
    // tried in its place (2025's revenue was given as 2027's).
    let only_ranges = !lines.is_empty() && lines.iter().all(|l| l.contains(" goes from "));
    let start = if only_ranges { NO_DATA } else { "No matching rows." };
    format!("{} {}", start, lines.join(" "))
}

/// How a query error starts when the table can't hold the answer at all
/// (see chat::Turn::run: no retry then).
pub const NO_DATA: &str = "No data: the table doesn't cover this.";

/// query_table: computes over every row of the table and says how.
/// Month names in English, French and Spanish (folded), for "in March".
pub(crate) fn month_number(word: &str) -> Option<u32> {
    const MONTHS: [&[&str]; 12] = [
        &["january", "janvier", "enero"],
        &["february", "fevrier", "febrero"],
        &["march", "mars", "marzo"],
        &["april", "avril", "abril"],
        &["may", "mai", "mayo"],
        &["june", "juin", "junio"],
        &["july", "juillet", "julio"],
        &["august", "aout", "agosto"],
        &["september", "septembre", "septiembre"],
        &["october", "octobre", "octubre"],
        &["november", "novembre", "noviembre"],
        &["december", "decembre", "diciembre"],
    ];
    MONTHS.iter().position(|names| names.contains(&word)).map(|i| i as u32 + 1)
}

/// Question words that say what to compute, not which rows: never a filter
/// even when a cell holds them ("CARD PAYMENT").
pub(crate) const NOT_A_CONDITION: &[&str] = &[
    "total", "much", "many", "what", "which", "where", "when", "with", "from", "that", "this", "have", "there",
    "spend", "spent", "paid", "payment", "payments", "amount", "cost", "costs", "price", "value", "sales", "sold",
    "sell", "average", "number", "count", "biggest", "largest", "smallest", "highest", "lowest", "last", "first",
    "combien", "quel", "quelle", "quels", "total", "moyen", "moyenne", "depense", "paye", "montant", "pour", "dans",
    "cuanto", "cuanta", "cuantos", "cuantas", "cual", "media", "gasto", "pago", "importe", "para", "todos",
];

/// What the question names that the computation left out: a word found in
/// a text column's cells, or a month with no filter on the date, that no
/// filter uses ("Netflix payments" counted over every row). One hint per
/// missing condition, for the model to fix its call; empty when the
/// filters cover the question.
pub fn missed_conditions(db: &Database, tables: &[TableInfo], args: &serde_json::Value, question: &str) -> Vec<String> {
    let Ok(query) = parse_query(args) else { return Vec::new() };
    let mut used: Vec<String> = query.filters.iter().map(|f| f.column.clone()).collect();
    used.extend(query.column.clone());
    used.extend(query.group_by.clone());
    let Ok(t) = pick(tables, args, &used) else { return Vec::new() };
    let covered = fold(&query.filters.iter().map(|f| f.value.to_string()).collect::<Vec<_>>().join(" "));
    let column_words = fold(&t.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" "));
    let filtered = |name: &str| query.filters.iter().any(|f| find_column(t, &f.column).is_some_and(|c| c.name == name));

    let mut words: Vec<String> = Vec::new();
    for w in fold(question).split(|c: char| !c.is_alphanumeric()) {
        if w.len() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !words.iter().any(|x| x == w) {
            words.push(w.to_string());
        }
    }
    let mut hints = Vec::new();
    for w in &words {
        if let Some(month) = month_number(w) {
            if let Some(dc) = t.columns.iter().find(|c| c.kind == Kind::Date) {
                if !filtered(&dc.name) {
                    let (lo, hi) = range(db, t, &quote(&dc.name));
                    let year = match (lo.get(..4), hi.get(..4)) {
                        (Some(a), Some(b)) if a == b => a.to_string(),
                        _ => "YEAR".to_string(),
                    };
                    hints.push(format!(
                        "The question names a month (\"{w}\") but no filter limits {} to it: add {{\"column\": \"{}\", \"op\": \"=\", \"value\": \"{year}-{month:02}\"}}.",
                        dc.name, dc.name
                    ));
                }
                continue;
            }
        }
        // "payments" finds "PAYMENT": the word without a plural ending.
        let stem = match w.strip_suffix('s') {
            Some(s) if s.len() >= 4 => s,
            _ => w.as_str(),
        };
        if stem.len() < 4 || NOT_A_CONDITION.contains(&w.as_str()) || covered.contains(stem) || column_words.contains(stem) {
            continue;
        }
        for c in t.columns.iter().filter(|c| c.kind == Kind::Text) {
            let q = quote(&c.name);
            let sql = format!("SELECT {q}, COUNT(*) OVER () FROM {} WHERE {q} LIKE ? LIMIT 20", t.table_name);
            let found: Vec<(String, i64)> = db
                .with_conn(|cn| {
                    let mut stmt = cn.prepare(&sql).map_err(|e| e.to_string())?;
                    let rows = stmt
                        .query_map([format!("%{stem}%")], |r| Ok((sql_text(r.get(0)?), r.get::<_, i64>(1)?)))
                        .map_err(|e| e.to_string())?
                        .filter_map(|r| r.ok())
                        .collect();
                    Ok(rows)
                })
                .unwrap_or_default();
            let Some((_, matches)) = found.first() else { continue };
            // A word in most rows doesn't pick any out.
            if *matches * 2 > t.rows {
                continue;
            }
            // The whole word, not a piece of another ("art" in "party").
            let sample = found.iter().map(|(v, _)| v).find(|v| {
                fold(v).split(|c: char| !c.is_alphanumeric()).any(|vw| vw.starts_with(stem) && vw.len() <= stem.len() + 2)
            });
            if let Some(sample) = sample {
                hints.push(format!(
                    "\"{w}\" from the question is in column {} (for example \"{sample}\", {matches} rows), but no filter uses it: \
                     add {{\"column\": \"{}\", \"op\": \"contains\", \"value\": \"{stem}\"}} if the question means those rows.",
                    c.name, c.name
                ));
                break;
            }
        }
    }
    hints
}

pub fn run_query(db: &Database, tables: &[TableInfo], args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let query = parse_query(args)?;
    let mut used: Vec<String> = query.filters.iter().map(|f| f.column.clone()).collect();
    used.extend(query.column.clone());
    used.extend(query.group_by.clone());
    let t = pick(tables, args, &used)?;

    let parts: Vec<(String, Vec<SqlValue>)> = query.filters.iter().map(|f| filter_sql(t, f)).collect::<Result<_, _>>()?;
    let where_sql = if parts.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", parts.iter().map(|(s, _)| s.as_str()).collect::<Vec<_>>().join(" AND "))
    };
    let params: Vec<SqlValue> = parts.iter().flat_map(|(_, p)| p.clone()).collect();

    let matched = count_where(db, t, &where_sql, &params)?;
    if matched == 0 {
        return Err(explain_no_rows(db, t, &parts, &query.filters));
    }

    let op = query.operation.as_str();
    let col = match &query.column {
        Some(name) => Some(
            find_column(t, name)
                .ok_or_else(|| format!("No column \"{}\" in {}. Columns: {}.", name, table_label(t), column_names(t)))?,
        ),
        None if matches!(op, "sum" | "average" | "min" | "max" | "distinct") => {
            // The only number column, when there is just one.
            let numbers: Vec<&Column> = t.columns.iter().filter(|c| c.kind == Kind::Number).collect();
            match (op, numbers.as_slice()) {
                ("sum" | "average" | "min" | "max", [only]) => Some(*only),
                _ => return Err(format!("Say which column to {} with \"column\". Columns: {}.", op, column_names(t))),
            }
        }
        None => None,
    };
    if let Some(c) = col {
        if matches!(op, "sum" | "average") && c.kind != Kind::Number {
            let numbers: Vec<&str> = t.columns.iter().filter(|c| c.kind == Kind::Number).map(|c| c.name.as_str()).collect();
            return Err(format!("{} isn't a number column: it can't be added up. Number columns: {}.", c.name, numbers.join(", ")));
        }
    }
    let agg = match (op, col) {
        ("sum", Some(c)) => format!("SUM({})", quote(&c.name)),
        ("average", Some(c)) => format!("AVG({})", quote(&c.name)),
        ("min", Some(c)) => format!("MIN({})", quote(&c.name)),
        ("max", Some(c)) => format!("MAX({})", quote(&c.name)),
        _ => "COUNT(*)".to_string(),
    };

    let rows_sql = format!("SELECT * FROM {} {} ORDER BY {} LIMIT {}", t.table_name, where_sql, quote(ROW_COLUMN), ROWS_SHOWN);
    let mut result = serde_json::json!({
        "file": t.filename,
        "sheet": t.sheet,
        "query": query,
        "rows_used": matched,
        "columns": std::iter::once("row".to_string()).chain(t.columns.iter().map(|c| c.name.clone())).collect::<Vec<_>>(),
        "rows": select_rows(db, t, &rows_sql, &params)?,
    });
    if let Some(c) = col {
        result["column"] = c.name.clone().into();
        result["unit"] = c.unit.clone().into();
    }

    let err = |e: rusqlite::Error| e.to_string();
    // Per group: "AT per year", "revenue by region". Not when the groups
    // can only be one (grouped by a column the filters fix to one value)
    // or one row each (grouped by an id): the model added it needlessly,
    // and the answer is the plain total or average.
    let group = match &query.group_by {
        Some(g) => {
            let gc = find_column(t, g).ok_or_else(|| format!("No column \"{}\" to group by. Columns: {}.", g, column_names(t)))?;
            let fixed = query
                .filters
                .iter()
                .any(|f| f.op == "=" && find_column(t, &f.column).is_some_and(|c| c.name == gc.name));
            let one_row_each = gc.kind == Kind::Text
                && matches!(op, "sum" | "average" | "count")
                && distinct_count(db, t, &gc.name) >= t.rows;
            (!fixed && !one_row_each).then_some(gc)
        }
        None => None,
    };
    if let Some(gc) = group {
        let key = match (gc.kind, query.group_part.as_deref()) {
            (Kind::Date, Some("month")) => format!("substr({}, 1, 7)", quote(&gc.name)),
            (Kind::Date, _) => format!("substr({}, 1, 4)", quote(&gc.name)),
            _ => quote(&gc.name),
        };
        let order = match query.order.as_deref() {
            Some("asc") => "value ASC",
            Some(_) => "value DESC",
            None => "grp",
        };
        let limit = query.limit.unwrap_or(100).min(500);
        let sql = format!(
            "SELECT {key} AS grp, {agg} AS value, COUNT(*) FROM {} {} GROUP BY grp ORDER BY {order} LIMIT {limit}",
            t.table_name, where_sql
        );
        let groups: Vec<serde_json::Value> = db.with_conn(|c| {
            let mut stmt = c.prepare(&sql).map_err(err)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(&params), |r| {
                    Ok(serde_json::json!({ "group": json_of(r.get(0)?), "value": json_of(r.get(1)?), "rows": r.get::<_, i64>(2)? }))
                })
                .map_err(err)?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })?;
        result["group_by"] = gc.name.clone().into();
        if gc.kind == Kind::Date {
            result["group_part"] = query.group_part.clone().unwrap_or_else(|| "year".to_string()).into();
        }
        result["groups"] = groups.into();
        return Ok(result);
    }

    match op {
        "list" => {
            // A limit only with an order ("the 3 biggest"): without one, a
            // limit just loses rows (13 names asked, 10 given).
            let limit = match query.order {
                Some(_) => query.limit.unwrap_or(ROWS_SHOWN).min(ROWS_SHOWN),
                None => ROWS_SHOWN,
            };
            let order = match (&query.order, col) {
                (Some(o), Some(c)) => format!("{} {}", quote(&c.name), if o == "asc" { "ASC" } else { "DESC" }),
                _ => quote(ROW_COLUMN),
            };
            let sql = format!("SELECT * FROM {} {} ORDER BY {} LIMIT {}", t.table_name, where_sql, order, limit);
            result["rows"] = select_rows(db, t, &sql, &params)?.into();
        }
        "distinct" => {
            let q = quote(&col.expect("checked above").name);
            let sql = format!(
                "SELECT {q}, COUNT(*) FROM {} {} GROUP BY {q} ORDER BY COUNT(*) DESC LIMIT {}",
                t.table_name, where_sql, ROWS_SHOWN
            );
            let values: Vec<serde_json::Value> = db.with_conn(|cn| {
                let mut stmt = cn.prepare(&sql).map_err(err)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(&params), |r| {
                        Ok(serde_json::json!({ "value": json_of(r.get(0)?), "rows": r.get::<_, i64>(1)? }))
                    })
                    .map_err(err)?
                    .filter_map(|r| r.ok())
                    .collect();
                Ok(rows)
            })?;
            result["values"] = values.into();
        }
        _ => {
            let sql = format!("SELECT {agg} FROM {} {}", t.table_name, where_sql);
            let value: SqlValue =
                db.with_conn(|c| c.query_row(&sql, rusqlite::params_from_iter(&params), |r| r.get(0)).map_err(err))?;
            if let SqlValue::Real(f) = value {
                result["result_text"] = format_number(f).into();
            } else if let SqlValue::Integer(i) = value {
                result["result_text"] = format_number(i as f64).into();
            }
            result["result"] = json_of(value.clone());
            // min/max: the rows holding that value ("the cheapest item").
            if let (Some(c), "min" | "max") = (col, op) {
                let mut at = params.clone();
                at.push(value);
                let joiner = if where_sql.is_empty() { "WHERE" } else { "AND" };
                let sql = format!(
                    "SELECT * FROM {} {} {} {} = ? ORDER BY {} LIMIT 5",
                    t.table_name, where_sql, joiner, quote(&c.name), quote(ROW_COLUMN)
                );
                result["rows"] = select_rows(db, t, &sql, &at)?.into();
            }
        }
    }
    Ok(result)
}

pub(crate) fn select_rows(db: &Database, t: &TableInfo, sql: &str, params: &[SqlValue]) -> Result<Vec<serde_json::Value>, String> {
    let err = |e: rusqlite::Error| e.to_string();
    db.with_conn(|c| {
        let mut stmt = c.prepare(sql).map_err(err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                let mut row = serde_json::Map::new();
                row.insert("row".to_string(), r.get::<_, i64>(0)?.into());
                for (i, col) in t.columns.iter().enumerate() {
                    row.insert(col.name.clone(), json_of(r.get(i + 1)?));
                }
                Ok(serde_json::Value::Object(row))
            })
            .map_err(err)?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    })
}

/// The SQL variant, for the eval: one read-only SELECT written by the
/// model, over the table named `data`. SQLite's authorizer allows reading
/// that one table and nothing else (no other table, no writing, no
/// ATTACH), and a progress handler stops it after a few seconds.
pub fn run_sql(db: &Database, tables: &[TableInfo], args: &serde_json::Value) -> Result<serde_json::Value, String> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let sql = args["sql"]
        .as_str()
        .or_else(|| args["query"].as_str())
        .ok_or("Missing \"sql\".")?
        .trim()
        .trim_end_matches(';')
        .to_string();
    if sql.contains(';') {
        return Err("One SELECT only.".to_string());
    }
    let t = pick(tables, args, &[])?;
    let full = match sql.strip_prefix("WITH ").or_else(|| sql.strip_prefix("with ")) {
        Some(rest) => format!("WITH data AS (SELECT * FROM {}), {}", t.table_name, rest),
        None => format!("WITH data AS (SELECT * FROM {}) {}", t.table_name, sql),
    };
    let allowed = t.table_name.clone();
    let started = std::time::Instant::now();
    db.with_conn_mut(|c| {
        c.authorizer(Some(move |ctx: AuthContext<'_>| match ctx.action {
            AuthAction::Select | AuthAction::Function { .. } | AuthAction::Recursive => Authorization::Allow,
            AuthAction::Read { table_name, .. } if table_name == allowed || table_name.is_empty() => Authorization::Allow,
            _ => Authorization::Deny,
        }))
        // Without the guard in place, the model's query doesn't run.
        .map_err(|e| format!("SQL error: {}", e))?;
        let limited = c.progress_handler(10_000, Some(move || started.elapsed() > std::time::Duration::from_secs(5)));
        let out = (|| {
            limited.map_err(|e| format!("SQL error: {}", e))?;
            let mut stmt = c.prepare(&full).map_err(|e| format!("SQL error: {}. Columns: {}.", e, column_names(t)))?;
            if !stmt.readonly() {
                return Err("Only a SELECT is allowed.".to_string());
            }
            let names: Vec<String> = stmt.column_names().map(|s| s.to_string()).collect();
            let rows: Vec<serde_json::Value> = stmt
                .query_map([], |r| {
                    let mut row = serde_json::Map::new();
                    for (i, n) in names.iter().enumerate() {
                        row.insert(n.clone(), json_of(r.get(i)?));
                    }
                    Ok(serde_json::Value::Object(row))
                })
                .map_err(|e| format!("SQL error: {}", e))?
                .take(ROWS_SHOWN)
                .collect::<Result<_, _>>()
                .map_err(|e| format!("SQL error: {}", e))?;
            if rows.is_empty() {
                return Err(format!("The query returned no rows. Columns: {}.", column_names(t)));
            }
            Ok(serde_json::json!({ "file": t.filename, "sheet": t.sheet, "sql": sql, "result_rows": rows }))
        })();
        // Both removed even if the query failed; the connection is shared.
        let cleared = c.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
        let unlimited = c.progress_handler(0, None::<fn() -> bool>);
        cleared.and(unlimited).map_err(|e| format!("SQL error: {}", e))?;
        out
    })
}
