//! What Efitra hides before a message goes to the cloud: the rules, and how
//! their finds are combined with PII-Tracer's.
//!
//! A port of the earlier Python version (2026-11-03), without Presidio or
//! spaCy: the custom rules are written out here, the Presidio built-ins
//! Efitra keeps are read from `presidio_patterns.json` (exported verbatim
//! from Presidio), and the checks Presidio runs on some of them (card and
//! IBAN checksums, IP/MAC/SSN shapes, crypto addresses) are ported below.
//! Checked against the Python version before it was removed.
//!
//! Offsets are in characters, like the Python engine's, not bytes.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use fancy_regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Rule finds below this are dropped, as `score_threshold` in the sidecar.
pub const SCORE_THRESHOLD: f64 = 0.3;

/// PII-Tracer's own cut-off. On the 2026-10-01 benchmark its lowest score on
/// a real find was 0.849, while its mistakes on short sentences ("French" as
/// an account number, the "8" of "180°C") scored 0.64-0.72. Lowered from 0.75
/// to 0.70 on 2026-11-03 when spaCy's name finder went: PII-Tracer scores
/// "Paul" in "Paul called." 0.74 and "3 March" 0.71, which spaCy used to
/// catch. The "French" mistake (0.693) stays out.
pub const TRACER_MIN_SCORE: f64 = 0.70;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Character offsets.
    pub start: usize,
    pub end: usize,
    pub entity_type: String,
    pub score: f64,
}

/// PII-Tracer's labels as Efitra's entity types.
pub fn tracer_entity(label: &str) -> &'static str {
    match label {
        "private_person" => "PERSON",
        "private_email" => "EMAIL_ADDRESS",
        "private_phone" => "PHONE_NUMBER",
        "private_address" => "ADDRESS",
        "private_url" => "URL",
        "private_date" => "DATE_TIME",
        "account_number" => "ACCOUNT_NUMBER",
        "secret" => "PASSWORD",
        _ => "CUSTOM_ID",
    }
}

// ── The text, with character offsets ──

/// Regexes report byte offsets; everything Efitra hands on uses characters.
struct Text<'a> {
    s: &'a str,
    /// Byte offset of each character, plus the text length at the end.
    char_bytes: Vec<usize>,
}

impl<'a> Text<'a> {
    fn new(s: &'a str) -> Self {
        let mut char_bytes: Vec<usize> = s.char_indices().map(|(b, _)| b).collect();
        char_bytes.push(s.len());
        Text { s, char_bytes }
    }

    fn char_at_byte(&self, byte: usize) -> usize {
        self.char_bytes.binary_search(&byte).unwrap_or_else(|i| i)
    }

    fn slice(&self, start: usize, end: usize) -> &'a str {
        &self.s[self.char_bytes[start]..self.char_bytes[end]]
    }
}

// ── Rules ──

/// What is checked on a match before it counts, as in Presidio's
/// `validate_result` (true: score 1.0, false: dropped, None: kept as is) and
/// `invalidate_result` (true: dropped).
#[derive(Clone, Copy)]
enum Check {
    None,
    Luhn,
    Nhs,
    Dea,
    Crypto,
    /// Presidio checks the domain against the public suffix list; the
    /// sidecar turned that off (2026-11-03), so every match is valid.
    AlwaysValid,
    Ssn,
    Ip,
    Mac,
}

struct Rule {
    entity: String,
    score: f64,
    regex: Regex,
    check: Check,
}

/// Case-insensitive, `^`/`$` per line, `.` across lines: Presidio's default.
fn presidio_regex(pattern: &str) -> Result<Regex, String> {
    compile(&format!("(?ims){pattern}"))
}

/// The same without ignoring case, for rules that rely on capitals.
fn case_sensitive_regex(pattern: &str) -> Result<Regex, String> {
    compile(&format!("(?ms){pattern}"))
}

/// A rule that doesn't compile is an error, not a crash: redaction then
/// refuses to run (nothing is sent), rather than running with a rule missing.
fn compile(pattern: &str) -> Result<Regex, String> {
    Regex::new(pattern).map_err(|e| format!("bad redaction rule {pattern}: {e}"))
}

fn rule(entity: &str, score: f64, pattern: &str) -> Result<Rule, String> {
    Ok(Rule { entity: entity.into(), score, regex: presidio_regex(pattern)?, check: Check::None })
}

fn case_sensitive_rule(entity: &str, score: f64, pattern: &str) -> Result<Rule, String> {
    Ok(Rule { entity: entity.into(), score, regex: case_sensitive_regex(pattern)?, check: Check::None })
}

// Medicine names are deliberately NOT redacted (decision of 2026-10-01): a
// drug name alone identifies no one, and hiding it made medical questions
// unanswerable in Private mode ("side effects of [MEDICAL_1]?"). The names,
// addresses and IDs around it are still redacted.

/// Account/reference-number trigger words allow one filler word (in, with,
/// is, :, number, no.) between the trigger and the digits: "ending in 8823"
/// was silently leaking when the digits had to follow the trigger word.
const ACCT_TRIGGER: &str = r"(?:account|acct|ending|compte|cuenta|Konto)\s*(?:#|number|no\.?|in|with|is|:)?\s*\d{4,}";

/// Street-address shapes per language: leading house number (optional unit
/// letter, e.g. "221B"), 1-4 words, then a localized street-type suffix.
/// Case-sensitive: the patterns rely on capitalised street names, and
/// ignoring case let "3 March with chest pain" match ("che" + "st" read as
/// "St").
const ADDRESS_PATTERNS: [&str; 4] = [
    concat!(
        r"\b\d{1,6}[A-Za-z]?\s+(?:[A-Z][a-zA-Z'.-]*\s?){1,4}",
        r"(?:Street|St\.?|Avenue|Ave\.?|Boulevard|Blvd\.?|Road|Rd\.?|Lane|Ln\.?|",
        r"Drive|Dr\.?|Court|Ct\.?|Way|Place|Pl\.?|Terrace|Circle|Square|Sq\.?)\b",
    ),
    concat!(
        r"\b\d{1,6}\s*,?\s*(?:rue|avenue|boulevard|impasse|allée|chemin|place)\s+",
        r"(?:(?:de|du|des|la|le|les)\s+|[ld]')*(?:[A-ZÀ-Ÿ][a-zà-ÿ'.-]*\s?){1,4}",
    ),
    r"\b(?:calle|avenida|paseo|plaza)\s+(?:(?:de|del|la|los|las)\s+)*(?:[A-ZÀ-Ÿ][a-zà-ÿ'.-]*\s?){1,4}\d{1,6}\b",
    r"\b(?:[A-ZÀ-Ÿ][a-zà-ÿ'.-]*(?:straße|strasse|weg|allee|platz))\s+\d{1,6}[A-Za-z]?\b",
];

/// Obfuscated "word at word dot tld" emails: people spell out "at"/"dot" to
/// dodge automated scanners. Requires a recognized TLD so it doesn't fire on
/// ordinary sentences that happen to contain "at" and "dot".
const OBFUSCATED_EMAIL: &str = concat!(
    r"(?i)\b[\w.+-]+\s*(?:\[at\]|\(at\)|\bat\b)\s*[\w.-]+\s*(?:\[dot\]|\(dot\)|\bdot\b)\s*",
    r"(?:com|org|net|edu|gov|co|io|fr|de|es|uk)\b",
);

/// Full dates (MM/DD/YYYY, DD/MM/YYYY, YYYY-MM-DD), scored above the
/// blood-pressure pattern (0.95) so overlap resolution prefers claiming the
/// whole date over the BP pattern grabbing just the MM/DD and leaving the
/// year exposed.
const FULL_DATE: &str = r"\b(?:\d{1,2}[/-]\d{1,2}[/-]\d{2,4}|\d{4}-\d{1,2}-\d{1,2})\b";

const RELATIONSHIP_WORDS: [&str; 4] = [
    r"\b(?:[Mm]om|[Dd]ad|[Mm]other|[Ff]ather|[Ss]ister|[Bb]rother|[Gg]randma|[Gg]randpa|[Aa]unt|[Uu]ncle|[Cc]ousin|[Ww]ife|[Hh]usband|[Ss]on|[Dd]aughter)\b",
    r"\b(?:[Mm]aman|[Pp]apa|[Mm]ère|[Pp]ère|[Ss]oeur|[Ff]rère|[Gg]rand-?mère|[Gg]rand-?père|[Tt]ante|[Oo]ncle|[Ff]emme|[Mm]ari|[Ff]ils|[Ff]ille)\b",
    r"\b(?:[Mm]amá|[Pp]apá|[Mm]adre|[Pp]adre|[Hh]ermana|[Hh]ermano|[Aa]buela|[Aa]buelo|[Tt]ía|[Tt]ío|[Ee]sposa|[Ee]sposo|[Hh]ija|[Hh]ijo)\b",
    r"\b(?:[Mm]utter|[Vv]ater|[Ss]chwester|[Bb]ruder|[Oo]ma|[Oo]pa|[Tt]ante|[Oo]nkel|[Ee]hefrau|[Ee]hemann|[Tt]ochter|[Ss]ohn)\b",
];

const AGE_PATTERNS: [&str; 5] = [
    r"(?:turning|turns|turned)\s+\d{1,3}\b",
    r"\b\d{1,3}\s*(?:years?\s*old|yo)\b",
    r"\b\d{1,3}\s*ans\b",
    r"\b\d{1,3}\s*años\b",
    r"\b\d{1,3}\s*[Jj]ahre\b",
];

/// Trigger word, then "is"/":" (or both, "is: X"), then the secret itself.
/// The secret must start with something other than ":" or "=", otherwise
/// "password is: X" matched only up to the colon and X leaked.
const PASSWORD_PATTERNS: [&str; 4] = [
    r"(?:password|passcode|pin|pwd)(?:\s+for\s+(?:the\s+|my\s+)?\S+)?(?:\s+(?:is|was)\s*[:=]?|\s*[:=])\s*[^\s:=]\S*",
    r"(?:mot de passe|code)(?:\s+(?:est|était)\s*:?|\s*:)\s*[^\s:]\S*",
    r"(?:contraseña|clave)(?:\s+(?:es|era)\s*:?|\s*:)\s*[^\s:]\S*",
    r"(?:Passwort|Kennwort)(?:\s+(?:ist|lautet|war)\s*:?|\s*:)\s*[^\s:]\S*",
];

const INFORMAL_MONEY: [&str; 2] = [
    r"\b\d{1,6}\s*(?:bucks|dollars|quid|grand)\b",
    r"\b\d{1,6}\s*(?:euros?|balles?)\b",
];

// Companies (decision of 2026-11-03: spaCy's name finder is gone, and
// PII-Tracer has no organisation label). An employer, landlord or insurer
// narrows down who someone is, so a name with a legal-form ending
// ("Northgate Property Holdings LLC", "Riverbend Federal Credit Union") is
// hidden, as are the big banks and card brands, which carry no ending. Other
// brand names stay visible: the user can still hide one by hand in the
// review screen. Case-sensitive, like addresses: the words before the ending
// must be capitalised, and a leading "The"/"My" is not part of the name.
const COMPANY_WORD: &str = r"(?!(?:The|My|Our|Your|His|Her|Their|A|An|La|Le|Les|El|Los|Las|Die|Der|Das|Mon|Ma|Mi)\b)[A-ZÀ-Ý][\wÀ-ÿ&'.-]*";
const COMPANY_ENDINGS: &str = concat!(
    r"(?:LLC|L\.L\.C\.|Inc\.?|Incorporated|Corp\.?|Corporation|Ltd\.?|Limited|PLC|plc|GmbH|AG|",
    r"SARL|SAS|S\.A\.|SA|S\.L\.|SL|AB|Oy|A/S|AS|BV|NV|SpA|Holdings|Group|Partners|Associates|& Co\.?|",
    r"Brokerage|Bank|BANK|Credit Union|CREDIT UNION|Insurance Company|INSURANCE COMPANY|Mutual|MUTUAL)\b",
);
const BANK_BRANDS: &str = concat!(
    r"\b(?:JPMorgan(?: Chase)?|Chase|American Express|Amex|AmEx|Visa|Mastercard|MasterCard|Barclays|HSBC|",
    r"Citibank|Citi|Wells Fargo|Bank of America|Capital One|PayPal|Revolut|N26|Monzo|Klarna|",
    r"BNP Paribas|BNP|Société Générale|Crédit Agricole|Crédit Mutuel|LCL|Banque Populaire|",
    r"Caisse d'[ÉE]pargne|La Banque Postale|Boursorama|Santander|BBVA|CaixaBank|Bankinter|Sabadell|",
    r"Deutsche Bank|Commerzbank|Sparkasse|ING|Swedbank|SEB|Handelsbanken|Nordea|Danske Bank|",
    r"UBS|Credit Suisse|Rabobank|ABN AMRO|UniCredit|Intesa Sanpaolo)\b",
);

/// Efitra's own rules. Every text is checked with every language's rules
/// (decision of 2026-11-03): without spaCy there is no language detection to
/// pick one set, and a French word list running on English text costs at
/// most a false alarm, never a miss.
fn custom_rules() -> Result<Vec<Rule>, String> {
    let mut rules: Vec<Result<Rule, String>> = vec![
        rule("FINANCIAL", 0.95, r"\$[\d,]+\.?\d*"),
        rule("FINANCIAL", 0.95, r"€[\d.,]+"),
        rule("FINANCIAL", 0.95, r"£[\d.,]+"),
        rule("FINANCIAL", 0.95, r"[¥￥][\d.,]+"),
        rule("FINANCIAL", 0.95, r"₹[\d.,]+"),
        rule(
            "FINANCIAL",
            0.95,
            r"\b\d[\d.,]*\s*(?:EUR|GBP|USD|JPY|CHF|SEK|NOK|DKK|PLN|CZK|BRL|INR|CAD|AUD|NZD|kr|R\$)\b",
        ),
        rule("FINANCIAL", 0.9, ACCT_TRIGGER),
        rule("FINANCIAL", 0.95, r"\b[A-Z]{2}\d{2}\s?[\dA-Z]{4}\s?[\dA-Z]{4}\s?[\dA-Z]{4}(?:\s?[\dA-Z]{4}){0,4}\b"),
        rule("MEDICAL", 0.95, r"\b\d+\s*(?:mg|mcg|ml|mL|iu|IU|units?|comprimés?|tabletten?)\b"),
        rule("MEDICAL", 0.95, r"\b\d{2,3}/\d{2,3}\b"),
        rule("MEDICAL", 0.95, r"\b\d+\.?\d*\s*(?:ng/mL|mg/dL|mmol/L|g/dL|mEq/L|IU/L|U/L)\b"),
        rule("MEDICAL", 0.9, r"\b(?:A1C|HbA1c|a1c)\b"),
        rule("CUSTOM_ID", 0.9, r"#[\w-]{3,}"),
        rule("CUSTOM_ID", 0.9, r"\b[A-Z]{1,4}-\d[\d-]{3,}\b"),
        rule("USERNAME", 0.95, r"@[\w.-]{2,}"),
        rule("PHONE_CUSTOM", 0.95, r"\b\d{3}[-.\s]\d{3}[-.\s]\d{4}\b"),
        rule("PHONE_CUSTOM", 0.95, r"\(\d{3}\)\s*\d{3}[-.\s]?\d{4}\b"),
        rule("PHONE_CUSTOM", 0.95, r"\+\d{1,3}[\s.-]?\(?\d{1,4}\)?[\s.-]?\d{2,4}[\s.-]?\d{2,4}[\s.-]?\d{0,4}"),
        rule("PHONE_CUSTOM", 0.9, r"\b0\d[\s.]?\d{2}[\s.]?\d{2}[\s.]?\d{2}[\s.]?\d{2}\b"),
        rule("EMAIL_ADDRESS", 0.9, OBFUSCATED_EMAIL),
        rule("DATE_TIME", 0.97, FULL_DATE),
        case_sensitive_rule("ORGANIZATION", 0.85, &format!(r"\b{COMPANY_WORD}(?: +{COMPANY_WORD}){{0,4}},?\s+{COMPANY_ENDINGS}")),
        case_sensitive_rule(
            "ORGANIZATION",
            0.85,
            &format!(r"\b(?:Banque|Banco|Bank of|Caisse|Crédit|Mutuelle)(?:\s+{COMPANY_WORD}){{1,3}}\b"),
        ),
        case_sensitive_rule("ORGANIZATION", 0.85, BANK_BRANDS),
    ];
    rules.extend(INFORMAL_MONEY.iter().map(|p| rule("FINANCIAL", 0.9, p)));
    rules.extend(RELATIONSHIP_WORDS.iter().map(|p| rule("RELATIONSHIP", 0.95, p)));
    rules.extend(AGE_PATTERNS.iter().map(|p| rule("AGE", 0.95, p)));
    rules.extend(PASSWORD_PATTERNS.iter().map(|p| rule("PASSWORD", 0.95, p)));
    rules.extend(ADDRESS_PATTERNS.iter().map(|p| case_sensitive_rule("ADDRESS", 0.85, p)));
    rules.into_iter().collect()
}

#[derive(Deserialize)]
struct PresidioPatterns {
    recognizers: Vec<PresidioRecognizer>,
    iban_bos_eos: Vec<String>,
    iban_per_country: HashMap<String, String>,
}

#[derive(Deserialize)]
struct PresidioRecognizer {
    recognizer: String,
    entity: String,
    patterns: Vec<PresidioPattern>,
}

#[derive(Deserialize)]
struct PresidioPattern {
    score: f64,
    regex: String,
}

struct Rules {
    rules: Vec<Rule>,
    iban: Vec<(f64, Regex)>,
    iban_per_country: HashMap<String, Regex>,
}

fn rules() -> Result<&'static Rules, String> {
    static RULES: OnceLock<Result<Rules, String>> = OnceLock::new();
    RULES.get_or_init(build_rules).as_ref().map_err(|e| e.clone())
}

fn build_rules() -> Result<Rules, String> {
    let data: PresidioPatterns = serde_json::from_str(include_str!("presidio_patterns.json"))
        .map_err(|e| format!("presidio_patterns.json: {e}"))?;
    let mut rules = custom_rules()?;
    let mut iban = Vec::new();
    for r in &data.recognizers {
        let check = match r.recognizer.as_str() {
            "IbanRecognizer" => {
                for p in &r.patterns {
                    iban.push((p.score, presidio_regex(&p.regex)?));
                }
                continue;
            }
            "CreditCardRecognizer" => Check::Luhn,
            "NhsRecognizer" => Check::Nhs,
            "MedicalLicenseRecognizer" => Check::Dea,
            "CryptoRecognizer" => Check::Crypto,
            "EmailRecognizer" => Check::AlwaysValid,
            "UsSsnRecognizer" => Check::Ssn,
            "IpRecognizer" => Check::Ip,
            "MacAddressRecognizer" => Check::Mac,
            _ => Check::None,
        };
        for p in &r.patterns {
            rules.push(Rule { entity: r.entity.clone(), score: p.score, regex: presidio_regex(&p.regex)?, check });
        }
    }
    // Presidio matches an IBAN's format from its start, with `^...$`
    // around it only in its exact-match mode, which Efitra doesn't use.
    let (bos, eos) = match data.iban_bos_eos.as_slice() {
        [b, e] => (b.as_str(), e.as_str()),
        _ => ("", ""),
    };
    let iban_per_country = data
        .iban_per_country
        .iter()
        .map(|(cc, re)| Ok((cc.clone(), compile(&format!(r"(?s)\A(?:{bos}{re}{eos})"))?)))
        .collect::<Result<_, String>>()?;
    Ok(Rules { rules, iban, iban_per_country })
}

// ── Checks ported from Presidio's recognizers ──

/// Presidio's `sanitize_value` with its default pairs: drop dashes and spaces.
fn sanitized(s: &str) -> String {
    s.chars().filter(|c| *c != '-' && *c != ' ').collect()
}

fn digits(s: &str) -> Option<Vec<u32>> {
    s.chars().map(|c| c.to_digit(10)).collect()
}

fn luhn(s: &str) -> bool {
    let Some(d) = digits(&sanitized(s)) else { return false };
    let mut sum = 0;
    for (i, digit) in d.iter().rev().enumerate() {
        sum += if i % 2 == 0 { *digit } else { (digit * 2) / 10 + (digit * 2) % 10 };
    }
    sum % 10 == 0
}

fn nhs(s: &str) -> bool {
    let Some(d) = digits(&sanitized(s)) else { return false };
    let total: u32 = d.iter().zip((0..=10u32).rev()).map(|(c, m)| c * m).sum();
    total % 11 == 0
}

/// US DEA certificate number: two letters, then digits checked like this.
fn dea(s: &str) -> bool {
    let Some(mut d) = digits(&sanitized(s).chars().skip(2).collect::<String>()) else { return false };
    let Some(check) = d.pop() else { return false };
    let even: i64 = d.iter().rev().step_by(2).map(|x| *x as i64).sum();
    let odd: i64 = d.iter().rev().skip(1).step_by(2).map(|x| *x as i64).sum();
    (2 * even + odd - check as i64).rem_euclid(10) == 0
}

fn crypto(s: &str) -> bool {
    if s.starts_with('1') || s.starts_with('3') {
        let Some(bytes) = base58_decode(s) else { return false };
        // Python slicing: [:-4] and [-4:] of a shorter value.
        let split = bytes.len().saturating_sub(4);
        let hash = Sha256::digest(Sha256::digest(&bytes[..split]));
        bytes[split..] == hash[..4]
    } else if s.starts_with("bc1") {
        bech32_valid(s)
    } else {
        false
    }
}

fn base58_decode(s: &str) -> Option<Vec<u8>> {
    const DIGITS: &[u8] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let leading = s.bytes().take_while(|b| *b == b'1').count();
    // Big-endian base-256 digits of the number, built one base-58 digit at a time.
    let mut num: Vec<u8> = Vec::new();
    for c in s.bytes().skip(leading) {
        let mut carry = DIGITS.iter().position(|d| *d == c)? as u32;
        for byte in num.iter_mut().rev() {
            carry += *byte as u32 * 58;
            *byte = (carry & 0xff) as u8;
            carry >>= 8;
        }
        while carry > 0 {
            num.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    let mut out = vec![0u8; leading];
    out.extend(num.into_iter().skip_while(|b| *b == 0));
    Some(out)
}

fn bech32_valid(s: &str) -> bool {
    const CHARSET: &str = "qpzry9x8gf2tvdw0s3jn54khce6mua7l";
    if s.chars().any(|c| (c as u32) < 33 || (c as u32) > 126) || (s.to_lowercase() != s && s.to_uppercase() != s) {
        return false;
    }
    let s = s.to_lowercase();
    let Some(pos) = s.rfind('1') else { return false };
    if pos < 1 || pos + 7 > s.len() || s.len() > 90 {
        return false;
    }
    let Some(data): Option<Vec<u32>> = s[pos + 1..].chars().map(|c| CHARSET.find(c).map(|i| i as u32)).collect() else {
        return false;
    };
    let hrp = &s[..pos];
    let mut values: Vec<u32> = hrp.bytes().map(|b| (b >> 5) as u32).collect();
    values.push(0);
    values.extend(hrp.bytes().map(|b| (b & 31) as u32));
    values.extend(data);
    const GENERATOR: [u32; 5] = [0x3B6A57B2, 0x26508E6D, 0x1EA119FA, 0x3D4233DD, 0x2A1462B3];
    let mut chk: u32 = 1;
    for v in values {
        let top = chk >> 25;
        chk = ((chk & 0x1FFFFFF) << 5) ^ v;
        for (i, g) in GENERATOR.iter().enumerate() {
            if (top >> i) & 1 == 1 {
                chk ^= g;
            }
        }
    }
    chk == 1 || chk == 0x2BC830A3
}

/// US social security numbers that can't be real, as Presidio rules them out.
fn ssn_impossible(s: &str) -> bool {
    let delimiters: HashSet<char> = s.chars().filter(|c| matches!(c, '.' | '-' | ' ')).collect();
    if delimiters.len() > 1 {
        return true;
    }
    let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    let Some(first) = d.chars().next() else { return true };
    d.chars().all(|c| c == first)
        || d.get(3..5) == Some("00")
        || d.get(5..) == Some("0000")
        || matches!(d.get(..3), Some("000") | Some("666"))
        || matches!(d.as_str(), "123456789" | "987654320" | "078051120")
}

/// Not an IP address, or an address with a prefix (`ipaddress.ip_interface`).
fn ip_impossible(s: &str) -> bool {
    let (addr, prefix) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let max = if let Ok(_) = addr.parse::<std::net::Ipv4Addr>() {
        32
    } else if let Ok(_) = addr.parse::<std::net::Ipv6Addr>() {
        128
    } else {
        return true;
    };
    match prefix {
        None => false,
        Some(p) => !(p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty() && p.parse::<u32>().map_or(false, |n| n <= max)),
    }
}

fn mac_impossible(s: &str) -> bool {
    let cleaned: String = s.chars().filter(|c| !matches!(c, ':' | '-' | '.')).collect();
    if cleaned.len() != 12 || !cleaned.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    let upper = cleaned.to_ascii_uppercase();
    upper == "FFFFFFFFFFFF" || upper == "000000000000"
}

/// Some(true): a valid IBAN; None: valid but only once uppercased (kept at
/// its pattern score); Some(false): not an IBAN.
fn iban_check(s: &str, per_country: &HashMap<String, Regex>) -> Option<bool> {
    let s = sanitized(s);
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 4 {
        return Some(false);
    }
    let upper: String = s.to_uppercase();
    let moved: String = upper.chars().skip(4).chain(upper.chars().take(2)).chain("00".chars()).collect();
    let mut rem: u32 = 0;
    for c in moved.chars() {
        let v = match c {
            '0'..='9' => c as u32 - '0' as u32,
            'A'..='Z' => c as u32 - 'A' as u32 + 10,
            _ => return Some(false),
        };
        rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    let check = format!("{:0>2}", 98 - rem);
    if check != chars[2..4].iter().collect::<String>() {
        return Some(false);
    }
    let country: String = chars[..2].iter().collect();
    let format_ok = |t: &str| {
        per_country.get(&t.chars().take(2).collect::<String>()).is_some_and(|re| re.is_match(t).unwrap_or(false))
    };
    if per_country.contains_key(&country) && format_ok(&s) {
        Some(true)
    } else if format_ok(&upper) {
        None
    } else {
        Some(false)
    }
}

// ── Finding ──

fn rule_finds(text: &Text) -> Result<Vec<Found>, String> {
    let rules = rules()?;
    let mut found = Vec::new();
    let push = |found: &mut Vec<Found>, start_b: usize, end_b: usize, entity: &str, score: f64| {
        if score > 0.0 {
            found.push(Found {
                start: text.char_at_byte(start_b),
                end: text.char_at_byte(end_b),
                entity_type: entity.to_string(),
                score,
            });
        }
    };
    for r in &rules.rules {
        for m in r.regex.find_iter(text.s) {
            // A rule that gives up (too much backtracking) finds nothing,
            // as a Presidio pattern that times out.
            let Ok(m) = m else { break };
            let matched = m.as_str();
            if matched.is_empty() {
                continue;
            }
            let validated = match r.check {
                Check::Luhn => Some(luhn(matched)),
                Check::Nhs => Some(nhs(matched)),
                Check::Dea => Some(dea(matched)),
                Check::Crypto => Some(crypto(matched)),
                Check::AlwaysValid => Some(true),
                _ => None,
            };
            let mut score = match validated {
                Some(true) => 1.0,
                Some(false) => 0.0,
                None => r.score,
            };
            let impossible = match r.check {
                Check::Ssn => ssn_impossible(matched),
                Check::Ip => ip_impossible(matched),
                Check::Mac => mac_impossible(matched),
                _ => false,
            };
            if impossible {
                score = 0.0;
            }
            push(&mut found, m.start(), m.end(), &r.entity, score);
        }
    }
    // Presidio's IBAN recognizer tries the longest reading first (the whole
    // match, then without its optional tail groups), so a number after an
    // IBAN ("DE89... 2 days") isn't taken as part of it.
    for (pattern_score, re) in &rules.iban {
        for caps in re.captures_iter(text.s) {
            let Ok(caps) = caps else { break };
            let whole = caps.get(0).expect("group 0");
            for group in (1..caps.len()).rev() {
                let end = caps.get(group).map(|g| g.end()).filter(|e| *e > 0).unwrap_or(whole.end());
                let candidate = &text.s[whole.start()..end];
                if candidate.is_empty() {
                    continue;
                }
                let score = match iban_check(candidate, &rules.iban_per_country) {
                    Some(true) => 1.0,
                    Some(false) => 0.0,
                    None => *pattern_score,
                };
                if score > 0.0 {
                    push(&mut found, whole.start(), end, "IBAN_CODE", score);
                    break;
                }
            }
        }
    }
    Ok(found)
}

/// Presidio's `remove_duplicates`: exact repeats go, and so does a find
/// inside another of the same type with at least its score.
fn remove_duplicates(mut finds: Vec<Found>) -> Vec<Found> {
    finds.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.start.cmp(&b.start))
            .then((b.end - b.start).cmp(&(a.end - a.start)))
            .then(a.entity_type.cmp(&b.entity_type))
    });
    let mut kept: Vec<Found> = Vec::new();
    for f in finds {
        if f.score == 0.0 || kept.contains(&f) {
            continue;
        }
        if kept.iter().any(|k| f.start >= k.start && f.end <= k.end && f.entity_type == k.entity_type) {
            continue;
        }
        kept.push(f);
    }
    kept
}

fn duration() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)^\s*\d+([.,]\d+)?\s*(seconds?|secs?|minutes?|mins?|hours?|hrs?|days?|weeks?|months?|years?|",
            r"secondes?|heures?|jours?|semaines?|mois|ans?|segundos?|minutos?|horas?|d[ií]as?|semanas?|meses|años?|",
            r"sekunden|minuten|stunden|tage|wochen|monate|jahre)\s*$",
        ))
        .unwrap()
    })
}

/// Durations reported as dates ("25 minutes", "3 jours") aren't personal.
fn is_personal(text: &Text, f: &Found) -> bool {
    !(f.entity_type == "DATE_TIME" && duration().is_match(text.slice(f.start, f.end)).unwrap_or(false))
}

/// Rule finds above the threshold, before PII-Tracer's are added. An error
/// means the rules couldn't load: callers must not send the text.
pub fn find_with_rules(text: &str) -> Result<Vec<Found>, String> {
    let t = Text::new(text);
    let finds = rule_finds(&t)?.into_iter().filter(|f| f.score >= SCORE_THRESHOLD).collect();
    Ok(remove_duplicates(finds).into_iter().filter(|f| is_personal(&t, f)).collect())
}

// ── Combining ──

/// A date only identifies someone down to the day (a birth date, the day of
/// a payment). A time on its own ("17:58"), a month and year ("mai 2021") or
/// a year stay visible: hiding them only makes the cloud model guess.
fn has_day() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        let months = concat!(
            r"jan(?:uary|vier)?|feb(?:ruary)?|f[ée]v(?:rier)?|mar(?:ch|s)?|apr(?:il)?|avr(?:il)?|may|mai|",
            r"june?|juin|july?|juil(?:let)?|aug(?:ust)?|ao[uû]t|sept?(?:ember|embre)?|oct(?:ober|obre)?|",
            r"nov(?:ember|embre)?|d[ée]c(?:ember|embre)?|enero|febrero|marzo|abril|mayo|junio|julio|agosto|",
            r"septiembre|octubre|noviembre|diciembre|januar|februar|m[äa]rz|juni|juli|oktober|dezember",
        );
        Regex::new(&format!(
            concat!(
                r"(?i)\b\d{{1,2}}[/.\-]\d{{1,2}}[/.\-]\d{{2,4}}\b",
                r"|\b\d{{4}}-\d{{1,2}}-\d{{1,2}}(?!\d)",
                r"|\b\d{{1,2}}(?:er|st|nd|rd|th|\.)?(?:\s+|-)(?:of\s+|de\s+)?(?:{m})\b",
                r"|\b(?:{m})\.?\s+\d{{1,2}}(?:st|nd|rd|th)?\b(?!\d)",
            ),
            m = months
        ))
        .unwrap()
    })
}

fn identifies_a_day(text: &Text, f: &Found) -> bool {
    f.entity_type != "DATE_TIME" || has_day().is_match(text.slice(f.start, f.end)).unwrap_or(false)
}

/// Labels Efitra adds around document text before it is checked: "[Page 3]",
/// and "--- name.pdf (whole document) ---" above each document. They are
/// never personal, but "Page" looks like a first name and a file name's
/// "2021 Mai" like a date. The file name itself is still checked.
fn efitra_labels() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?m)\[Page \d+\]|^--- | \((?:whole document|passages related to the question)\) ---$").unwrap()
    })
}

/// Finds with any part inside an Efitra label cut away.
fn outside_labels(text: &Text, finds: Vec<Found>) -> Vec<Found> {
    let labels: Vec<(usize, usize)> = efitra_labels()
        .find_iter(text.s)
        .filter_map(Result::ok)
        .map(|m| (text.char_at_byte(m.start()), text.char_at_byte(m.end())))
        .collect();
    let chars: Vec<char> = text.s.chars().collect();
    let mut out = Vec::new();
    for f in finds {
        if !labels.iter().any(|(ls, le)| f.start < *le && f.end > *ls) {
            out.push(f);
            continue;
        }
        let mut pieces = vec![(f.start, f.end)];
        for (ls, le) in &labels {
            pieces = pieces
                .into_iter()
                .flat_map(|(s, e)| [(s, e.min(*ls)), (s.max(*le), e)])
                .filter(|(s, e)| s < e)
                .collect();
        }
        for (mut s, mut e) in pieces {
            // What's left beside a label: drop spaces and punctuation.
            while s < e && !chars[s].is_alphanumeric() {
                s += 1;
            }
            while e > s && !chars[e - 1].is_alphanumeric() {
                e -= 1;
            }
            if s < e {
                out.push(Found { start: s, end: e, entity_type: f.entity_type.clone(), score: f.score });
            }
        }
    }
    out
}

/// Every other place a found name appears, as a find of its own. PII-Tracer
/// can be sure of a name once and less sure the next time ("Paul called.
/// Tell Paul I said hi."), and one hidden copy is no use if the other is
/// sent.
fn name_repeats(text: &Text, finds: &[Found]) -> Vec<Found> {
    // In first-seen order, as the Python dict.
    let mut best: Vec<(&str, f64)> = Vec::new();
    for f in finds.iter().filter(|f| f.entity_type == "PERSON") {
        let word = text.slice(f.start, f.end);
        match best.iter_mut().find(|(w, _)| *w == word) {
            Some((_, score)) => *score = score.max(f.score),
            None => best.push((word, f.score)),
        }
    }
    let mut out = Vec::new();
    for (word, score) in best {
        let re = Regex::new(&format!(r"(?<!\w){}(?!\w)", fancy_regex::escape(word))).expect("escaped name");
        for m in re.find_iter(text.s).filter_map(Result::ok) {
            out.push(Found {
                start: text.char_at_byte(m.start()),
                end: text.char_at_byte(m.end()),
                entity_type: "PERSON".into(),
                score,
            });
        }
    }
    out
}

/// Overlapping detections become one span covering all of them, typed after
/// the most confident one. Merging rather than keeping a single winner
/// matters with two detectors: one may catch only part of a value (the
/// MM/DD of a date, a phone number without its +33) while the other catches
/// all of it, and keeping the narrower one would leave the rest exposed.
pub fn resolve_overlaps(mut finds: Vec<Found>) -> Vec<Found> {
    // Stable, like Python's sort: on equal spans the earlier find leads.
    finds.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut merged: Vec<Found> = Vec::new();
    for r in finds {
        match merged.last_mut() {
            Some(m) if r.start < m.end => {
                let (entity_type, score) =
                    if m.score >= r.score { (m.entity_type.clone(), m.score) } else { (r.entity_type.clone(), r.score) };
                *m = Found { start: m.start, end: m.end.max(r.end), entity_type, score };
            }
            _ => merged.push(r),
        }
    }
    merged
}

/// What gets hidden: the rule finds plus PII-Tracer's confident ones
/// (`tracer` as (start, end, label, score), character offsets).
pub fn combine(text: &str, rule_finds: Vec<Found>, tracer: &[(usize, usize, &str, f64)]) -> Vec<Found> {
    let t = Text::new(text);
    let tracer_min = SCORE_THRESHOLD.max(TRACER_MIN_SCORE);
    let mut finds = rule_finds;
    finds.extend(tracer.iter().filter(|f| f.3 >= tracer_min).map(|(s, e, label, score)| Found {
        start: *s,
        end: *e,
        entity_type: tracer_entity(label).into(),
        score: *score,
    }));
    let mut finds: Vec<Found> = outside_labels(&t, finds).into_iter().filter(|f| identifies_a_day(&t, f)).collect();
    let repeats = name_repeats(&t, &finds);
    finds.extend(repeats);
    resolve_overlaps(finds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums() {
        assert!(luhn("4111 1111 1111 1111"));
        assert!(!luhn("4111 1111 1111 1112"));
        assert!(nhs("943 476 5919"));
        assert!(!nhs("943 476 5918"));
        assert!(dea("AB1234563"));
        assert!(!dea("AB1234564"));
        assert!(crypto("1BoatSLRHtKNngkdXEeobR76b53LETtpyT"));
        assert!(!crypto("1BoatSLRHtKNngkdXEeobR76b53LETtpyX"));
        assert!(crypto("bc1qar0srrr7xfkvy5l643lydnw9re59gtzzwf5mdq"));
        let per_country = &rules().unwrap().iban_per_country;
        assert_eq!(iban_check("DE89 3704 0044 0532 0130 00", per_country), Some(true));
        assert_eq!(iban_check("de89370400440532013000", per_country), None);
        assert_eq!(iban_check("DE00370400440532013000", per_country), Some(false));
    }

    /// Every rule compiles. If one didn't, redaction would refuse to run.
    #[test]
    fn all_rules_load() {
        let r = rules().expect("rules load");
        assert!(!r.rules.is_empty() && !r.iban.is_empty() && !r.iban_per_country.is_empty());
        assert!(compile("(unclosed").is_err());
    }

    #[test]
    fn shapes() {
        assert!(ssn_impossible("078-05-1120"));
        assert!(!ssn_impossible("219-09-9999"));
        assert!(ip_impossible("999.1.1.1"));
        assert!(ip_impossible("01.2.3.4"));
        assert!(!ip_impossible("10.0.0.0/8"));
        assert!(!ip_impossible("::ffff:192.0.2.1"));
        assert!(mac_impossible("FF:FF:FF:FF:FF:FF"));
        assert!(!mac_impossible("001a.2b3c.4d5e"));
    }

    #[test]
    fn offsets_are_characters() {
        let text = "Ça va 😀 appelle le 06 12 34 56 78";
        let f = find_with_rules(text).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(text.chars().skip(f[0].start).take(f[0].end - f[0].start).collect::<String>(), "06 12 34 56 78");
    }

    #[test]
    fn name_found_once_is_hidden_everywhere() {
        let text = "Paul called. Tell Paul I said hi.";
        let finds = combine(text, Vec::new(), &[(0, 4, "private_person", 0.74), (18, 22, "private_person", 0.69)]);
        assert_eq!(finds.iter().map(|f| (f.start, f.end)).collect::<Vec<_>>(), vec![(0, 4), (18, 22)]);
    }
}
