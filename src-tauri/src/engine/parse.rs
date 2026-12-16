//! Reading imported documents: PDF (scanned pages with OCR), images (OCR),
//! spreadsheets (xlsx, xls, xlsm, ods), CSV, Word (docx), HTML and plain
//! text.
//!
//! Everything is read from the bytes in memory, never from a temp copy: a
//! leftover temp file would be an unencrypted copy of a sensitive document
//! outside the user's control.

use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::path::Path;

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct ParseResult {
    pub text: String,
    pub word_count: usize,
    pub filename: String,
    pub file_type: String,
    /// Only set for paginated formats (PDF today). None for docx/xlsx/csv/
    /// html/plain text, which have no real notion of a "page".
    pub page_count: Option<usize>,
    /// Per-page text, PDF only, index 0 = page 1. Lets chunking respect
    /// page boundaries so search results can cite a real page number.
    pub pages: Option<Vec<String>>,
}

/// The error for a file that can't be read, whatever the reason inside:
/// the app shows its own message for it, in the user's language.
const UNREADABLE: &str = "unreadable_file";
/// The same for an image whose text couldn't be read: it has no password
/// and is rarely damaged, so the app says so differently.
const UNREADABLE_IMAGE: &str = "unreadable_image";
/// A file type Efitra doesn't read.
const UNSUPPORTED: &str = "unsupported_file";
/// A file bigger than MAX_FILE_BYTES.
const TOO_LARGE: &str = "file_too_large";
/// Files are read into memory whole: past this, refused rather than risk
/// running out of memory (a long scanned book is a few hundred MB).
const MAX_FILE_BYTES: u64 = 1 << 30;
/// The most text unpacked from a Word file: a tiny file can unpack to
/// gigabytes on purpose (a "zip bomb").
const MAX_DOCX_XML_BYTES: u64 = 256 << 20;
/// The most an .xlsx/.xlsm/.ods may unpack to, all parts together. The
/// spreadsheet reader holds every sheet in memory several times over.
const MAX_SPREADSHEET_UNPACKED: u64 = 512 << 20;

/// False for a zipped spreadsheet (.xlsx, .xlsm, .ods) that says it
/// unpacks to more than MAX_SPREADSHEET_UNPACKED: a zip bomb, or simply too
/// big to read safely. Files that aren't zips (.xls, .csv) pass: they are
/// read as they are, within MAX_FILE_BYTES.
pub(crate) fn spreadsheet_size_ok(data: &[u8]) -> bool {
    unpacks_within(data, MAX_SPREADSHEET_UNPACKED)
}

/// The most cells the spreadsheet reader may lay out, all sheets together
/// (about 20 bytes each, before any text). It makes a full grid from the
/// first filled cell to the last, so two cells far apart ("A1" and
/// "XFD1048576") would ask for billions of cells from a tiny file.
const MAX_SPREADSHEET_CELLS: u64 = 20_000_000;

/// A spreadsheet opened for reading, once it's known to fit in memory:
/// `Err(TOO_LARGE)` if it unpacks to too much or its grids would be too
/// big, `Err(UNREADABLE)` if it isn't a spreadsheet.
pub(crate) fn open_spreadsheet(data: &[u8]) -> Result<calamine::Sheets<Cursor<Vec<u8>>>, &'static str> {
    use calamine::{Reader, Sheets};
    if !spreadsheet_size_ok(data) {
        return Err(TOO_LARGE);
    }
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(data.to_vec())).map_err(|_| UNREADABLE)?;
    let cells = match &mut book {
        Sheets::Xlsx(x) => {
            let mut total = 0u64;
            for name in x.sheet_names() {
                let Ok(mut cells) = x.worksheet_cells_reader(&name) else { continue };
                total = total.saturating_add(grid_size(std::iter::from_fn(|| cells.next_cell().ok().flatten())));
            }
            total
        }
        Sheets::Xlsb(x) => {
            let mut total = 0u64;
            for name in x.sheet_names() {
                let Ok(mut cells) = x.worksheet_cells_reader(&name) else { continue };
                total = total.saturating_add(grid_size(std::iter::from_fn(|| cells.next_cell().ok().flatten())));
            }
            total
        }
        Sheets::Ods(_) => ods_grid_size(data),
        // The format itself stops at 65,536 rows and 256 columns a sheet.
        Sheets::Xls(_) => 0,
    };
    if cells > MAX_SPREADSHEET_CELLS {
        return Err(TOO_LARGE);
    }
    Ok(book)
}

/// The cells of the grid the reader would make from these cells: from the
/// first filled row and column to the last.
fn grid_size<'a>(cells: impl Iterator<Item = calamine::Cell<calamine::DataRef<'a>>>) -> u64 {
    use calamine::DataType;
    let (mut r0, mut c0, mut r1, mut c1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for cell in cells {
        if cell.get_value().is_empty() {
            continue;
        }
        let (r, c) = cell.get_position();
        (r0, c0, r1, c1) = (r0.min(r), c0.min(c), r1.max(r), c1.max(c));
    }
    if r0 == u32::MAX {
        return 0;
    }
    (r1 - r0 + 1) as u64 * (c1 - c0 + 1) as u64
}

/// The same for an .ods file, from its XML: rows and cells can say they
/// repeat ("number-rows-repeated"), so a few bytes can stand for millions
/// of filled cells. Counted up to the last filled cell, as the reader does.
fn ods_grid_size(data: &[u8]) -> u64 {
    use quick_xml::events::Event;
    use std::io::Read;
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(data)) else { return 0 };
    let mut xml = Vec::new();
    match zip.by_name("content.xml") {
        Ok(mut f) => {
            if f.read_to_end(&mut xml).is_err() {
                return 0;
            }
        }
        Err(_) => return 0,
    }
    let repeats = |e: &quick_xml::events::BytesStart, name: &str| -> u64 {
        e.attributes()
            .flatten()
            .find(|a| a.key.as_ref() == name)
            .and_then(|a| a.value.parse::<u64>().ok())
            .unwrap_or(1)
            .max(1)
    };
    let mut reader = quick_xml::Reader::from_reader(xml.as_slice());
    let mut buf = Vec::new();
    let (mut total, mut rows, mut cols) = (0u64, 0u64, 0u64);
    // Within the current sheet and row.
    let (mut row_at, mut row_repeats, mut col_at, mut row_last_col) = (0u64, 1u64, 0u64, 0u64);
    loop {
        let (event, empty) = match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => (e.into_owned(), false),
            Ok(Event::Empty(e)) => (e.into_owned(), true),
            Ok(Event::End(e)) => {
                match e.name().as_ref() {
                    "table:table-row" => {
                        if row_last_col > 0 {
                            rows = row_at + row_repeats;
                            cols = cols.max(row_last_col);
                        }
                        row_at = row_at.saturating_add(row_repeats);
                    }
                    "table:table" => {
                        total = total.saturating_add(rows.saturating_mul(cols));
                        (rows, cols, row_at) = (0, 0, 0);
                    }
                    _ => {}
                }
                buf.clear();
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {
                buf.clear();
                continue;
            }
        };
        match event.name().as_ref() {
            "table:table-row" => {
                (row_repeats, col_at, row_last_col) = (repeats(&event, "table:number-rows-repeated"), 0, 0);
                if empty {
                    row_at = row_at.saturating_add(row_repeats);
                }
            }
            "table:table-cell" | "table:covered-table-cell" => {
                col_at = col_at.saturating_add(repeats(&event, "table:number-columns-repeated"));
                // A value, or content inside: filled.
                let filled = !empty || event.attributes().flatten().any(|a| a.key.as_ref() == "office:value-type");
                if filled {
                    row_last_col = col_at;
                }
            }
            _ => {}
        }
        buf.clear();
        if total > MAX_SPREADSHEET_CELLS {
            break;
        }
    }
    total
}

fn unpacks_within(data: &[u8], limit: u64) -> bool {
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(data)) else { return true };
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index_raw(i) else { return false };
        total = total.saturating_add(entry.size());
        if total > limit {
            return false;
        }
    }
    true
}
/// The PDF library or the OCR models aren't installed: Efitra's own files
/// are missing, not something wrong with the user's file.
const READER_MISSING: &str = "reader_missing";

/// The document's text.
#[cfg(test)]
pub fn parse_file(path: &str) -> Result<ParseResult, String> {
    parse_file_with(path, &|_, _| {})
}

/// Same, calling `scanned_page(n, of)` before reading the text of each
/// scanned PDF page (seconds a page), so the app can show how far it is.
pub fn parse_file_with(path: &str, scanned_page: &dyn Fn(usize, usize)) -> Result<ParseResult, String> {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "pdf" {
        return pdf(path, scanned_page);
    }
    let reader: fn(&[u8]) -> Result<String, String> = match ext.as_str() {
        "xlsx" | "xlsm" | "xls" | "ods" => spreadsheet,
        "csv" => csv,
        "docx" => docx,
        "html" | "htm" => html,
        "txt" | "md" | "json" | "log" | "xml" => |data| Ok(decode_text(data)),
        "png" | "jpg" | "jpeg" | "tiff" | "tif" | "bmp" => {
            if !super::ocr::available() {
                eprintln!("[parse] OCR models missing");
                return Err(READER_MISSING.to_string());
            }
            |data| {
                super::ocr::image_text(data).map_err(|e| {
                    eprintln!("[parse] image OCR failed: {e}");
                    UNREADABLE_IMAGE.to_string()
                })
            }
        }
        _ => return Err(UNSUPPORTED.to_string()),
    };
    read_capped(path)
        .and_then(|data| reader(&data))
        .map(|text| result(path, &ext, text, None))
}

/// The file's bytes, if it isn't bigger than MAX_FILE_BYTES.
fn read_capped(path: &str) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|_| UNREADABLE.to_string())?.len();
    if size > MAX_FILE_BYTES {
        return Err(TOO_LARGE.to_string());
    }
    std::fs::read(path).map_err(|_| UNREADABLE.to_string())
}

fn result(path: &str, ext: &str, text: String, pages: Option<Vec<String>>) -> ParseResult {
    ParseResult {
        word_count: text.split_whitespace().count(),
        text,
        filename: Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        file_type: format!(".{}", ext),
        page_count: pages.as_ref().map(|p| p.len()),
        pages,
    }
}

/// A PDF's pages; a page with no text layer is read with OCR.
fn pdf(path: &str, scanned_page: &dyn Fn(usize, usize)) -> Result<ParseResult, String> {
    use super::pdf_text;
    if let Err(e) = pdf_text::available() {
        eprintln!("[parse] PDF library missing: {}", e);
        return Err(READER_MISSING.to_string());
    }
    let data = read_capped(path)?;
    let mut pages = pdf_text::pages(&data).map_err(|_| UNREADABLE.to_string())?;
    // A page with (almost) no text layer is a scan, and one whose text is
    // garbled can't be used either: read with OCR instead. A real text
    // layer is always cheaper and more accurate, so only then. The OCR
    // models load at the first such page, for this document only.
    let scanned: Vec<usize> = (0..pages.len()).filter(|&i| pdf_text::needs_ocr(&pages[i])).collect();
    if !scanned.is_empty() {
        if !super::ocr::available() {
            eprintln!("[parse] OCR models missing");
            return Err(READER_MISSING.to_string());
        }
        let mut ocr = super::ocr::open().map_err(|e| {
            eprintln!("[parse] OCR models not loaded: {}", e);
            READER_MISSING.to_string()
        })?;
        let mut read = 0;
        pdf_text::render_pages(&data, &scanned, |i, image| {
            read += 1;
            scanned_page(read, scanned.len());
            let text = image.and_then(|img| ocr.pieces(&img)).map(|pieces| super::ocr::text_of(&pieces));
            match text {
                Ok(text) if !text.trim().is_empty() => pages[i] = text,
                // Garbled text is worth nothing: an empty page rather than that.
                Ok(_) => pages[i].clear(),
                Err(e) => {
                    eprintln!("OCR of page {} failed: {}", i + 1, e);
                    pages[i].clear();
                }
            }
        })
        .map_err(|_| UNREADABLE.to_string())?;
    }
    Ok(result(path, "pdf", pages.join("\n"), Some(pages)))
}

/// Text in UTF-8 (with or without a BOM) or UTF-16 with a BOM; anything
/// else is taken as Windows-1252, the usual encoding of older French,
/// Spanish and Swedish files.
pub(crate) fn decode_text(data: &[u8]) -> String {
    if let Some((encoding, bom)) = encoding_rs::Encoding::for_bom(data) {
        return encoding.decode_without_bom_handling(&data[bom..]).0.into_owned();
    }
    match std::str::from_utf8(data) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(data).0.into_owned(),
    }
}

/// Each sheet under "[Sheet: name]", one line per row, cells joined by " | ".
fn spreadsheet(data: &[u8]) -> Result<String, String> {
    use calamine::Reader;
    let mut book = open_spreadsheet(data).map_err(str::to_string)?;
    let mut lines = Vec::new();
    for name in book.sheet_names() {
        let Ok(range) = book.worksheet_range(&name) else { continue };
        lines.push(format!("[Sheet: {}]", name));
        // Columns before the first filled one stay, so a value keeps its place.
        let lead = range.start().map(|(_, col)| col as usize).unwrap_or(0);
        for row in range.rows() {
            let mut cells: Vec<String> = std::iter::repeat_n(String::new(), lead).chain(row.iter().map(cell_text)).collect();
            trim_empty_end(&mut cells);
            if !cells.is_empty() {
                lines.push(cells.join(" | "));
            }
        }
    }
    Ok(lines.join("\n"))
}

fn cell_text(cell: &calamine::Data) -> String {
    use calamine::Data;
    match cell {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        // Whole numbers without ".0" (spreadsheets store most numbers as floats).
        Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
        Data::Float(f) => f.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTime(d) => match d.as_datetime() {
            Some(dt) if d.is_duration() => dt.format("%H:%M:%S").to_string(),
            Some(dt) if dt.time() == chrono::NaiveTime::MIN => dt.format("%Y-%m-%d").to_string(),
            Some(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            None => d.as_f64().to_string(),
        },
        Data::DateTimeIso(s) | Data::DurationIso(s) => s.clone(),
        Data::Error(e) => e.to_string(),
    }
}

/// One line per row, cells joined by " | ". The separator is whichever of
/// `,` `;` or tab the first line uses most: Excel writes `;` in France and
/// Sweden.
fn csv(data: &[u8]) -> Result<String, String> {
    let text = decode_text(data);
    let mut rows = csv_rows(&text, csv_separator(&text));
    rows.iter_mut().for_each(trim_empty_end);
    Ok(rows.iter().map(|row| row.join(" | ")).collect::<Vec<_>>().join("\n"))
}

/// Whichever of `,` `;` or tab the first line uses most.
pub(crate) fn csv_separator(text: &str) -> char {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    [',', ';', '\t'].into_iter().max_by_key(|&c| first.matches(c).count()).unwrap_or(',')
}

/// Drops the empty cells at the end of a row: a sheet's used area runs to
/// its widest row, so most rows end in a string of blanks.
fn trim_empty_end(cells: &mut Vec<String>) {
    while cells.last().is_some_and(|c| c.trim().is_empty()) {
        cells.pop();
    }
}

/// Rows of cells; quoted cells may hold the separator, line breaks and "".
pub(crate) fn csv_rows(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c if c == sep && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// The body's paragraphs, one per line, and its tables, one row per line
/// with cells joined by " | " (a form's labels next to their values).
fn docx(data: &[u8]) -> Result<String, String> {
    use quick_xml::events::Event;
    let mut zip = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| UNREADABLE.to_string())?;
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .map_err(|_| UNREADABLE.to_string())?
        .take(MAX_DOCX_XML_BYTES + 1)
        .read_to_string(&mut xml)
        .map_err(|_| UNREADABLE.to_string())?;
    if xml.len() as u64 > MAX_DOCX_XML_BYTES {
        return Err(TOO_LARGE.to_string());
    }

    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut lines: Vec<String> = Vec::new();
    let mut paragraph = String::new();
    let mut cell: Vec<String> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut in_text = false;
    let mut tables = 0usize;
    // Word keeps a copy of text boxes and shapes for older readers, in
    // mc:Fallback: skipped, or that text would come out twice.
    let mut fallback = 0usize;
    loop {
        let event = reader.read_event().map_err(|_| UNREADABLE.to_string())?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(event, Event::Empty(_));
                match e.local_name().as_ref() {
                    "Fallback" if !empty => fallback += 1,
                    _ if fallback > 0 => {}
                    "t" if !empty => in_text = true,
                    "tab" => paragraph.push('\t'),
                    "br" | "cr" => paragraph.push('\n'),
                    "tbl" if !empty => tables += 1,
                    _ => {}
                }
            }
            Event::End(ref e) => match e.local_name().as_ref() {
                "Fallback" => fallback = fallback.saturating_sub(1),
                _ if fallback > 0 => {}
                "t" => in_text = false,
                "p" => {
                    let text = std::mem::take(&mut paragraph);
                    if !text.trim().is_empty() {
                        if tables > 0 { cell.push(text.trim().to_string()) } else { lines.push(text) }
                    }
                }
                "tc" if tables == 1 => row.push(std::mem::take(&mut cell).join(" ")),
                "tr" if tables == 1 => {
                    let mut cells = std::mem::take(&mut row);
                    trim_empty_end(&mut cells);
                    if !cells.is_empty() {
                        lines.push(cells.join(" | "));
                    }
                }
                "tbl" => tables = tables.saturating_sub(1),
                _ => {}
            },
            Event::Text(ref t) if in_text && fallback == 0 => paragraph.push_str(&t.xml10_content()),
            Event::GeneralRef(ref r) if in_text && fallback == 0 => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    paragraph.push(c);
                } else if let Some(s) = quick_xml::escape::resolve_xml_entity(r) {
                    paragraph.push_str(s);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(lines.join("\n"))
}

/// The page's text, one piece per line, without scripts, styles and the
/// site's menus, header and footer.
fn html(data: &[u8]) -> Result<String, String> {
    let page = scraper::Html::parse_document(&decode_text(data));
    let mut pieces = Vec::new();
    html_text(page.root_element(), &mut pieces);
    Ok(pieces.join("\n"))
}

fn html_text(element: scraper::ElementRef, out: &mut Vec<String>) {
    for child in element.children() {
        if let Some(el) = scraper::ElementRef::wrap(child) {
            if !matches!(el.value().name(), "script" | "style" | "nav" | "footer" | "header" | "noscript" | "template") {
                html_text(el, out);
            }
        } else if let Some(text) = child.value().as_text() {
            let text = text.trim();
            if !text.is_empty() {
                out.push(text.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        format!("{}/tests/fixtures/parse/{}", env!("CARGO_MANIFEST_DIR"), name)
    }

    fn text_of(name: &str) -> String {
        parse_file(&fixture(name)).expect("parsed").text
    }

    #[test]
    fn spreadsheets_in_every_format_read_the_same() {
        // One workbook saved as xlsx, xls and ods (by LibreOffice).
        let xlsx = text_of("budget.xlsx");
        assert!(xlsx.contains("[Sheet: Budget]"), "{}", xlsx);
        assert!(xlsx.contains("Loyer | 920"), "{}", xlsx);
        assert!(xlsx.contains("Assurance | 35.5"), "{}", xlsx);
        assert!(xlsx.contains("2021-05-01"), "{}", xlsx);
        assert!(xlsx.contains("[Sheet: Notes]"), "{}", xlsx);
        assert!(xlsx.contains(" | Compte 8823"), "a value keeps its column: {}", xlsx);
        assert_eq!(text_of("budget.xls"), xlsx);
        assert_eq!(text_of("budget.ods"), xlsx);
    }

    #[test]
    fn a_file_that_is_not_a_spreadsheet_says_so() {
        let err = parse_file(&fixture("not_a_spreadsheet.xls")).unwrap_err();
        assert_eq!(err, UNREADABLE);
    }

    #[test]
    fn csv_finds_its_separator_and_keeps_quoted_cells() {
        assert_eq!(csv(b"Nom;Montant\nDupont;\"1 250,00\"\n").unwrap(), "Nom | Montant\nDupont | 1 250,00");
        assert_eq!(csv(b"a,b\n\"x, y\",\"say \"\"hi\"\"\"\n").unwrap(), "a | b\nx, y | say \"hi\"");
        assert_eq!(csv(b"a\tb\r\n1\t2").unwrap(), "a | b\n1 | 2");
        assert_eq!(csv(b"note\n\"two\nlines\"\n").unwrap(), "note\ntwo\nlines");
        // Blanks at the end of a row go, blanks between cells keep their place.
        assert_eq!(csv(b"a;;b;;\n1;;;\n").unwrap(), "a |  | b\n1");
    }

    #[test]
    fn old_text_files_are_read_as_windows_1252() {
        assert_eq!(decode_text(b"Re\xe7u \xe0 G\xf6teborg"), "Reçu à Göteborg");
        assert_eq!(decode_text("\u{feff}déjà".as_bytes()), "déjà");
        assert_eq!(decode_text(&[0xff, 0xfe, b'h', 0, b'i', 0]), "hi");
    }

    #[test]
    fn spreadsheet_unpacked_size_is_capped() {
        use std::io::Write;
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("xl/worksheets/sheet1.xml", options).unwrap();
            zip.write_all(&vec![b'a'; 4000]).unwrap();
            zip.finish().unwrap();
        }
        let data = buf.into_inner();
        assert!(data.len() < 1000, "compresses well, like a zip bomb");
        assert!(!unpacks_within(&data, 3000));
        assert!(unpacks_within(&data, 5000));
        // Not a zip (.xls, .csv): left to the file size limit.
        assert!(spreadsheet_size_ok(b"a;b\n1;2\n"));
    }

    /// A zip like `fixture`, with `part` replaced by `content`.
    fn zip_with(fixture_name: &str, part: &str, content: &str) -> Vec<u8> {
        use std::io::{Read, Write};
        let data = std::fs::read(fixture(fixture_name)).unwrap();
        let mut zip = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        let mut out = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut out);
            let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            for i in 0..zip.len() {
                let mut f = zip.by_index(i).unwrap();
                let name = f.name().unwrap().to_string();
                let mut bytes = Vec::new();
                f.read_to_end(&mut bytes).unwrap();
                w.start_file(name.as_str(), options).unwrap();
                w.write_all(if name == part { content.as_bytes() } else { &bytes }).unwrap();
            }
            w.finish().unwrap();
        }
        out.into_inner()
    }

    #[test]
    fn spreadsheets_whose_grid_would_be_huge_are_refused() {
        // Two numbers at opposite corners: 17 billion cells from a tiny file.
        let corners = zip_with(
            "budget.xlsx",
            "xl/worksheets/sheet1.xml",
            r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>1</v></c></row><row r="1048576"><c r="XFD1048576"><v>2</v></c></row></sheetData></worksheet>"#,
        );
        assert_eq!(open_spreadsheet(&corners).err(), Some(TOO_LARGE));
        // A row of 100 numbers said to repeat a million times.
        let repeated = zip_with(
            "budget.ods",
            "content.xml",
            r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"><office:body><office:spreadsheet><table:table table:name="S"><table:table-row table:number-rows-repeated="1000000"><table:table-cell table:number-columns-repeated="100" office:value-type="float" office:value="1"/></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#,
        );
        assert!(ods_grid_size(&repeated) >= 100_000_000);
        assert_eq!(open_spreadsheet(&repeated).err(), Some(TOO_LARGE));
        // Ordinary files still open, empty repeated rows at the end included.
        for name in ["budget.xlsx", "budget.ods", "budget.xls"] {
            assert!(open_spreadsheet(&std::fs::read(fixture(name)).unwrap()).is_ok(), "{name}");
        }
        assert!(ods_grid_size(&std::fs::read(fixture("budget.ods")).unwrap()) < 100);
    }

    #[test]
    fn docx_reads_paragraphs_and_tables() {
        let text = text_of("letter.docx");
        assert!(text.contains("Dear Ms Lindqvist,"), "{}", text);
        assert!(text.contains("Tom & Jerry"), "entities: {}", text);
        assert!(text.contains("Deposit | 14 500 kr"), "table row: {}", text);
        assert!(!text.contains("Deposit\n"), "{}", text);
    }

    #[test]
    fn html_drops_scripts_and_menus() {
        let page = b"<html><head><title>Bill</title><style>p{}</style></head><body>\
            <header>Site menu</header><nav>Home</nav><h1>Invoice 1047</h1>\
            <p>Total: <b>250,00 &euro;</b></p><script>track()</script><footer>(c) Shop</footer></body></html>";
        assert_eq!(html(page).unwrap(), "Bill\nInvoice 1047\nTotal:\n250,00 €");
    }

    #[test]
    fn other_files_are_not_read() {
        assert_eq!(parse_file("archive.zip").unwrap_err(), UNSUPPORTED);
    }
}

#[cfg(test)]
mod timing {
    /// PARSE_FILE's reading time and size (no text printed).
    #[test]
    #[ignore]
    fn time_parse_file() {
        let path = std::env::var("PARSE_FILE").expect("PARSE_FILE");
        let start = std::time::Instant::now();
        let r = super::parse_file(&path).expect("parsed");
        eprintln!("{} pages, {} words, {:.1} s", r.page_count.unwrap_or(0), r.word_count, start.elapsed().as_secs_f32());
    }

    /// A PDF whose text layer is garbled (GARBLED_PDF, a Steam receipt; not
    /// in the repo, it's personal) is read with OCR.
    #[test]
    #[ignore]
    fn garbled_pdf_is_read_with_ocr() {
        let path = std::env::var("GARBLED_PDF").expect("GARBLED_PDF");
        let r = super::parse_file(&path).expect("parsed");
        let text = r.text.to_uppercase();
        assert!(text.contains("THANK YOU FOR YOUR PURCHASE"), "{}", r.text);
        assert!(text.contains("24,88"), "{}", r.text);
    }
}
