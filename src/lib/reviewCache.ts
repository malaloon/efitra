// The local model's double-check of a Private question, kept per part, for
// the exact text of that part and the exact words hidden in it. A part
// checked before (the same document part for a new question in the chat,
// or the eye on a reply) is then
// answered at once instead of waiting for the model. In memory only, and
// forgotten when the app locks.

export interface ReviewSuggestion {
  text: string;
  reason: string;
}

// Parts kept: several questions' worth (a question is checked in parts of
// about 6,000 characters, up to about 8 of them).
const MAX_KEPT = 40;
const kept: Array<{ text: string; suggestions: ReviewSuggestion[] }> = [];

export function keptReview(text: string): ReviewSuggestion[] | null {
  return kept.find((k) => k.text === text)?.suggestions ?? null;
}

export function keepReview(text: string, suggestions: ReviewSuggestion[]) {
  const at = kept.findIndex((k) => k.text === text);
  if (at >= 0) kept.splice(at, 1);
  if (kept.length >= MAX_KEPT) kept.shift();
  kept.push({ text, suggestions });
}

export function forgetReviews() {
  kept.length = 0;
}
