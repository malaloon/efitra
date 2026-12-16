//! Recovery words for the App lock: 12 words from the BIP39 lists (as in
//! most crypto wallets), in English, French or Spanish. They stand for 128
//! random bits plus a 4-bit checksum, so a mistyped word is caught before
//! anything is tried.
//!
//! Typing them back: any case, accents optional, and the first 4 letters
//! are enough (every word in each list is unique by its first 4 letters,
//! accents removed).

use sha2::{Digest, Sha256};

const ENGLISH: &str = include_str!("wordlists/english.txt");
const FRENCH: &str = include_str!("wordlists/french.txt");
const SPANISH: &str = include_str!("wordlists/spanish.txt");

pub const WORD_COUNT: usize = 12;
/// The random part behind the words: 128 bits.
pub type Entropy = [u8; 16];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Fr,
    Es,
}

impl Lang {
    pub fn from_code(code: &str) -> Lang {
        match code {
            "fr" => Lang::Fr,
            "es" => Lang::Es,
            _ => Lang::En,
        }
    }
    const ALL: [Lang; 3] = [Lang::En, Lang::Fr, Lang::Es];
}

/// The list as written (accents kept, recomposed for display).
pub fn list(lang: Lang) -> Vec<String> {
    let raw = match lang {
        Lang::En => ENGLISH,
        Lang::Fr => FRENCH,
        Lang::Es => SPANISH,
    };
    raw.lines().map(|w| recompose(w.trim())).filter(|w| !w.is_empty()).collect()
}

/// Lowercase, accents removed: what typed words are compared on.
pub fn normalize(word: &str) -> String {
    word.trim()
        .to_lowercase()
        .chars()
        // The list files write accents as separate combining marks.
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'ç' => 'c',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ñ' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .collect()
}

/// The list files use letter + combining accent; show the usual single
/// accented letters instead.
fn recompose(word: &str) -> String {
    let mut out = String::new();
    for c in word.chars() {
        let combined = match (out.chars().last(), c) {
            (Some(b), '\u{301}') => acute(b),
            (Some(b), '\u{300}') => grave(b),
            (Some('n'), '\u{303}') => Some('ñ'),
            _ => None,
        };
        match combined {
            Some(a) => {
                out.pop();
                out.push(a);
            }
            None => out.push(c),
        }
    }
    out
}

fn acute(c: char) -> Option<char> {
    Some(match c {
        'a' => 'á',
        'e' => 'é',
        'i' => 'í',
        'o' => 'ó',
        'u' => 'ú',
        _ => return None,
    })
}

fn grave(c: char) -> Option<char> {
    Some(match c {
        'a' => 'à',
        'e' => 'è',
        'u' => 'ù',
        _ => return None,
    })
}

/// Position of a typed word in a list: the exact word, or the only word
/// with the same first 4 letters.
fn find(normalized_list: &[String], typed: &str) -> Option<usize> {
    let t = normalize(typed);
    if t.is_empty() {
        return None;
    }
    if let Some(i) = normalized_list.iter().position(|w| *w == t) {
        return Some(i);
    }
    if t.chars().count() < 4 {
        return None;
    }
    let prefix: String = t.chars().take(4).collect();
    let mut hits = normalized_list.iter().enumerate().filter(|(_, w)| w.starts_with(&prefix));
    match (hits.next(), hits.next()) {
        (Some((i, _)), None) => Some(i),
        _ => None,
    }
}

fn normalized(lang: Lang) -> Vec<String> {
    list(lang).iter().map(|w| normalize(w)).collect()
}

fn checksum_bits(entropy: &Entropy) -> u16 {
    (Sha256::digest(entropy)[0] >> 4) as u16
}

/// 12 word positions for these 128 bits (+ 4 checksum bits).
fn indices(entropy: &Entropy) -> [usize; WORD_COUNT] {
    // 132 bits read 11 at a time.
    let mut bits: Vec<bool> = entropy.iter().flat_map(|b| (0..8).rev().map(move |i| b >> i & 1 == 1)).collect();
    let cs = checksum_bits(entropy);
    bits.extend((0..4).rev().map(|i| cs >> i & 1 == 1));
    let mut out = [0usize; WORD_COUNT];
    for (n, chunk) in bits.chunks(11).enumerate() {
        out[n] = chunk.iter().fold(0, |acc, &b| acc << 1 | b as usize);
    }
    out
}

pub fn new_entropy() -> Result<Entropy, String> {
    let mut e = [0u8; 16];
    getrandom::getrandom(&mut e).map_err(|e| e.to_string())?;
    Ok(e)
}

/// The 12 words for these bits, in this language.
pub fn words(entropy: &Entropy, lang: Lang) -> Vec<String> {
    let l = list(lang);
    indices(entropy).iter().map(|&i| l[i].clone()).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not 12 words.
    Count,
    /// This word (1-based position) isn't in any list.
    Unknown(usize),
    /// All words are known but the checksum fails: one is wrong.
    Checksum,
}

/// The 128 bits behind 12 typed words, whatever list they come from.
pub fn parse(typed: &[String]) -> Result<Entropy, ParseError> {
    if typed.len() != WORD_COUNT {
        return Err(ParseError::Count);
    }
    let mut first_unknown = None;
    let mut found_all = false;
    for lang in Lang::ALL {
        let list = normalized(lang);
        let found: Vec<Option<usize>> = typed.iter().map(|w| find(&list, w)).collect();
        if let Some(pos) = found.iter().position(|f| f.is_none()) {
            first_unknown = Some(first_unknown.map_or(pos, |p: usize| p.max(pos)));
            continue;
        }
        found_all = true;
        let idx: Vec<usize> = found.into_iter().map(|f| f.unwrap()).collect();
        if let Some(entropy) = from_indices(&idx) {
            return Ok(entropy);
        }
    }
    if found_all {
        Err(ParseError::Checksum)
    } else {
        Err(ParseError::Unknown(first_unknown.unwrap_or(0) + 1))
    }
}

fn from_indices(idx: &[usize]) -> Option<Entropy> {
    let bits: Vec<bool> = idx.iter().flat_map(|&i| (0..11).rev().map(move |b| i >> b & 1 == 1)).collect();
    let mut entropy = [0u8; 16];
    for (n, byte) in entropy.iter_mut().enumerate() {
        *byte = bits[n * 8..n * 8 + 8].iter().fold(0, |acc, &b| acc << 1 | b as u8);
    }
    let cs = bits[128..132].iter().fold(0u16, |acc, &b| acc << 1 | b as u16);
    (cs == checksum_bits(&entropy)).then_some(entropy)
}

/// What the recovery screen needs to mark unknown words as they're typed:
/// every word of the three lists, accents removed.
pub fn all_normalized() -> Vec<String> {
    let mut all: Vec<String> = Lang::ALL.iter().flat_map(|&l| normalized(l)).collect();
    all.sort();
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_bip39_vector() {
        // From the BIP39 test vectors: 0x7f repeated.
        let e = [0x7f; 16];
        assert_eq!(
            words(&e, Lang::En).join(" "),
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        );
        let e = [0x80; 16];
        assert_eq!(
            words(&e, Lang::En).join(" "),
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above"
        );
    }

    #[test]
    fn round_trip_every_language_with_sloppy_typing() {
        for lang in Lang::ALL {
            let e = new_entropy().unwrap();
            let w = words(&e, lang);
            assert_eq!(parse(&w), Ok(e));
            // Upper case, no accents, only the first 4 letters.
            let sloppy: Vec<String> = w.iter().map(|x| normalize(x).chars().take(4).collect::<String>().to_uppercase()).collect();
            assert_eq!(parse(&sloppy), Ok(e), "{lang:?}");
        }
    }

    #[test]
    fn mistakes_are_caught() {
        let e = new_entropy().unwrap();
        let mut w = words(&e, Lang::En);
        assert_eq!(parse(&w[..11]), Err(ParseError::Count));
        w[3] = "zzzzq".into();
        assert_eq!(parse(&w), Err(ParseError::Unknown(4)));
        // A real word in the wrong place: the checksum catches it most of
        // the time (15 times out of 16).
        let mut caught = 0;
        for _ in 0..64 {
            let e = new_entropy().unwrap();
            let mut w = words(&e, Lang::En);
            w.swap(0, 1);
            if w[0] != w[1] && parse(&w) != Ok(e) {
                caught += 1;
            }
        }
        assert!(caught > 48, "caught {caught} of 64");
    }

    #[test]
    fn accents_are_shown_and_optional() {
        let fr = list(Lang::Fr);
        assert!(fr.iter().any(|w| w == "élève"));
        assert_eq!(find(&normalized(Lang::Fr), "ELEVE"), fr.iter().position(|w| w == "élève"));
        let es = list(Lang::Es);
        assert!(es.iter().any(|w| w == "ábaco"));
        assert!(es.iter().all(|w| !w.contains('\u{301}')));
    }
}
