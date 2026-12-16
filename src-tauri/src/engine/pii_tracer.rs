//! PII-Tracer, the redaction model, run in-process through ONNX Runtime.
//!
//! A port of PII-Tracer's Python code: same overlapping windows, same
//! tokenizer, same constrained BIOES Viterbi decoder, so it finds exactly
//! what the Python model finds (checked before the Python version was
//! removed).
//! The ONNX file holds the encoder and the tag head only; tokenizing and
//! decoding happen here.

use std::path::Path;

use ort::ep;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

/// The model reads at most 4096 tokens; longer text is scanned in
/// overlapping windows so a detail on a window edge is still seen whole.
/// Measured in characters, like the Python version. Number-heavy text
/// (one token per digit) can pass 4096 tokens before 8000 characters: the
/// tokenizer then cuts the window, and the next one starts where the model
/// stopped reading instead (see `detect`).
const WINDOW_CHARS: usize = 8000;
const OVERLAP_CHARS: usize = 400;

/// The checkpoint's types, in its label order.
const PII_TYPES: [&str; 9] = [
    "private_person",
    "private_email",
    "private_phone",
    "private_address",
    "private_url",
    "private_date",
    "account_number",
    "secret",
    "other_pii",
];
/// O, then B/I/E/S for each type: 37 labels.
const NUM_LABELS: usize = 1 + 4 * PII_TYPES.len();
const B: usize = 0;
const I: usize = 1;
const E: usize = 2;
const S: usize = 3;

fn label(pii_type: usize, tag: usize) -> usize {
    1 + 4 * pii_type + tag
}

/// (type, tag) of a label, None for O.
fn split_label(idx: usize) -> Option<(usize, usize)> {
    (idx > 0).then(|| ((idx - 1) / 4, (idx - 1) % 4))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    /// Character offsets into the text passed to `detect`.
    pub start: usize,
    pub end: usize,
    pub label: &'static str,
    pub score: f32,
}

pub struct PiiTracer {
    _env: ort::environment::Environment,
    session: Session,
    tokenizer: Tokenizer,
    transitions: Vec<f32>,
}

impl PiiTracer {
    /// `model` is the .onnx file (its weights sit next to it), `tokenizer`
    /// the checkpoint's tokenizer.json, which also sets the 4096-token cut.
    pub fn load(model: &Path, tokenizer: &Path) -> Result<Self, String> {
        // No arena: memory goes back to the system after each run instead
        // of staying reserved. Measured on the 8-bit model: 0.57 GB in use
        // between runs instead of 1.23, for about 20% more time per run.
        let env = super::onnx_env()?;
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_execution_providers([ep::CPU::default().with_arena_allocator(false).build()])
            .map_err(|e| e.to_string())?
            .commit_from_file(model)
            .map_err(|e| format!("PII-Tracer model: {e}"))?;
        let tokenizer = Tokenizer::from_file(tokenizer).map_err(|e| format!("PII-Tracer tokenizer: {e}"))?;
        // The checkpoint's Viterbi biases are both 0, so legal transitions
        // all score 0.
        Ok(Self { _env: env, session, tokenizer, transitions: transition_scores(0.0, 0.0) })
    }

    /// Every span found in `text`, windows included, in character offsets.
    pub fn detect(&mut self, text: &str) -> Result<Vec<Span>, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut found = Vec::new();
        let mut start = 0;
        loop {
            let end = (start + WINDOW_CHARS).min(chars.len());
            let chunk: String = chars[start..end].iter().collect();
            let (spans, read) = self.predict(&chunk)?;
            for mut s in spans {
                s.start += start;
                s.end += start;
                found.push(s);
            }
            if start + read >= chars.len() {
                return Ok(found);
            }
            start = next_window(start, read, end - start);
        }
    }

    /// One window: tokenize, run the model, decode. Also returns how many
    /// characters of `chunk` the model read: all of them, unless the
    /// tokenizer cut the window at its token limit.
    fn predict(&mut self, chunk: &str) -> Result<(Vec<Span>, usize), String> {
        let enc = self.tokenizer.encode_char_offsets(chunk, true).map_err(|e| e.to_string())?;
        let len = chunk.chars().count();
        let read = if enc.get_overflowing().is_empty() {
            len
        } else {
            enc.get_offsets().iter().map(|&(_, end)| end).max().unwrap_or(0)
        };
        let ids: Vec<i64> = enc.get_ids().iter().map(|&i| i as i64).collect();
        if ids.is_empty() {
            return Ok((Vec::new(), len));
        }
        let n = ids.len();
        let input_ids = Tensor::from_array(([1usize, n], ids)).map_err(|e| e.to_string())?;
        let mask = Tensor::from_array(([1usize, n], vec![1i64; n])).map_err(|e| e.to_string())?;
        let outputs = self
            .session
            .run(ort::inputs!["input_ids" => input_ids, "attention_mask" => mask])
            .map_err(|e| format!("PII-Tracer run: {e}"))?;
        let (_, logits) = outputs["logits"].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        let path = viterbi(logits, n, &self.transitions);
        let chars: Vec<char> = chunk.chars().collect();
        Ok((strip_whitespace(&chars, path_to_spans(&path, logits, enc.get_offsets())), read))
    }
}

/// Where the window after one starting at `start` begins, given that the
/// model read `read` of its `len` characters. A full window steps by
/// WINDOW_CHARS - OVERLAP_CHARS, as before; a cut one restarts OVERLAP_CHARS
/// before the cut, so the text past the cut is read too (no overlap if the
/// model read very little, so a window always moves on by a fair amount).
fn next_window(start: usize, read: usize, len: usize) -> usize {
    let step = if read >= len {
        WINDOW_CHARS - OVERLAP_CHARS
    } else if read > 2 * OVERLAP_CHARS {
        read - OVERLAP_CHARS
    } else {
        read
    };
    start + step.max(1)
}

/// [from * NUM_LABELS + to] scores of the legal BIOES transitions, -inf for
/// the others; `b_bias` is added on entering a B state, `e_bias` on leaving
/// an E state.
fn transition_scores(b_bias: f32, e_bias: f32) -> Vec<f32> {
    let n = NUM_LABELS;
    let mut legal = vec![false; n * n];
    let mut end_states = vec![0]; // a span can end on O, E-*, S-*
    let mut begin_states = vec![0]; // valid after a boundary: O, B-*, S-*
    for t in 0..PII_TYPES.len() {
        let (b, i, e, s) = (label(t, B), label(t, I), label(t, E), label(t, S));
        end_states.extend([e, s]);
        begin_states.extend([b, s]);
        legal[b * n + i] = true;
        legal[b * n + e] = true;
        legal[i * n + i] = true;
        legal[i * n + e] = true;
    }
    for &from in &end_states {
        for &to in &begin_states {
            legal[from * n + to] = true;
        }
    }
    let mut scores: Vec<f32> = legal.iter().map(|&ok| if ok { 0.0 } else { f32::NEG_INFINITY }).collect();
    for t in 0..PII_TYPES.len() {
        let (b, e) = (label(t, B), label(t, E));
        for from in 0..n {
            if scores[from * n + b] > f32::NEG_INFINITY {
                scores[from * n + b] += b_bias;
            }
        }
        for to in 0..n {
            if scores[e * n + to] > f32::NEG_INFINITY {
                scores[e * n + to] += e_bias;
            }
        }
    }
    scores
}

/// Best legal label path through `logits` ([tokens * NUM_LABELS]).
fn viterbi(logits: &[f32], tokens: usize, trans: &[f32]) -> Vec<usize> {
    let n = NUM_LABELS;
    let can_start = |l: usize| matches!(split_label(l), None | Some((_, B)) | Some((_, S)));
    let can_end = |l: usize| matches!(split_label(l), None | Some((_, E)) | Some((_, S)));

    let mut scores: Vec<f32> = (0..n)
        .map(|l| if can_start(l) { logits[l] } else { f32::NEG_INFINITY })
        .collect();
    let mut back = vec![0usize; tokens * n];
    for t in 1..tokens {
        let mut next = vec![f32::NEG_INFINITY; n];
        for to in 0..n {
            // First best wins on ties, like torch.max.
            let (mut best, mut best_from) = (f32::NEG_INFINITY, 0);
            for from in 0..n {
                let s = scores[from] + trans[from * n + to];
                if s > best {
                    best = s;
                    best_from = from;
                }
            }
            next[to] = logits[t * n + to] + best;
            back[t * n + to] = best_from;
        }
        scores = next;
    }
    let mut last = 0;
    let mut best = f32::NEG_INFINITY;
    for l in 0..n {
        let s = if can_end(l) { scores[l] } else { f32::NEG_INFINITY };
        if s > best {
            best = s;
            last = l;
        }
    }
    let mut path = vec![last];
    for t in (1..tokens).rev() {
        path.push(back[t * n + path[path.len() - 1]]);
    }
    path.reverse();
    path
}

fn sigmoid(x: f64) -> f32 {
    (1.0 / (1.0 + (-x).exp())) as f32
}

fn path_to_spans(path: &[usize], logits: &[f32], offsets: &[(usize, usize)]) -> Vec<Span> {
    let n = NUM_LABELS;
    let mut spans = Vec::new();
    let mut t = 0;
    while t < path.len() {
        let (start, end) = offsets[t];
        match split_label(path[t]) {
            Some((ty, S)) => {
                if start < end {
                    let score = sigmoid(logits[t * n + path[t]] as f64);
                    spans.push(Span { start, end, label: PII_TYPES[ty], score });
                }
                t += 1;
            }
            Some((ty, B)) => {
                let mut span_end = end;
                let mut token_scores = vec![logits[t * n + path[t]] as f64];
                t += 1;
                while t < path.len() {
                    match split_label(path[t]) {
                        Some((inner, tag)) if inner == ty && (tag == I || tag == E) => {
                            span_end = offsets[t].1;
                            token_scores.push(logits[t * n + path[t]] as f64);
                            t += 1;
                            if tag == E {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if start < span_end {
                    let mean = token_scores.iter().sum::<f64>() / token_scores.len() as f64;
                    spans.push(Span { start, end: span_end, label: PII_TYPES[ty], score: sigmoid(mean) });
                }
            }
            _ => t += 1,
        }
    }
    spans
}

/// Tokens carry the space before a word, so a span can start one character
/// early; trim spaces, tabs and newlines at both ends.
fn strip_whitespace(chars: &[char], spans: Vec<Span>) -> Vec<Span> {
    let blank = |c: char| matches!(c, ' ' | '\t' | '\n');
    spans
        .into_iter()
        .filter_map(|mut s| {
            while s.start < s.end && blank(chars[s.start]) {
                s.start += 1;
            }
            while s.end > s.start && blank(chars[s.end - 1]) {
                s.end -= 1;
            }
            (s.start < s.end).then_some(s)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legal_transitions() {
        let trans = transition_scores(0.0, 0.0);
        let at = |from: usize, to: usize| trans[from * NUM_LABELS + to];
        let person = 0;
        assert_eq!(at(label(person, B), label(person, I)), 0.0);
        assert_eq!(at(label(person, I), label(person, E)), 0.0);
        assert_eq!(at(0, label(person, S)), 0.0);
        // A span can't switch type midway or end on B.
        assert_eq!(at(label(person, B), label(1, I)), f32::NEG_INFINITY);
        assert_eq!(at(label(person, B), 0), f32::NEG_INFINITY);
    }

    #[test]
    fn windows_restart_where_the_model_stopped() {
        // Read in full: same step as before the fix.
        assert_eq!(next_window(0, WINDOW_CHARS, WINDOW_CHARS), WINDOW_CHARS - OVERLAP_CHARS);
        // Cut at 4,500 characters: restart 400 before the cut.
        assert_eq!(next_window(7600, 4500, WINDOW_CHARS), 7600 + 4500 - OVERLAP_CHARS);
        // Hardly anything read: no overlap, but still moves on.
        assert_eq!(next_window(100, 300, WINDOW_CHARS), 400);
        assert_eq!(next_window(100, 0, WINDOW_CHARS), 101);
    }

    #[test]
    fn decodes_a_two_token_name() {
        // "Hi John Smith": O, B-person, E-person.
        let mut logits = vec![-5.0f32; 3 * NUM_LABELS];
        logits[0] = 5.0;
        logits[NUM_LABELS + label(0, B)] = 5.0;
        logits[2 * NUM_LABELS + label(0, E)] = 5.0;
        let path = viterbi(&logits, 3, &transition_scores(0.0, 0.0));
        let spans = path_to_spans(&path, &logits, &[(0, 2), (2, 7), (7, 13)]);
        let chars: Vec<char> = "Hi John Smith".chars().collect();
        let spans = strip_whitespace(&chars, spans);
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end, spans[0].label), (3, 13, "private_person"));
    }
}
