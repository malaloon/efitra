//! PDF text with PDFium (Google's PDF library, BSD/Apache licensed), laid
//! out like the Python sidecar did with pdfminer: characters become lines
//! and lines become blocks by pdfminer's rules, then long blocks stay
//! paragraphs while short pieces (labels, amounts, form fields, table
//! cells) are regrouped into rows, so a value stays next to its label.

use pdfium_render::prelude::*;
use std::path::PathBuf;
use std::sync::OnceLock;

/// pdfminer's layout settings (its defaults, which the sidecar used).
const CHAR_MARGIN: f32 = 2.0;
const LINE_OVERLAP: f32 = 0.5;
const LINE_MARGIN: f32 = 0.5;
const WORD_MARGIN: f32 = 0.1;

/// A page with less text than this has no real text layer (a scan).
pub const MIN_PAGE_CHARS: usize = 10;
/// Past this share of symbols (not letters, digits or spaces), a page's
/// text layer is garbled: its font doesn't say which letters its shapes
/// are, so the text reads `!"#$%&'()*+` while the page looks fine. Measured:
/// such a page (a Steam receipt) 57 %, real text 6 %, bank statement and
/// receipt lines under 15 %.
const MAX_SYMBOL_SHARE: f32 = 0.3;

/// Whether a page's text is too little (a scan) or garbled to be used:
/// then the page is read with OCR instead.
pub fn needs_ocr(text: &str) -> bool {
    let (mut total, mut symbols) = (0usize, 0usize);
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        total += 1;
        if !c.is_alphanumeric() {
            symbols += 1;
        }
    }
    total < MIN_PAGE_CHARS || symbols as f32 > total as f32 * MAX_SYMBOL_SHARE
}

/// The folder holding the PDFium library: EFITRA_PDFIUM_DIR if set (development and
/// tests only); in a
/// development build, the folder set at build time in `.cargo/config.toml`;
/// else `pdfium` next to Efitra's executable.
fn library_dir() -> Option<PathBuf> {
    // Development and tests only: the shipped app never takes its files
    // from a folder named in the environment.
    #[cfg(any(debug_assertions, test))]
    if let Some(dir) = std::env::var_os("EFITRA_PDFIUM_DIR").filter(|d| !d.is_empty()) {
        return Some(dir.into());
    }
    #[cfg(debug_assertions)]
    if let Some(dir) = option_env!("EFITRA_DEV_PDFIUM_DIR") {
        return Some(dir.into());
    }
    Some(super::location::install_dir()?.join("pdfium"))
}

/// PDFium, loaded once for the whole run.
fn pdfium() -> Result<&'static Pdfium, String> {
    static PDFIUM: OnceLock<Result<Pdfium, String>> = OnceLock::new();
    PDFIUM
        .get_or_init(|| {
            let dir = library_dir().ok_or("No folder for the PDF library")?;
            super::integrity::check_pdfium(&dir)?;
            let bindings = Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&dir))
                .map_err(|e| format!("PDF library not loaded: {}", e))?;
            Ok(Pdfium::new(bindings))
        })
        .as_ref()
        .map_err(|e| e.clone())
}

/// Whether the PDF library could be loaded.
pub fn available() -> Result<(), String> {
    pdfium().map(|_| ())
}

/// A box in PDF units; y grows upward.
#[derive(Clone, Copy, Debug)]
struct Rect {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Rect {
    fn width(&self) -> f32 {
        self.x1 - self.x0
    }
    fn height(&self) -> f32 {
        self.y1 - self.y0
    }
    fn union(&self, o: &Rect) -> Rect {
        Rect { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
    fn voverlap(&self, o: &Rect) -> f32 {
        (self.y1.min(o.y1) - self.y0.max(o.y0)).max(0.0)
    }
    fn hdistance(&self, o: &Rect) -> f32 {
        if self.x1 < o.x0 {
            o.x0 - self.x1
        } else if o.x1 < self.x0 {
            self.x0 - o.x1
        } else {
            0.0
        }
    }
}

#[derive(Clone, Debug)]
struct Line {
    text: String,
    rect: Rect,
}

/// How many pages a PDF has, without reading them.
pub fn page_count(data: &[u8]) -> Result<usize, String> {
    let document = pdfium()?.load_pdf_from_byte_slice(data, None).map_err(|e| e.to_string())?;
    Ok(document.pages().len() as usize)
}

/// Each page's text, in order. Err for a file PDFium can't open
/// (damaged, or locked with a password).
pub fn pages(data: &[u8]) -> Result<Vec<String>, String> {
    let pdfium = pdfium()?;
    let document = pdfium.load_pdf_from_byte_slice(data, None).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for page in document.pages().iter() {
        let width = page.width().value;
        let text = page.text().map_err(|e| e.to_string())?;
        let mut chars = Vec::new();
        for c in text.chars().iter() {
            // PDFium's own spaces and line breaks are left out: like
            // pdfminer, spaces come from the gaps between letters.
            if c.is_generated().unwrap_or(false) {
                continue;
            }
            let Some(ch) = c.unicode_char() else { continue };
            // PDFium reports a hyphen at the end of a line as 0x02.
            let ch = if ch == '\u{2}' { '-' } else { ch };
            if ch.is_whitespace() || ch.is_control() {
                continue;
            }
            let Ok(b) = c.loose_bounds() else { continue };
            let rect = Rect { x0: b.left().value, y0: b.bottom().value, x1: b.right().value, y1: b.top().value };
            if rect.width() <= 0.0 || rect.height() <= 0.0 {
                continue;
            }
            chars.push((ch, rect));
        }
        out.push(page_text(&chars, width));
    }
    Ok(out)
}

/// The widest and tallest a page is drawn for OCR, in pixels.
const MAX_RENDER_PIXELS: i32 = 8000;

/// The pages at `indices` (0-based), one after the other, as images at
/// 200 DPI for OCR: enough for small print without slowing down a long
/// document (the sidecar's setting). The PDF is opened once for all of
/// them, not once per page. Err only if the file can't be opened; a page
/// that can't be drawn goes to `each` as its own Err.
pub fn render_pages(data: &[u8], indices: &[usize], mut each: impl FnMut(usize, Result<image::RgbImage, String>)) -> Result<(), String> {
    let pdfium = pdfium()?;
    let document = pdfium.load_pdf_from_byte_slice(data, None).map_err(|e| e.to_string())?;
    for &index in indices {
        each(index, render(&document, index));
    }
    Ok(())
}

fn render(document: &PdfDocument, index: usize) -> Result<image::RgbImage, String> {
    let page = document.pages().get(index as PdfPageIndex).map_err(|e| e.to_string())?;
    let bitmap = page
        .render_with_config(
            &PdfRenderConfig::new()
                .scale_page_by_factor(200.0 / 72.0)
                // A page can claim any size: a poster-sized one is drawn
                // smaller rather than as an image of gigabytes. A3 at 200
                // DPI is about 2300 x 3300.
                .set_maximum_width(MAX_RENDER_PIXELS)
                .set_maximum_height(MAX_RENDER_PIXELS),
        )
        .map_err(|e| e.to_string())?;
    let (w, h) = (bitmap.width() as u32, bitmap.height() as u32);
    let rgba = bitmap.as_rgba_bytes();
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    image::RgbImage::from_raw(w, h, rgb).ok_or_else(|| "Page image of the wrong size".to_string())
}

/// Characters, in the order the page draws them, into lines: one goes
/// on the current line when it's level with the last one and close to it
/// (pdfminer's rule), with a space where the gap is wider than a letter's
/// spacing.
fn lines(chars: &[(char, Rect)]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut last: Option<Rect> = None;
    for &(ch, rect) in chars {
        let same = last.is_some_and(|p| {
            p.voverlap(&rect) > LINE_OVERLAP * p.height().min(rect.height())
                && p.hdistance(&rect) < CHAR_MARGIN * p.width().max(rect.width())
                // Going back left starts a new line (the next line of a paragraph).
                && rect.x0 >= p.x0
        });
        match (same, lines.last_mut(), last) {
            (true, Some(line), Some(p)) => {
                if rect.x0 - p.x1 > WORD_MARGIN * p.width().max(p.height()) {
                    line.text.push(' ');
                }
                line.text.push(ch);
                line.rect = line.rect.union(&rect);
            }
            _ => lines.push(Line { text: ch.to_string(), rect }),
        }
        last = Some(rect);
    }
    lines
}

/// Lines into blocks, by pdfminer's rule: two lines go together when one
/// is within half a line's height above or below the other, they're about
/// the same height, and they line up on the left, the right or the middle.
/// Blocks keep the order of their first line.
fn blocks(lines: &[Line]) -> Vec<Vec<usize>> {
    let n = lines.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut Vec<usize>, i: usize) -> usize {
        let mut r = i;
        while p[r] != r {
            r = p[r];
        }
        let mut i = i;
        while p[i] != r {
            let next = p[i];
            p[i] = r;
            i = next;
        }
        r
    }
    for i in 0..n {
        let a = lines[i].rect;
        let d = LINE_MARGIN * a.height();
        for j in (i + 1)..n {
            let b = lines[j].rect;
            let near = b.x1 >= a.x0 && b.x0 <= a.x1 && b.y1 >= a.y0 - d && b.y0 <= a.y1 + d;
            let same_height = (a.height() - b.height()).abs() <= d;
            let aligned = (a.x0 - b.x0).abs() <= d
                || (a.x1 - b.x1).abs() <= d
                || ((a.x0 + a.x1) / 2.0 - (b.x0 + b.x1) / 2.0).abs() <= d;
            if near && same_height && aligned {
                let (ra, rb) = (find(&mut parent, i), find(&mut parent, j));
                if ra != rb {
                    parent[rb.max(ra)] = rb.min(ra);
                }
            }
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut index_of = std::collections::HashMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        let g = *index_of.entry(root).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[g].push(i);
    }
    // Within a block, top to bottom.
    for g in &mut groups {
        g.sort_by(|&a, &b| lines[b].rect.y1.total_cmp(&lines[a].rect.y1));
    }
    groups
}

/// Two pieces are on one row when they overlap vertically by more than
/// half the shorter one's height.
fn same_row(top_a: f32, bottom_a: f32, top_b: f32, bottom_b: f32) -> bool {
    let overlap = bottom_a.min(bottom_b) - top_a.max(top_b);
    overlap > 0.5 * (bottom_a - top_a).min(bottom_b - top_b)
}

/// Pieces on one row, left to right: close pieces are one phrase split
/// up; a wide gap is a separate column (label and value), kept visible as
/// a few spaces.
pub fn join_row(parts: &[(f32, f32, &str)]) -> String {
    let mut line = parts[0].2.to_string();
    for w in parts.windows(2) {
        let (prev, cur) = (w[0], w[1]);
        let char_w = (prev.1 - prev.0) / prev.2.chars().count().max(1) as f32;
        line += if cur.0 - prev.1 < 1.5 * char_w { " " } else { "    " };
        line += cur.2;
    }
    line
}

enum Item {
    Para(String),
    Frag(Line),
}

/// One page as text, the sidecar's way: paragraphs keep their order;
/// short lines are regrouped into rows by height, and the rows between
/// two paragraphs go top to bottom.
fn page_text(chars: &[(char, Rect)], page_width: f32) -> String {
    let lines = lines(chars);
    let mut items: Vec<Item> = Vec::new();
    for block in blocks(&lines) {
        let block: Vec<&Line> = block.iter().map(|&i| &lines[i]).filter(|l| !l.text.trim().is_empty()).collect();
        if block.is_empty() {
            continue;
        }
        // Sideways text (a rotated title) comes out one letter per line:
        // put the word back together and keep it out of the rows.
        if block.len() >= 2 && block.iter().all(|l| l.text.trim().chars().count() <= 1) {
            items.push(Item::Para(block.iter().map(|l| l.text.trim()).collect::<String>() + "\n"));
            continue;
        }
        let avg_chars = block.iter().map(|l| l.text.trim().chars().count()).sum::<usize>() as f32 / block.len() as f32;
        let rect = block.iter().skip(1).fold(block[0].rect, |r, l| r.union(&l.rect));
        if (block.len() >= 2 && avg_chars >= 40.0) || rect.width() > 0.6 * page_width.max(1.0) {
            items.push(Item::Para(block.iter().map(|l| format!("{}\n", l.text)).collect()));
        } else {
            items.extend(block.into_iter().map(|l| Item::Frag(l.clone())));
        }
    }

    // [first item index, bottom, top, lines]
    let mut rows: Vec<(usize, f32, f32, Vec<Line>)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let Item::Frag(l) = item else { continue };
        match rows.iter_mut().find(|r| same_row(r.1, r.2, l.rect.y0, l.rect.y1)) {
            Some(r) => {
                r.1 = r.1.min(l.rect.y0);
                r.2 = r.2.max(l.rect.y1);
                r.3.push(l.clone());
            }
            None => rows.push((idx, l.rect.y0, l.rect.y1, vec![l.clone()])),
        }
    }

    let mut out = String::new();
    let mut run: Vec<&(usize, f32, f32, Vec<Line>)> = Vec::new();
    let flush = |run: &mut Vec<&(usize, f32, f32, Vec<Line>)>, out: &mut String| {
        run.sort_by(|a, b| b.2.total_cmp(&a.2));
        for r in run.drain(..) {
            let mut parts: Vec<&Line> = r.3.iter().collect();
            parts.sort_by(|a, b| a.rect.x0.total_cmp(&b.rect.x0));
            let parts: Vec<(f32, f32, &str)> = parts.iter().map(|l| (l.rect.x0, l.rect.x1, l.text.trim())).collect();
            out.push_str(&join_row(&parts));
            out.push('\n');
        }
    };
    for (idx, item) in items.iter().enumerate() {
        match item {
            Item::Para(text) => {
                flush(&mut run, &mut out);
                out.push_str(text);
            }
            Item::Frag(_) => {
                if let Some(r) = rows.iter().find(|r| r.0 == idx) {
                    run.push(r);
                }
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// For each PDF in PDF_LIST (separated by ";"): pages, pages sent to
    /// OCR, and the highest symbol share of a page kept. Prints no text.
    #[test]
    #[ignore]
    fn ocr_choice_on_pdfs() {
        let list = std::env::var("PDF_LIST").expect("PDF_LIST");
        for path in list.split(';').filter(|p| !p.is_empty()) {
            let Ok(data) = std::fs::read(path) else { continue };
            let Ok(pages) = pages(&data) else {
                eprintln!("unreadable  {path}");
                continue;
            };
            let share = |t: &str| {
                let s: Vec<char> = t.chars().filter(|c| !c.is_whitespace()).collect();
                if s.is_empty() { 0.0 } else { s.iter().filter(|c| !c.is_alphanumeric()).count() as f32 / s.len() as f32 }
            };
            let ocr = pages.iter().filter(|p| needs_ocr(p)).count();
            let garbled = pages.iter().filter(|p| needs_ocr(p) && p.trim().chars().count() >= MIN_PAGE_CHARS).count();
            let kept_max = pages.iter().filter(|p| !needs_ocr(p)).map(|p| share(p)).fold(0.0f32, f32::max);
            eprintln!("{:>3} pages  ocr {:>3} (garbled {:>3})  max kept {:.2}  {}", pages.len(), ocr, garbled, kept_max, path.rsplit(['/', '\\']).next().unwrap_or(path));
        }
    }

    #[test]
    fn garbled_or_missing_text_goes_to_ocr() {
        // A font without its letter map (the start of a Steam receipt).
        assert!(needs_ocr("!\"#
!\"#\"!\"#$#%
&'()*+,-.'/0)*1+.'2*34(('3('
89---:-9--8--8-
==!\"#>\""));
        assert!(needs_ocr("  12  "));
        // Real text, numbers and punctuation included, keeps its text layer.
        assert!(!needs_ocr("THANK YOU FOR YOUR PURCHASE! Total 24,88€ Confirmation code 2885100650068957045"));
        assert!(!needs_ocr("2025-03-14  Kortköp ICA Lund  -1 234,56  18 765,43
2025-03-15  Överföring  -5 000,00  13 765,43"));
        assert!(!needs_ocr("Faktura nr. 2024-118 / Moms 25 %: 1 250,00 kr (inkl. moms)"));
    }

    /// Letters 6 units wide, 10 high, on the baseline `y`, from `x`.
    fn word(text: &str, x: f32, y: f32) -> Vec<(char, Rect)> {
        text.chars()
            .enumerate()
            .filter(|(_, c)| *c != ' ')
            .map(|(i, c)| (c, Rect { x0: x + 6.0 * i as f32, y0: y, x1: x + 6.0 * i as f32 + 5.5, y1: y + 10.0 }))
            .collect()
    }

    #[test]
    fn a_label_and_its_value_stay_on_one_row() {
        // A form: labels in one column, amounts in another, drawn column
        // by column (as many PDFs do).
        let mut chars = Vec::new();
        chars.extend(word("Dime", 50.0, 700.0));
        chars.extend(word("Offrande", 50.0, 680.0));
        chars.extend(word("120,00", 300.0, 700.0));
        chars.extend(word("5,00", 300.0, 680.0));
        assert_eq!(page_text(&chars, 600.0), "Dime    120,00\nOffrande    5,00\n");
    }

    #[test]
    fn words_get_spaces_from_their_gaps() {
        let chars = word("Hello world", 50.0, 700.0);
        assert_eq!(page_text(&chars, 600.0), "Hello world\n");
    }

    #[test]
    fn a_wide_paragraph_keeps_its_lines() {
        let long = "This lease starts on the first of March and runs for one year";
        let mut chars = word(long, 20.0, 700.0);
        chars.extend(word("and the rent is due on the first day of each month.", 20.0, 688.0));
        assert_eq!(
            page_text(&chars, 500.0),
            format!("{}\nand the rent is due on the first day of each month.\n", long)
        );
    }

    #[test]
    fn sideways_letters_become_one_word() {
        let chars: Vec<_> = "TITLE".chars().enumerate().map(|(i, c)| {
            (c, Rect { x0: 20.0, y0: 700.0 - 11.0 * i as f32, x1: 26.0, y1: 710.0 - 11.0 * i as f32 })
        }).collect();
        assert_eq!(page_text(&chars, 600.0), "TITLE\n");
    }

    #[test]
    fn join_row_matches_the_sidecar() {
        assert_eq!(join_row(&[(0.0, 30.0, "Total"), (34.0, 60.0, "due")]), "Total due");
        assert_eq!(join_row(&[(0.0, 30.0, "Total"), (200.0, 230.0, "456,00")]), "Total    456,00");
    }
}
