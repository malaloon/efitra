use super::*;

fn grid(rows: &[&[&str]]) -> Grid {
    Grid {
        sheet: "S".to_string(),
        first_row: 1,
        rows: rows.iter().map(|r| r.iter().map(|c| text_cell(c)).collect()).collect(),
    }
}

#[test]
fn reads_numbers_as_written_in_europe_and_the_us() {
    for (s, comma, n) in [
        ("1 250,00", true, 1250.0),
        ("1\u{a0}250,00", true, 1250.0),
        ("1.250,00", true, 1250.0),
        ("1,250.00", false, 1250.0),
        ("-1.250,00 €", true, -1250.0),
        ("€ 35,50", true, 35.5),
        ("(500)", false, -500.0),
        ("15 %", false, 15.0),
        ("kr 1 200", true, 1200.0),
        ("1 200 kr", true, 1200.0),
        ("25,83", true, 25.83),
        ("1.250", true, 1250.0),
        ("1,250", false, 1250.0),
        ("25.830", false, 25.83),
        ("-45.20", false, -45.2),
        ("3200.00", false, 3200.0),
        ("1,234,567.89", false, 1234567.89),
    ] {
        assert_eq!(parse_number(s, comma), Some(n), "{s}");
    }
    for s in ["SO-1001", "2026-01-01", "01/02/2026", "abc", "12:30", "1,2,3", ""] {
        assert_eq!(parse_number(s, false), None, "{s}");
    }
}

#[test]
fn reads_dates_in_the_column_order() {
    assert_eq!(parse_date("2026-03-01", true).as_deref(), Some("2026-03-01"));
    assert_eq!(parse_date("01/03/2026", true).as_deref(), Some("2026-03-01"));
    assert_eq!(parse_date("01/03/2026", false).as_deref(), Some("2026-01-03"));
    assert_eq!(parse_date("March 3, 2026", true).as_deref(), Some("2026-03-03"));
    assert_eq!(parse_date("3 March 2026", true).as_deref(), Some("2026-03-03"));
    assert_eq!(parse_date("2026-03-01 14:30:00", true).as_deref(), Some("2026-03-01 14:30:00"));
    assert!(day_first(&["28/01/2026", "03/02/2026"]));
    assert!(!day_first(&["01/28/2026", "02/03/2026"]));
    assert_eq!(parse_date("2013", true), None);
}

#[test]
fn finds_the_header_under_a_title_and_leaves_totals_out() {
    let g = grid(&[
        &["Household budget 2026"],
        &["Prepared in January"],
        &[],
        &["Month", "Category", "Planned", "Actual"],
        &["January", "Rent", "1450", "1450"],
        &["January", "Groceries", "600", "642"],
        &[],
        &["Total", "", "2050", "2092"],
    ]);
    let t = detect(&g).unwrap();
    assert_eq!(t.header_row, 4);
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.total_rows, 1);
    assert_eq!(t.columns[2].kind, Kind::Number);
    assert_eq!(t.columns[0].kind, Kind::Text);
    assert_eq!(t.rows[1].line, 6);
    assert_eq!(t.rows[1].values[3], Value::Num(642.0));
}

#[test]
fn types_a_french_bank_statement() {
    let g = grid(&[
        &["Date opération", "Libellé", "Débit", "Crédit"],
        &["01/01/2026", "CB CARREFOUR MARKET 01/01", "25,83", ""],
        &["03/01/2026", "PRLV LOYER", "1\u{a0}250,00", ""],
        &["28/01/2026", "VIR SALAIRE", "", "2\u{a0}650,00"],
    ]);
    let t = detect(&g).unwrap();
    assert_eq!(t.columns[0].kind, Kind::Date);
    assert_eq!(t.columns[2].kind, Kind::Number);
    assert_eq!(t.rows[0].values[0], Value::Text("2026-01-01".into()));
    assert_eq!(t.rows[1].values[2], Value::Num(1250.0));
    assert_eq!(t.rows[2].values[2], Value::Null);
    assert_eq!(t.rows[2].values[3], Value::Num(2650.0));
}

#[test]
fn no_table_in_free_form_sheets_or_two_row_headers() {
    let free = grid(&[
        &["Lisbon trip"],
        &[],
        &["Getting there", "", "", "", "Notes"],
        &["Flights", "", "412.8", "", "Book the tour"],
        &["Hotel, 4 nights", "140 per night", "560"],
    ]);
    assert!(detect(&free).is_none());
    let two = Grid {
        sheet: "Units".into(),
        first_row: 1,
        rows: vec![
            vec![Raw::Empty, Raw::Num(2024.0), Raw::Empty, Raw::Num(2025.0)],
            ["Product", "Q1", "Q2", "Q1"].iter().map(|c| text_cell(c)).collect(),
            vec![Raw::Text("A".into()), Raw::Num(1.0), Raw::Num(2.0), Raw::Num(3.0)],
        ],
    };
    assert!(detect(&two).is_none());
}

#[test]
fn subtotal_rows_are_left_out_but_not_lookalikes() {
    assert!(is_total_label("Subtotal North"));
    assert!(is_total_label("Grand total"));
    assert!(is_total_label("TOTAL"));
    assert!(is_total_label("Sous-total"));
    assert!(!is_total_label("Summer sale"));
    assert!(!is_total_label("Totally new"));
}

#[test]
fn saves_tables_and_removes_them() {
    let db = Database::in_memory();
    db.execute("CREATE TABLE documents (id TEXT PRIMARY KEY)", &[]).unwrap();
    init(&db).unwrap();
    db.execute("INSERT INTO documents (id) VALUES ('d')", &[]).unwrap();
    let t = detect(&grid(&[&["country", "sum"], &["AT", "10"], &["AT", "5,5"], &["BE", "1"]])).unwrap();
    save(&db, "d", &[t]).unwrap();
    let (name, sum): (String, f64) = db
        .with_conn(|c| {
            let name: String = c
                .query_row("SELECT table_name FROM document_tables WHERE document_id = 'd'", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            let sum = c
                .query_row(&format!("SELECT SUM(\"sum\") FROM {} WHERE country = 'AT'", name), [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            Ok((name, sum))
        })
        .unwrap();
    assert_eq!(sum, 15.5);
    delete(&db, "d").unwrap();
    let left: i64 = db
        .with_conn(|c| {
            c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = ?1", [&name], |r| r.get(0))
                .map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn passages_are_cut_between_rows_and_name_their_columns() {
    let text = "[Sheet: S]\ncountry | sum\nAT | 10\nAT | 5,5\nBE | 1";
    let t = detect(&grid(&[&["country", "sum"], &["AT", "10"], &["AT", "5,5"], &["BE", "1"]])).unwrap();
    let chunks = text_chunks(text, &[t], 60);
    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0], "[Sheet: S]\nColumns: country | sum\nAT | 10\nAT | 5,5\nBE | 1");
    let long: String = (0..100).map(|i| format!("AT | {}\n", i)).collect();
    let chunks = text_chunks(&format!("country | sum\n{}", long), &[], 60);
    assert!(chunks.len() > 1);
    assert!(chunks.iter().all(|c| c.lines().all(|l| l == "country | sum" || l.starts_with("AT | ")) ), "{chunks:?}");
}
