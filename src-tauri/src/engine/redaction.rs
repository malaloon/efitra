//! Private mode's privacy checker: finds personal details in a message and
//! swaps them for stand-ins before it goes to the cloud, checks nothing
//! slipped through, and puts the real details back in the reply.
//!
//! Runs in Efitra itself (2026-11-03): PII-Tracer through ONNX Runtime
//! (engine::pii_tracer) plus the rules (rules.rs), ported from the Python
//! sidecar (removed 2026-11-08) and checked against it.

pub mod rules;
#[cfg(test)]
mod suite;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use super::pii_tracer::PiiTracer;

/// How long a message waits for PII-Tracer when it's sent right after
/// launch, while the model is still loading.
const TRACER_WAIT: std::time::Duration = std::time::Duration::from_secs(180);

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct RedactedItem {
    pub original: String,
    pub placeholder: String,
    pub entity_type: String,
    pub start: usize,
    pub end: usize,
    pub score: f64,
}

#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct RedactResult {
    pub redacted_text: String,
    pub original_text: String,
    pub items: Vec<RedactedItem>,
    pub mapping_id: String,
}

impl RedactResult {
    /// The same result with `start`/`end` counted the way JavaScript
    /// indexes strings (UTF-16 units) rather than in characters, for the
    /// review screen: an emoji is one character here but two units there,
    /// and every one before a find would shift its highlight.
    pub fn for_webview(mut self) -> Self {
        let mut units = Vec::with_capacity(self.original_text.len() + 1);
        let mut at = 0;
        for c in self.original_text.chars() {
            units.push(at);
            at += c.len_utf16();
        }
        units.push(at);
        let unit = |i: usize| units.get(i).copied().unwrap_or(at);
        for item in &mut self.items {
            item.start = unit(item.start);
            item.end = unit(item.end);
        }
        self
    }
}

/// What a redaction found in a message, kept for the check before sending
/// and for putting the details back in the reply.
struct Mapping {
    original_text: String,
    items: Vec<RedactedItem>,
}

/// PII-Tracer, loaded in the background at launch.
enum Tracer {
    Loading,
    Ready(PiiTracer),
    /// Not installed, or it failed to load: Private mode can't send.
    Missing(String),
}

/// `word` in `text` as a whole word: a 2-letter find like "SA" is not
/// exposed by "SAINT" or by the placeholder [PERSON_1]. The review screen
/// hides every whole-word copy, so this is what it guarantees.
fn appears(word: &str, text: &str) -> bool {
    fancy_regex::Regex::new(&format!(r"(?<!\w){}(?!\w)", fancy_regex::escape(word)))
        .ok()
        .and_then(|re| re.is_match(text).ok())
        // A word that can't be looked for counts as present: fail closed.
        .unwrap_or(true)
}

/// The finds as stand-ins: [PERSON_1], [PERSON_2] and so on per type, in
/// the order they appear, and the text with them in place.
fn placeholders(text: &str, finds: &[rules::Found]) -> (String, Vec<RedactedItem>) {
    let chars: Vec<char> = text.chars().collect();
    let mut counters: HashMap<&str, usize> = HashMap::new();
    let mut items = Vec::new();
    let mut redacted = String::new();
    let mut at = 0;
    for f in finds {
        let n = counters.entry(f.entity_type.as_str()).or_insert(0);
        *n += 1;
        let placeholder = format!("[{}_{}]", f.entity_type, n);
        redacted.extend(&chars[at..f.start]);
        redacted.push_str(&placeholder);
        at = f.end;
        items.push(RedactedItem {
            original: chars[f.start..f.end].iter().collect(),
            placeholder,
            entity_type: f.entity_type.clone(),
            start: f.start,
            end: f.end,
            score: f.score,
        });
    }
    redacted.extend(&chars[at..]);
    (redacted, items)
}

/// Reviews kept in memory at once (see `RedactionEngine::mappings`).
const MAX_MAPPINGS: usize = 50;

/// How much checked text PII-Tracer's finds are kept for (see
/// `RedactionEngine::recent`), in characters: several long documents.
const MAX_RECENT_CHARS: usize = 400_000;

/// PII-Tracer's finds in a text, as (start, end, label, score).
type Finds = Vec<(usize, usize, &'static str, f64)>;

pub struct RedactionEngine {
    tracer: Arc<Mutex<Tracer>>,
    tracer_ready: Arc<tokio::sync::Notify>,
    /// mapping_id -> what was found, oldest first: kept in memory until the
    /// message is sent and answered, at most MAX_MAPPINGS (reviews closed
    /// without sending).
    mappings: Mutex<Vec<(String, Mapping)>>,
    /// The last pieces of text PII-Tracer read and what it found in each,
    /// newest (or last reused) last. A new question in a chat often comes
    /// with the same documents' text, and the eye on a Private reply with
    /// the same text: a long document takes PII-Tracer many seconds, so
    /// only what it hasn't read yet is read. Cleared when the app locks.
    recent: Mutex<Vec<(String, Finds)>>,
}

impl RedactionEngine {
    pub fn new() -> Self {
        Self {
            tracer: Arc::new(Mutex::new(Tracer::Loading)),
            tracer_ready: Arc::new(tokio::sync::Notify::new()),
            mappings: Mutex::new(Vec::new()),
            recent: Mutex::new(Vec::new()),
        }
    }

    /// Loads PII-Tracer on a background thread (a few seconds), so the
    /// window opens at once. A message sent meanwhile waits for it.
    pub fn start_loading_tracer(&self) {
        let (tracer, ready) = (self.tracer.clone(), self.tracer_ready.clone());
        std::thread::spawn(move || {
            let loaded = match super::models::pii_tracer_files() {
                None => Tracer::Missing("The privacy checker's model isn't installed.".to_string()),
                Some((model, tokenizer)) => {
                    // Its files are checked while it loads (both take
                    // seconds): it's only used once they're known unchanged.
                    let dir = model.parent().map(|d| d.to_path_buf());
                    let check = std::thread::spawn(move || dir.map(|d| super::models::changed_pii_tracer_files(&d)).unwrap_or_default());
                    let load = PiiTracer::load(&model, &tokenizer);
                    match check.join() {
                        Ok(changed) if changed.is_empty() => match load {
                            Ok(t) => Tracer::Ready(t),
                            Err(e) => Tracer::Missing(format!("The privacy checker's model couldn't load: {e}")),
                        },
                        Ok(changed) => {
                            // Closed first: Windows won't delete an open file.
                            drop(load);
                            for path in changed {
                                let _ = std::fs::remove_file(path);
                            }
                            Tracer::Missing(super::models::PII_TRACER_CHANGED.to_string())
                        }
                        Err(_) => Tracer::Missing("The privacy checker's files couldn't be checked.".to_string()),
                    }
                }
            };
            if let Tracer::Missing(e) = &loaded {
                eprintln!("PII-Tracer: {e}");
            }
            *tracer.lock().unwrap() = loaded;
            ready.notify_waiters();
        });
    }

    /// PII-Tracer was missing at launch and the first-run download has
    /// brought it since: loads it now, no restart needed.
    fn load_if_downloaded(&self) {
        let missing = matches!(*self.tracer.lock().unwrap(), Tracer::Missing(_));
        if missing && super::models::pii_tracer_files().is_some() {
            *self.tracer.lock().unwrap() = Tracer::Loading;
            self.start_loading_tracer();
        }
    }

    /// Waits for PII-Tracer to finish loading, up to TRACER_WAIT.
    async fn wait_for_tracer(&self) {
        let deadline = tokio::time::Instant::now() + TRACER_WAIT;
        loop {
            let notified = self.tracer_ready.notified();
            if !matches!(*self.tracer.lock().unwrap(), Tracer::Loading) {
                return;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return;
            }
        }
    }

    /// PII-Tracer's finds in `text` as (start, end, label, score), read
    /// piece by piece when `pieces` joined is `text` (otherwise as one
    /// piece). A piece read before is answered from `recent`.
    ///
    /// Private mode sends two pieces: the message, then all the documents'
    /// text. Not one per passage: PII-Tracer reads context, and a passage
    /// read alone lost finds (a name in a file name, health details) in
    /// the 2026-12-14 check (suite::pieces_hide_everything_the_whole_text_hides).
    async fn tracer_finds(&self, text: &str, pieces: &[String]) -> Result<Finds, String> {
        let whole = [text.to_string()];
        let pieces = if !pieces.is_empty() && pieces.concat() == text { pieces } else { &whole[..] };
        let mut finds = Finds::new();
        let mut offset = 0;
        for piece in pieces {
            if !piece.trim().is_empty() {
                let kept = self.kept_finds(piece);
                let found = match kept {
                    Some(f) => f,
                    None => {
                        let f = self.run_tracer(piece).await?;
                        self.keep_finds(piece, &f);
                        f
                    }
                };
                finds.extend(found.into_iter().map(|(s, e, l, sc)| (s + offset, e + offset, l, sc)));
            }
            offset += piece.chars().count();
        }
        Ok(finds)
    }

    /// The finds kept for `piece`, marked as just used.
    fn kept_finds(&self, piece: &str) -> Option<Finds> {
        let mut recent = self.recent.lock().unwrap();
        let at = recent.iter().position(|(t, _)| t == piece)?;
        let entry = recent.remove(at);
        let finds = entry.1.clone();
        recent.push(entry);
        Some(finds)
    }

    fn keep_finds(&self, piece: &str, finds: &Finds) {
        let mut recent = self.recent.lock().unwrap();
        recent.retain(|(t, _)| t != piece);
        recent.push((piece.to_string(), finds.clone()));
        let mut size: usize = recent.iter().map(|(t, _)| t.len()).sum();
        while size > MAX_RECENT_CHARS && recent.len() > 1 {
            size -= recent.remove(0).0.len();
        }
    }

    /// Forgets the pieces kept for `tracer_finds` (the app was locked).
    pub fn forget_recent_checks(&self) {
        self.recent.lock().unwrap().clear();
    }

    async fn run_tracer(&self, text: &str) -> Result<Finds, String> {
        self.load_if_downloaded();
        self.wait_for_tracer().await;
        let (tracer, text) = (self.tracer.clone(), text.to_string());
        tokio::task::spawn_blocking(move || match &mut *tracer.lock().unwrap() {
            Tracer::Ready(t) => Ok(t
                .detect(&text)?
                .into_iter()
                .map(|s| (s.start, s.end, s.label, s.score as f64))
                .collect()),
            Tracer::Loading => Err("The privacy checker is still starting. Try again in a moment.".to_string()),
            // Without it names and other details would go through unseen:
            // nothing is sent rather than a message checked by the rules only.
            Tracer::Missing(e) => Err(super::setup::private_waiting_message().unwrap_or_else(|| e.clone())),
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn redact(&self, text: &str) -> Result<RedactResult, Box<dyn std::error::Error>> {
        self.redact_in_pieces(text, &[]).await
    }

    /// `redact`, with PII-Tracer reading `text` in `pieces` (see
    /// `tracer_finds`); the rules still read the whole text.
    pub async fn redact_in_pieces(&self, text: &str, pieces: &[String]) -> Result<RedactResult, Box<dyn std::error::Error>> {
        let tracer = self.tracer_finds(text, pieces).await?;
        let finds = rules::combine(text, rules::find_with_rules(text)?, &tracer);
        let (redacted_text, items) = placeholders(text, &finds);
        let mapping_id = uuid::Uuid::new_v4().to_string();
        let mut mappings = self.mappings.lock().unwrap();
        if mappings.len() >= MAX_MAPPINGS {
            mappings.remove(0);
        }
        mappings.push((mapping_id.clone(), Mapping { original_text: text.to_string(), items: items.clone() }));
        drop(mappings);
        Ok(RedactResult { redacted_text, original_text: text.to_string(), items, mapping_id })
    }

    /// True only if `mapping_id` came from redacting exactly
    /// `original_text`, and every find not in `released` (placeholders the
    /// user chose to leave visible) is absent from `sent_text`. So even a
    /// bug in the review screen can't send a detected detail by mistake.
    /// Anything unknown is `false`: a fail-closed gate before the cloud.
    pub async fn verify_mapping(
        &self,
        mapping_id: &str,
        original_text: &str,
        sent_text: &str,
        released: &[String],
    ) -> bool {
        let mappings = self.mappings.lock().unwrap();
        let Some((_, entry)) = mappings.iter().find(|(id, _)| id == mapping_id) else { return false };
        if entry.original_text != original_text {
            return false;
        }
        // The same words released in one place may rightly appear elsewhere.
        let released_text: Vec<&str> = entry
            .items
            .iter()
            .filter(|i| released.contains(&i.placeholder))
            .map(|i| i.original.as_str())
            .collect();
        entry.items.iter().all(|item| {
            released.contains(&item.placeholder)
                || released_text.contains(&item.original.as_str())
                || !appears(&item.original, sent_text)
        })
    }

    /// The reply with the real details back in place of the stand-ins.
    pub async fn deanonymize(
        &self,
        mapping_id: &str,
        text: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mappings = self.mappings.lock().unwrap();
        let mut text = text.to_string();
        for item in mappings.iter().find(|(id, _)| id == mapping_id).map(|(_, m)| m.items.as_slice()).unwrap_or_default() {
            text = text.replace(&item.placeholder, &item.original);
        }
        Ok(text)
    }

    /// Drops what was found for `mapping_id` (its message was answered).
    pub fn forget(&self, mapping_id: &str) {
        self.mappings.lock().unwrap().retain(|(id, _)| id != mapping_id);
    }

    /// Whether Private mode can check messages: PII-Tracer loaded (or
    /// still loading, which a message waits for).
    pub fn checker_ready(&self) -> bool {
        !matches!(*self.tracer.lock().unwrap(), Tracer::Missing(_)) || super::models::pii_tracer_files().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine with PII-Tracer loaded (the dev model folder).
    async fn engine() -> RedactionEngine {
        let engine = RedactionEngine::new();
        engine.start_loading_tracer();
        engine.wait_for_tracer().await;
        assert!(engine.checker_ready(), "PII-Tracer isn't in the models folder");
        engine
    }

    /// The review screen slices with these offsets in JavaScript: after
    /// emoji they must still land on the find itself.
    #[test]
    fn webview_offsets_count_utf16_units() {
        let text = "😀 Ask John about it, 🇸🇪 Anna too";
        let chars: Vec<char> = text.chars().collect();
        let find = |word: &str| {
            let start = (0..chars.len()).find(|&i| chars[i..].iter().collect::<String>().starts_with(word)).unwrap();
            RedactedItem {
                original: word.into(),
                placeholder: "[PERSON_1]".into(),
                entity_type: "PERSON".into(),
                start,
                end: start + word.chars().count(),
                score: 1.0,
            }
        };
        let result = RedactResult {
            redacted_text: String::new(),
            original_text: text.into(),
            items: vec![find("John"), find("Anna")],
            mapping_id: String::new(),
        }
        .for_webview();
        let units: Vec<u16> = text.encode_utf16().collect();
        for item in &result.items {
            assert_eq!(String::from_utf16(&units[item.start..item.end]).unwrap(), item.original);
        }
    }

    // Ported from the earlier Python version's tests.
    #[tokio::test]
    #[ignore]
    async fn placeholders_round_trip() {
        let engine = engine().await;
        let msg = "My name is John Smith, call me at 555-123-4567.";
        let r = engine.redact(msg).await.unwrap();
        assert!(!r.redacted_text.contains("John Smith") && !r.redacted_text.contains("555-123-4567"), "{}", r.redacted_text);
        assert_eq!(engine.deanonymize(&r.mapping_id, &r.redacted_text).await.unwrap(), msg);
    }

    #[tokio::test]
    #[ignore]
    async fn mapping_check() {
        let engine = engine().await;
        let msg = "My name is John Smith, call me at 555-123-4567.";
        let r = engine.redact(msg).await.unwrap();
        let check = |id: &str, t: &str, sent: &str, released: &[String]| {
            let engine = &engine;
            let (id, t, sent, released) = (id.to_string(), t.to_string(), sent.to_string(), released.to_vec());
            async move { engine.verify_mapping(&id, &t, &sent, &released).await }
        };
        assert!(check(&r.mapping_id, msg, &r.redacted_text, &[]).await);
        assert!(!check("unknown", msg, &r.redacted_text, &[]).await);
        assert!(!check("", msg, &r.redacted_text, &[]).await);
        assert!(!check(&r.mapping_id, "a different message", &r.redacted_text, &[]).await);
        // The original going out instead of the redacted text is refused.
        assert!(!check(&r.mapping_id, msg, msg, &[]).await);
        // Leaving one find visible is allowed only if the user released it.
        let phone = r.items.iter().find(|i| i.original.contains("555")).unwrap();
        let with_phone = r.redacted_text.replace(&phone.placeholder, &phone.original);
        assert!(!check(&r.mapping_id, msg, &with_phone, &[]).await);
        assert!(check(&r.mapping_id, msg, &with_phone, &[phone.placeholder.clone()]).await);
    }

    #[tokio::test]
    #[ignore]
    async fn released_words_may_appear_elsewhere() {
        let engine = engine().await;
        let msg = "Paul called. Tell Paul I said hi.";
        let r = engine.redact(msg).await.unwrap();
        let pauls: Vec<&RedactedItem> = r.items.iter().filter(|i| i.original == "Paul").collect();
        assert_eq!(pauls.len(), 2);
        let sent = r.redacted_text.replace(&pauls[0].placeholder, "Paul");
        assert!(engine.verify_mapping(&r.mapping_id, msg, &sent, &[pauls[0].placeholder.clone()]).await);
    }

    #[tokio::test]
    async fn the_same_text_reuses_the_last_check() {
        let engine = RedactionEngine::new();
        let msg = "Ask Zoë about it";
        engine.recent.lock().unwrap().push((msg.to_string(), vec![(4, 8, "PERSON", 0.9)]));
        // PII-Tracer isn't loaded here: the kept finds answer.
        let r = engine.redact(msg).await.unwrap();
        assert!(!r.redacted_text.contains("Zoë"), "{}", r.redacted_text);
        // A new review still gets its own mapping.
        assert_ne!(engine.redact(msg).await.unwrap().mapping_id, r.mapping_id);
        engine.forget_recent_checks();
        assert!(engine.recent.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn documents_checked_before_are_not_read_again() {
        let engine = RedactionEngine::new();
        let pieces = vec!["no email?\n\n".to_string(), "--- deck.pdf ---\nMade by Zoë Lee\n".to_string()];
        // PII-Tracer isn't loaded here: both pieces must come from memory.
        engine.keep_finds(&pieces[0], &vec![]);
        engine.keep_finds(&pieces[1], &vec![(25, 32, "PERSON", 0.9)]);
        let text = pieces.concat();
        let r = engine.redact_in_pieces(&text, &pieces).await.unwrap();
        assert!(!r.redacted_text.contains("Zoë Lee"), "{}", r.redacted_text);
        let item = r.items.iter().find(|i| i.original == "Zoë Lee").unwrap();
        let chars: Vec<char> = text.chars().collect();
        assert_eq!(chars[item.start..item.end].iter().collect::<String>(), "Zoë Lee");
    }

    #[test]
    fn kept_finds_stay_under_the_limit() {
        let engine = RedactionEngine::new();
        let big = "x".repeat(MAX_RECENT_CHARS / 2 + 1);
        engine.keep_finds(&format!("a{big}"), &vec![]);
        engine.keep_finds(&format!("b{big}"), &vec![]);
        engine.keep_finds("small", &vec![]);
        let recent = engine.recent.lock().unwrap();
        assert!(recent.iter().all(|(t, _)| !t.starts_with('a')));
        assert!(recent.iter().any(|(t, _)| t == "small"));
    }

    #[test]
    fn stand_ins_are_numbered_per_type() {
        let f = |s, e, t: &str| rules::Found { start: s, end: e, entity_type: t.into(), score: 0.9 };
        let text = "Zoë et Paul, 06 12 34 56 78.";
        let (redacted, items) = placeholders(text, &[f(0, 3, "PERSON"), f(7, 11, "PERSON"), f(13, 27, "PHONE_CUSTOM")]);
        assert_eq!(redacted, "[PERSON_1] et [PERSON_2], [PHONE_CUSTOM_1].");
        assert_eq!(items[0].original, "Zoë");
        assert!(appears("SA", "Banque SA") && !appears("SA", "SAINT and [PERSON_1]"));
    }
}
