// What the review screen hides and what it sends: the detector's finds,
// the local model's suggestions and the user's own hides, merged into one
// list of spans, and the text rebuilt from them. Plain functions, no React,
// so they can be tested on their own.

export interface RedactedItem {
  original: string;
  placeholder: string;
  entity_type: string;
  start: number;
  end: number;
  score: number;
  enabled: boolean;
  manual?: boolean;
}

export interface LlmSuggestion {
  text: string;
  reason: string;
  accepted: boolean;
  /** The user chose to leave it visible: it's no longer marked in the text. */
  dismissed?: boolean;
}

/** Something the user hid themselves; the redaction engine doesn't know it. */
export interface LocalRedaction {
  placeholder: string;
  original: string;
}

export interface Span {
  original: string;
  placeholder: string;
  entityType: string;
  start: number;
  end: number;
  enabled: boolean;
  score: number;
  /** Added by the user (selection or accepted suggestion), not the detector. */
  local: boolean;
  /** Which item or double-check suggestion this is, so its buttons can change it. */
  source: { kind: "item" | "suggestion"; index: number };
  /** A double-check suggestion the user hasn't answered yet. */
  pending?: boolean;
}

export function isWordChar(c: string | undefined): boolean {
  return !!c && /[\p{L}\p{N}]/u.test(c);
}

// Combines redaction items + accepted LLM suggestions + manual selections
// into one overlap-free, position-sorted span list. Overlap-free matters
// once there are three independent sources of spans: without this, two
// overlapping redactions would corrupt the rebuilt text.
export function collectSpans(originalText: string, items: RedactedItem[], suggestions: LlmSuggestion[]): Span[] {
  const candidates: Span[] = items.map((i, index) => ({
    original: i.original,
    placeholder: i.placeholder,
    entityType: i.entity_type,
    start: i.start,
    end: i.end,
    enabled: i.enabled,
    score: i.score,
    local: !!i.manual,
    source: { kind: "item", index },
  }));

  let counter = 0;
  suggestions.forEach((s, index) => {
    if (s.dismissed) return;
    const idx = originalText.indexOf(s.text);
    if (idx < 0) return;
    if (s.accepted) counter++;
    candidates.push({
      original: s.text,
      placeholder: s.accepted ? `[FLAGGED_${counter}]` : "",
      entityType: "FLAGGED",
      start: idx,
      end: idx + s.text.length,
      enabled: s.accepted,
      score: 1,
      local: true,
      source: { kind: "suggestion", index },
      pending: !s.accepted,
    });
  });

  // Hide the same text everywhere it appears as a whole word, not only
  // where it was found or selected: a name the detector caught once (or
  // the user selected once) must not stay readable elsewhere in a long
  // document. It keeps the same placeholder, so it is restored the same way.
  const repeats: Span[] = [];
  for (const c of candidates) {
    if (!c.original.trim()) continue;
    let idx = originalText.indexOf(c.original);
    while (idx >= 0) {
      const end = idx + c.original.length;
      if (idx !== c.start && !isWordChar(originalText[idx - 1]) && !isWordChar(originalText[end])) {
        repeats.push({ ...c, start: idx, end });
      }
      idx = originalText.indexOf(c.original, idx + 1);
    }
  }
  candidates.push(...repeats);

  // Only enabled spans compete for space; keep the earliest-starting,
  // longest one on overlap (mirrors the redaction engine's own overlap resolution).
  const enabled = candidates.filter((c) => c.enabled).sort((a, b) => a.start - b.start || b.end - a.end);
  const kept: Span[] = [];
  for (const c of enabled) {
    if (kept.some((k) => c.start < k.end && c.end > k.start)) continue;
    kept.push(c);
  }
  // Disabled spans still render (as struck-through, not redacted) as long
  // as they don't collide with a kept enabled span.
  const disabled = candidates.filter((c) => !c.enabled);
  for (const c of disabled) {
    if (kept.some((k) => c.start < k.end && c.end > k.start)) continue;
    kept.push(c);
  }
  return kept.sort((a, b) => a.start - b.start);
}

/** True if `word` is in `text` as a whole word (not inside a longer one). */
export function containsWord(text: string, word: string): boolean {
  let idx = text.indexOf(word);
  while (idx >= 0) {
    if (!isWordChar(text[idx - 1]) && !isWordChar(text[idx + word.length])) return true;
    idx = text.indexOf(word, idx + 1);
  }
  return false;
}

/** The detector's finds, ticked as they were last time: a find that went to
    the cloud as written was left visible. What the user hid themselves comes
    back as their own items. */
export function restoreChoices(
  text: string,
  found: Omit<RedactedItem, "enabled">[],
  previous: { sent: string; restore: LocalRedaction[] },
): RedactedItem[] {
  const hidden = new Set(previous.restore.map((r) => r.original));
  const items: RedactedItem[] = found.map((i) => ({
    ...i,
    enabled: hidden.has(i.original) || !containsWord(previous.sent, i.original),
  }));
  const covered = new Set(items.filter((i) => i.enabled).map((i) => i.original));
  let count = 0;
  for (const r of previous.restore) {
    if (covered.has(r.original) || !r.original.trim()) continue;
    const start = text.indexOf(r.original);
    if (start < 0) continue;
    covered.add(r.original);
    count++;
    items.push({
      original: r.original,
      placeholder: `[CUSTOM_${count}]`,
      entity_type: "CUSTOM",
      start,
      end: start + r.original.length,
      score: 1,
      enabled: true,
      manual: true,
    });
  }
  return items;
}

export function buildRedactedText(originalText: string, spans: Span[]): string {
  let text = originalText;
  for (const s of [...spans].filter((s) => s.enabled).sort((a, b) => b.start - a.start)) {
    text = text.slice(0, s.start) + s.placeholder + text.slice(s.end);
  }
  return text;
}

/** Everything Send passes on: the text with its stand-ins, the detector's
    finds left visible (`released`), what the user hid themselves, and every
    stand-in sent with its real value. */
export function whatIsSent(originalText: string, items: RedactedItem[], spans: Span[]) {
  const redactedText = buildRedactedText(originalText, spans);
  const released = items.filter((i) => !i.manual && !i.enabled).map((i) => i.placeholder);
  const localRedactions: LocalRedaction[] = spans
    .filter((s) => s.enabled && s.local)
    .map((s) => ({ placeholder: s.placeholder, original: s.original }));
  const restore: LocalRedaction[] = [];
  for (const s of spans) {
    if (s.enabled && !restore.some((r) => r.placeholder === s.placeholder)) {
      restore.push({ placeholder: s.placeholder, original: s.original });
    }
  }
  return { redactedText, released, localRedactions, restore };
}

/** A hide the user added (a selection, or text marked on an image). */
export function customItem(text: string, start: number, number: number): RedactedItem {
  return {
    original: text,
    placeholder: `[CUSTOM_${number}]`,
    entity_type: "CUSTOM",
    start,
    end: start + text.length,
    score: 1,
    enabled: true,
    manual: true,
  };
}

// The local model double-checks long text in parts of about this many
// characters, so each part fits in its memory with room to answer.
const REVIEW_PART_CHARS = 6000;

/** [start, end) ranges: the message, then the documents in parts that end at a line break where possible. */
export function reviewParts(
  textLength: number,
  messageEnd: number,
  docStart: number | null,
  text: string,
): Array<[number, number]> {
  if (docStart === null) return [[0, textLength]];
  const parts: Array<[number, number]> = [];
  if (messageEnd > 0) parts.push([0, messageEnd]);
  let from = docStart;
  while (from < textLength) {
    let to = Math.min(from + REVIEW_PART_CHARS, textLength);
    if (to < textLength) {
      const lineBreak = text.lastIndexOf("\n", to);
      if (lineBreak > from + REVIEW_PART_CHARS / 2) to = lineBreak;
    }
    parts.push([from, to]);
    from = to;
  }
  return parts;
}
