//! Regression suite for redaction, ported from the earlier Python version.
//!
//! The cases are adversarial on purpose (real phrasing, not textbook
//! examples). A case failing here means personal data would reach the cloud
//! in Private mode, so don't loosen an assertion to make it pass: fix the
//! rule, or mark it ignored with the reason if it's a known, accepted gap.
//!
//! Tests marked `#[ignore]` need PII-Tracer: run them with
//!   cargo test --release --lib redaction::suite -- --include-ignored
//! with PII-Tracer in the models folder's `pii-tracer` (EFITRA_MODELS_DIR
//! sets the models folder), or PII_TRACER_MODEL and PII_TRACER_TOKENIZER set.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use super::rules::{combine, find_with_rules, resolve_overlaps, Found};
use crate::engine::pii_tracer::PiiTracer;

fn model() -> &'static Mutex<PiiTracer> {
    static MODEL: OnceLock<Mutex<PiiTracer>> = OnceLock::new();
    MODEL.get_or_init(|| {
        let dir = crate::engine::models::gguf_dir().expect("models folder").join("pii-tracer");
        let var = |k: &str, file: &str| std::env::var_os(k).map(PathBuf::from).unwrap_or_else(|| dir.join(file));
        let model = var("PII_TRACER_MODEL", "pii_tracer.onnx");
        let tokenizer = var("PII_TRACER_TOKENIZER", "tokenizer.json");
        Mutex::new(PiiTracer::load(&model, &tokenizer).expect("PII-Tracer model"))
    })
}

/// What `/redact` hides, with both detectors.
fn redact(text: &str) -> Vec<Found> {
    let spans = model().lock().unwrap().detect(text).expect("PII-Tracer");
    let tracer: Vec<(usize, usize, &str, f64)> = spans.iter().map(|s| (s.start, s.end, s.label, s.score as f64)).collect();
    combine(text, find_with_rules(text).unwrap(), &tracer)
}

/// The text as sent, finds replaced by placeholders.
fn redacted(text: &str, finds: &[Found]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    for f in finds {
        out.extend(&chars[at..f.start]);
        out.push_str(&format!("[{}]", f.entity_type));
        at = f.end;
    }
    out.extend(&chars[at..]);
    out
}

/// Character range of `needle` in `text`.
fn char_range(text: &str, needle: &str) -> (usize, usize) {
    let byte = text.find(needle).unwrap_or_else(|| panic!("{needle:?} not in {text:?}"));
    let start = text[..byte].chars().count();
    (start, start + needle.chars().count())
}

// ── What must never reach the cloud ──

/// (input text, substrings that must not survive redaction)
const MUST_REDACT: &[(&str, &[&str])] = &[
    (
        "Hi, my name is John Smith and my email is john.smith@gmail.com, call me at 555-123-4567.",
        &["John Smith", "john.smith@gmail.com", "555-123-4567"],
    ),
    ("I've been on Lexapro 10mg for my anxiety, my last A1C was 6.2 mg/dL, and my BP was 130/85.", &["130/85"]),
    (
        "I owe about 3,400 bucks on my Amex ending 4471, IBAN FR7630006000011234567890189, transferred €2,500 yesterday.",
        &["4471", "FR7630006000011234567890189"],
    ),
    (
        "just so you remember, the wifi password is: Summer2024!Home and my email password is hunter22",
        &["Summer2024!Home", "hunter22"],
    ),
    ("the password for the wifi is Summer2024", &["Summer2024"]),
    ("Le mot de passe : Soleil2024, et le code est 8812.", &["Soleil2024", "8812"]),
    ("Das Passwort lautet: Sonne2024", &["Sonne2024"]),
    ("swing by 221B Baker Street around 6pm, the code for the gate is 4471", &["221B Baker Street"]),
    ("last 4 of my SSN are 4471, DOB is 03/14/1990", &["03/14/1990", "1990"]),
    (
        "Je m'appelle Marie Dupont, j'ai 34 ans, mon numéro est le 06 12 34 56 78, ma mère s'appelle Jeanne.",
        &["Marie Dupont", "06 12 34 56 78", "Jeanne"],
    ),
    ("or write to john[at]smith[dot]com", &["john[at]smith[dot]com"]),
    ("reach me at smith at gmail dot com", &["smith at gmail dot com"]),
    ("he still has access to our joint account ending in 8823 at Chase.", &["8823"]),
    (
        "So basically last Tuesday I was talking to my therapist about my divorce from Rebecca, \
         and she mentioned that my ex-husband David still lives at our old place with our \
         daughter Emily who just turned 9.",
        &["Rebecca", "David", "Emily"],
    ),
    (
        "J'habite 12 rue de la Paix, et mon bureau est calle de Alcalá 45.",
        &["12 rue de la Paix", "calle de Alcalá 45"],
    ),
    // Companies by legal-form ending, and big banks/card brands by name
    // (decision of 2026-11-03, when spaCy's name finder went).
    (
        "I work for Halvorsen Dynamics Inc and rent from Northgate Property Holdings LLC; \
         my savings are at Riverbend Federal Credit Union.",
        &["Halvorsen Dynamics Inc", "Northgate Property Holdings LLC", "Riverbend Federal Credit Union"],
    ),
    (
        "Je travaille chez Ateliers Vernier SAS et ma mutuelle est Mutuelle Harmonie. Mi cuenta está en Banco Sabadell.",
        &["Ateliers Vernier SAS", "Mutuelle Harmonie", "Banco Sabadell"],
    ),
    (
        "My Amex is maxed out, so I moved money from Chase to my Swedbank account and paid with Visa.",
        &["Amex", "Chase", "Swedbank", "Visa"],
    ),
];

#[test]
#[ignore]
fn must_redact() {
    let mut failures = Vec::new();
    for (text, secrets) in MUST_REDACT {
        let out = redacted(text, &redact(text));
        let leaked: Vec<_> = secrets.iter().filter(|s| out.contains(*s)).collect();
        if !leaked.is_empty() {
            failures.push(format!("leaked {leaked:?} in: {out}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Missed by Presidio alone on the 2026-10-01 benchmark, caught with
/// PII-Tracer added. Every non-space character must be hidden: a partly
/// hidden number ("+33" left visible) counts as a leak.
const MUST_REDACT_WITH_TRACER: &[(&str, &[&str])] = &[
    (
        "Employee's name: Michael J. Thompson\nEmployer EIN: 12-3456789\nSSN: 123-45-6789",
        &["Michael J. Thompson", "12-3456789", "123-45-6789"],
    ),
    (
        "Mon numéro fiscal est 1234567890123 et mon conseiller s'appelle Bernard Lefèvre.",
        &["1234567890123", "Bernard Lefèvre"],
    ),
    ("Me llamo Lucía Fernández García y mi teléfono es 612 345 678.", &["Lucía Fernández García", "612 345 678"]),
    ("Mitt personnummer är 850314-1234. Ring mig på 070-123 45 67.", &["850314-1234", "070-123 45 67"]),
    ("here's my OpenAI key sk-proj-AbC123xYz789LmNoPqRsTuV, don't share it", &["sk-proj-AbC123xYz789LmNoPqRsTuV"]),
    ("Contacte ma sœur Camille au +33 6 98 76 54 32.", &["+33 6 98 76 54 32"]),
    // Scored 0.71 by PII-Tracer: only hidden since the cut-off went to 0.70.
    ("She was admitted on 3 March with chest pain.", &["3 March"]),
];

#[test]
#[ignore]
fn must_redact_with_tracer() {
    let mut failures = Vec::new();
    for (text, secrets) in MUST_REDACT_WITH_TRACER {
        let finds = redact(text);
        let chars: Vec<char> = text.chars().collect();
        let hidden = |j: usize| finds.iter().any(|f| f.start <= j && j < f.end);
        let leaked: Vec<_> = secrets
            .iter()
            .filter(|s| {
                let (a, b) = char_range(text, s);
                (a..b).any(|j| !chars[j].is_whitespace() && !hidden(j))
            })
            .collect();
        if !leaked.is_empty() {
            failures.push(format!("leaked {leaked:?} in: {}", redacted(text, &finds)));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Statement-like lines: the tokenizer gives every digit its own token, so
/// this runs well past the model's 4096 tokens inside one 8000-character
/// window. Names placed late in a window must still be found.
#[test]
#[ignore]
fn names_late_in_number_heavy_text() {
    let line = |i: usize| format!("2025-03-{:02}  CARD PAYMENT 4471-{:04}  -1,{:03}.56  BAL 12,{:03}.67\n", i % 28 + 1, i, i % 1000, (i * 7) % 1000);
    let names = ["Marie Dubois", "Henrik Lindqvist", "Paolo Moretti"];
    let mut text = String::new();
    let mut i = 0;
    for (n, name) in names.iter().enumerate() {
        // About 6,500, 14,000 and 21,500 characters in.
        while text.chars().count() < 6500 + n * 7500 {
            text.push_str(&line(i));
            i += 1;
        }
        text.push_str(&format!("Account holder: {name}, 14 rue des Lilas, Lyon\n"));
    }
    for _ in 0..20 {
        text.push_str(&line(i));
        i += 1;
    }
    let finds = redact(&text);
    let chars: Vec<char> = text.chars().collect();
    let hidden = |j: usize| finds.iter().any(|f| f.start <= j && j < f.end);
    let leaked: Vec<_> = names
        .iter()
        .filter(|s| {
            let (a, b) = char_range(&text, s);
            (a..b).any(|j| !chars[j].is_whitespace() && !hidden(j))
        })
        .collect();
    assert!(leaked.is_empty(), "leaked {leaked:?}");
}

#[test]
fn overlapping_finds_are_merged_not_dropped() {
    // One detector caught "06 98 76 54 32", the other all of "+33 6 98 76 54 32":
    // the merged span must cover both, so no part of the number is left.
    let f = |s, e, t: &str, sc| Found { start: s, end: e, entity_type: t.into(), score: sc };
    let (a, b) = (f(10, 24, "PHONE_NUMBER", 0.9), f(7, 24, "PHONE_NUMBER", 0.6));
    assert_eq!(resolve_overlaps(vec![a.clone(), b]), vec![f(7, 24, "PHONE_NUMBER", 0.9)]);
    // Separate finds stay separate.
    assert_eq!(resolve_overlaps(vec![a, f(30, 35, "PERSON", 0.8)]).len(), 2);
}

#[test]
#[ignore]
fn doubly_obfuscated_email() {
    // Leaked its "john dot" prefix with Presidio alone; PII-Tracer catches it.
    let text = "reach me at john dot smith at gmail dot com";
    assert!(!redacted(text, &redact(text)).contains("john"));
}

/// Not personal data: must reach the cloud unchanged (decisions of 2026-10-01).
const MUST_KEEP: &[(&str, &[&str])] = &[
    ("What are the side effects of sertraline compared to Lexapro?", &["sertraline", "Lexapro"]),
    ("She was admitted on 3 March with chest pain.", &["chest pain"]),
    ("Can you explain how the French tax system works?", &["French tax system"]),
    ("Bake it at 180°C for 25 minutes.", &["25 minutes"]),
    // spaCy read these as organisations; the company rule must not.
    (
        "The Tenant shall pay the Landlord by the 1st. Scan the PDF with OCR. HOMEOWNERS INSURANCE POLICY.",
        &["Tenant", "Landlord", "PDF", "OCR", "HOMEOWNERS INSURANCE"],
    ),
];

#[test]
#[ignore]
fn must_keep() {
    let mut failures = Vec::new();
    for (text, phrases) in MUST_KEEP {
        let out = redacted(text, &redact(text));
        let missing: Vec<_> = phrases.iter().filter(|p| !out.contains(*p)).collect();
        if !missing.is_empty() {
            failures.push(format!("wrongly redacted {missing:?} in: {out}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn address_rule_still_catches_addresses() {
    let text = "swing by 221B Baker Street around 6pm";
    assert!(!redacted(text, &combine(text, find_with_rules(text).unwrap(), &[])).contains("Baker Street"));
}

#[test]
#[ignore]
fn french_phrase_is_not_a_name() {
    let text = "Je m'appelle Marie Dupont.";
    let chars: Vec<char> = text.chars().collect();
    let finds = redact(text);
    assert!(!finds.iter().any(|f| chars[f.start..f.end].iter().collect::<String>().contains("appelle")));
}

#[test]
#[ignore]
fn efitra_labels_are_not_redacted() {
    // Efitra's own labels around document text: "Page" was taken for a name.
    // The file name inside the header is still checked.
    let text = "what is in this file\n\n--- Contrat Marie Dupont.pdf (whole document) ---\n[Page 1]\nSigné par Marie Dupont.";
    let out = redacted(text, &redact(text));
    assert!(out.contains("[Page 1]"), "{out}");
    assert!(out.contains("(whole document) ---"), "{out}");
    assert!(!out.contains("Marie Dupont"), "{out}");
}

#[test]
fn label_cut_keeps_the_rest_of_a_find() {
    // "[Page 1] Ann" as one find.
    let ann = combine("[Page 1] Ann", Vec::new(), &[(0, 12, "private_person", 0.9)]);
    assert_eq!(ann, vec![Found { start: 9, end: 12, entity_type: "PERSON".into(), score: 0.9 }]);
}

#[test]
fn dates_hidden_only_down_to_the_day() {
    // A day is identifying; a time, a month and year, or a year alone isn't.
    let cases = [
        ("09/05/2021", true),
        ("09/05/2021 à 17:58", true),
        ("9 mai 2021", true),
        ("March 14, 1990", true),
        ("2021-05-09", true),
        ("2021-05-09T10:00:00Z", true),
        ("3-Mar-2021", true),
        ("14th of March", true),
        ("17:58", false),
        ("2021 Mai", false),
        ("mai 2021", false),
        ("1990", false),
    ];
    for (value, hidden) in cases {
        let n = value.chars().count();
        let kept = combine(value, Vec::new(), &[(0, n, "private_date", 1.0)]);
        assert_eq!(!kept.is_empty(), hidden, "{value}");
    }
}

#[test]
#[ignore]
fn name_found_once_is_hidden_everywhere() {
    let text = "Paul called. Tell Paul I said hi.";
    let chars: Vec<char> = text.chars().collect();
    let pauls = redact(text).iter().filter(|f| chars[f.start..f.end].iter().collect::<String>() == "Paul").count();
    assert_eq!(pauls, 2);
}

// ── Read in pieces (Private mode keeps what it found per passage) ──

/// What `/redact` hides when PII-Tracer reads `pieces` one by one, the
/// way RedactionEngine::tracer_finds does; the rules read the whole text.
fn redact_in_pieces(pieces: &[String]) -> Vec<Found> {
    let text = pieces.concat();
    let mut tracer: Vec<(usize, usize, &str, f64)> = Vec::new();
    let mut offset = 0;
    for piece in pieces {
        if !piece.trim().is_empty() {
            let spans = model().lock().unwrap().detect(piece).expect("PII-Tracer");
            tracer.extend(spans.iter().map(|s| (s.start + offset, s.end + offset, s.label, s.score as f64)));
        }
        offset += piece.chars().count();
    }
    combine(&text, find_with_rules(&text).unwrap(), &tracer)
}

/// A Private-mode question about a long document: the message, the
/// document's header, then every MUST_REDACT case as a passage.
fn private_passages() -> Vec<String> {
    let mut pieces = vec![
        "no email?\n\n".to_string(),
        "--- DanielMorganTalk2024.pdf (passages related to the question) ---\n".to_string(),
    ];
    for (i, (input, _)) in MUST_REDACT.iter().enumerate() {
        pieces.push(format!("[Page {}] {}\n\n", i + 1, input));
    }
    pieces
}

/// The two pieces Private mode sends (the message, then all the documents'
/// text) hide everything the whole text hides. One piece per passage did
/// not (2026-12-14): read alone, the file name, "Lexapro 10mg",
/// "anxiety", "A1C was 6.2 mg/dL", "3,400 bucks" were missed.
#[test]
#[ignore]
fn pieces_hide_everything_the_whole_text_hides() {
    let passages = private_passages();
    let pieces = vec![passages[0].clone(), passages[1..].concat()];
    let text = pieces.concat();
    let whole = redact(&text);
    let split = redact_in_pieces(&pieces);
    let out = redacted(&text, &split);
    for (_, must) in MUST_REDACT {
        for m in *must {
            assert!(!out.contains(m), "{m:?} leaked when read in pieces:\n{out}");
        }
    }
    let spans = |f: &[Found]| f.iter().map(|f| (f.start, f.end)).collect::<Vec<_>>();
    let missed: Vec<String> = whole
        .iter()
        .filter(|w| !split.iter().any(|s| s.start <= w.start && s.end >= w.end))
        .map(|w| text.chars().skip(w.start).take(w.end - w.start).collect())
        .collect();
    assert!(missed.is_empty(), "hidden in the whole text but not in pieces: {missed:?}");
    if spans(&whole) != spans(&split) {
        eprintln!("whole: {}\npieces: {}", redacted(&text, &whole), out);
    }
}

#[test]
#[ignore]
fn a_whole_document_in_one_piece_reads_the_same() {
    let doc: String = MUST_REDACT.iter().map(|(input, _)| format!("{input}\n")).collect();
    let pieces = vec!["any contact\n\n".to_string(), format!("--- deck.pdf (whole document) ---\n{doc}\n")];
    let text = pieces.concat();
    let whole = redact(&text);
    let split = redact_in_pieces(&pieces);
    let missed: Vec<String> = whole
        .iter()
        .filter(|w| !split.iter().any(|s| s.start <= w.start && s.end >= w.end))
        .map(|w| text.chars().skip(w.start).take(w.end - w.start).collect())
        .collect();
    assert!(missed.is_empty(), "hidden in the whole text but not in pieces: {missed:?}");
}
