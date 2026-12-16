//! Numbers and dates as people write them.

use super::*;

/// Whether this column writes decimals with a comma ("1 250,00"), from the
/// values that say so: both separators (the last is the decimal one), or
/// one separator once not followed by exactly 3 digits.
pub(crate) fn decimal_comma(texts: &[&str]) -> bool {
    let (mut comma, mut dot) = (0, 0);
    for s in texts {
        let t: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
        match (t.rfind('.'), t.rfind(',')) {
            (Some(d), Some(c)) if c > d => comma += 1,
            (Some(_), Some(_)) => dot += 1,
            (None, Some(c)) if t.matches(',').count() == 1 && t.len() - c - 1 != 3 => comma += 1,
            (Some(d), None) if t.matches('.').count() == 1 && t.len() - d - 1 != 3 => dot += 1,
            _ => {}
        }
    }
    comma > dot
}

/// A number written as text: "1 250,00", "1.250,00", "1,250.00", "-35,50 €",
/// "(500)", "15 %", "kr 1 200". `decimal_comma` decides "1.250" and "1,250".
pub fn parse_number(s: &str, decimal_comma: bool) -> Option<f64> {
    let mut t = s.trim();
    let mut negative = false;
    if t.starts_with('(') && t.ends_with(')') && t.len() > 2 {
        negative = true;
        t = &t[1..t.len() - 1];
    }
    let mut t: String = t
        .chars()
        .filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\'' | '€' | '$' | '£' | '¥' | '%'))
        .collect();
    let lower = t.to_lowercase();
    for code in ["sek", "nok", "dkk", "eur", "usd", "gbp", "chf", "kr"] {
        if let Some(rest) = lower.strip_suffix(code) {
            t.truncate(rest.len());
            break;
        }
        if lower.starts_with(code) {
            t = t[code.len()..].to_string();
            break;
        }
    }
    let mut t = t.as_str();
    if let Some(rest) = t.strip_prefix(['-', '−']) {
        negative = !negative;
        t = rest;
    } else if let Some(rest) = t.strip_prefix('+') {
        t = rest;
    } else if let Some(rest) = t.strip_suffix('-') {
        negative = !negative;
        t = rest;
    }
    if !t.starts_with(|c: char| c.is_ascii_digit()) || !t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return None;
    }
    let dots = t.matches('.').count();
    let commas = t.matches(',').count();
    let plain = match (dots, commas) {
        (0, 0) => t.to_string(),
        (_, 0) | (0, _) => {
            let sep = if dots > 0 { '.' } else { ',' };
            let groups: Vec<&str> = t.split(sep).collect();
            let decimal = groups.len() == 2
                && (groups[1].len() != 3 || (sep == ',') == decimal_comma);
            if decimal {
                format!("{}.{}", groups[0], groups[1])
            } else if groups[1..].iter().all(|g| g.len() == 3) && groups[0].len() <= 3 {
                groups.concat()
            } else {
                return None;
            }
        }
        _ => {
            let (dec, thousands) = if t.rfind('.') > t.rfind(',') { ('.', ',') } else { (',', '.') };
            if t.matches(dec).count() != 1 {
                return None;
            }
            t.replace(thousands, "").replace(dec, ".")
        }
    };
    let n: f64 = plain.parse().ok()?;
    Some(if negative { -n } else { n })
}

/// "%" or the currency sign most of the column's text values carry.
pub(crate) fn unit_of(texts: &[&str]) -> Option<String> {
    if texts.is_empty() {
        return None;
    }
    ["%", "€", "$", "£", "kr"]
        .iter()
        .find(|u| texts.iter().filter(|s| s.to_lowercase().contains(*u)).count() * 2 > texts.len())
        .map(|u| u.to_string())
}

// --------------------------------------------------------------- dates

/// Whether "03/04/2026" is the 3rd of April: yes unless a value shows the
/// month first ("04/13/2026"). Day first is the European default.
pub(crate) fn day_first(texts: &[&str]) -> bool {
    let mut day_first = None;
    for s in texts {
        if let Some((a, b, _)) = numeric_date_parts(s) {
            if a > 12 {
                return true;
            }
            if b > 12 {
                day_first = Some(false);
            }
        }
    }
    day_first.unwrap_or(true)
}

pub(crate) fn numeric_date_parts(s: &str) -> Option<(u32, u32, i32)> {
    let parts: Vec<&str> = s.trim().split(['/', '.', '-']).collect();
    if parts.len() != 3 || parts[2].len() != 4 || parts[0].len() > 2 || parts[1].len() > 2 {
        return None;
    }
    Some((parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?))
}

/// A date written as text, as ISO: "2026-03-01", "01/03/2026",
/// "March 1, 2026", "1 March 2026", "2026-03-01 14:30:00".
pub fn parse_date(s: &str, day_first: bool) -> Option<String> {
    use chrono::{NaiveDate, NaiveDateTime};
    let t = s.trim().trim_end_matches('Z');
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(t, f) {
            return Some(iso(dt));
        }
    }
    for f in ["%Y-%m-%d", "%Y/%m/%d", "%B %d, %Y", "%B %d %Y", "%d %B %Y", "%d %B, %Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(t, f) {
            return Some(d.format("%Y-%m-%d").to_string());
        }
    }
    let (a, b, year) = numeric_date_parts(t)?;
    let (day, month) = if day_first { (a, b) } else { (b, a) };
    NaiveDate::from_ymd_opt(year, month, day).map(|d| d.format("%Y-%m-%d").to_string())
}
