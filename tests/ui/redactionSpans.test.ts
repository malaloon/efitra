// What the Private review screen sends. Run with `pnpm test:ui`
// (Node's own test runner, no extra dependency).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  collectSpans,
  containsWord,
  restoreChoices,
  reviewParts,
  whatIsSent,
  type LlmSuggestion,
  type RedactedItem,
} from "../../src/components/escalation/redactionSpans.ts";
import { forgetReviews, keepReview, keptReview } from "../../src/lib/reviewCache.ts";

function item(text: string, original: string, placeholder: string, extra: Partial<RedactedItem> = {}): RedactedItem {
  const start = text.indexOf(original);
  return { original, placeholder, entity_type: "PERSON", start, end: start + original.length, score: 0.9, enabled: true, ...extra };
}

test("a name found once is hidden everywhere it appears as a word", () => {
  const text = "Paul called. Tell Paul that Paula is here.";
  const items = [item(text, "Paul", "[PERSON_1]")];
  const sent = whatIsSent(text, items, collectSpans(text, items, []));
  assert.equal(sent.redactedText, "[PERSON_1] called. Tell [PERSON_1] that Paula is here.");
});

test("a find the user unticks is sent as written and listed as released", () => {
  const text = "Paul lives in Lyon.";
  const items = [item(text, "Paul", "[PERSON_1]"), item(text, "Lyon", "[LOCATION_1]", { enabled: false })];
  const sent = whatIsSent(text, items, collectSpans(text, items, []));
  assert.equal(sent.redactedText, "[PERSON_1] lives in Lyon.");
  assert.deepEqual(sent.released, ["[LOCATION_1]"]);
  assert.deepEqual(sent.restore, [{ placeholder: "[PERSON_1]", original: "Paul" }]);
});

test("overlapping hides never leave part of a value readable", () => {
  const text = "Account FR7630006000011234567890189 is mine.";
  const iban = "FR7630006000011234567890189";
  const items = [
    item(text, iban, "[IBAN_CODE_1]"),
    item(text, "30006000011234", "[CUSTOM_1]", { manual: true }),
  ];
  const sent = whatIsSent(text, items, collectSpans(text, items, []));
  assert.equal(sent.redactedText, "Account [IBAN_CODE_1] is mine.");
  assert.ok(!sent.redactedText.includes("0006"));
});

test("an accepted suggestion is hidden and counted as the user's own", () => {
  const text = "I go to church every Sunday.";
  const suggestions: LlmSuggestion[] = [{ text: "church", reason: "religion", accepted: true }];
  const sent = whatIsSent(text, [], collectSpans(text, [], suggestions));
  assert.equal(sent.redactedText, "I go to [FLAGGED_1] every Sunday.");
  assert.deepEqual(sent.localRedactions, [{ placeholder: "[FLAGGED_1]", original: "church" }]);
});

test("a suggestion not yet answered stays visible but marked", () => {
  const text = "I go to church every Sunday.";
  const suggestions: LlmSuggestion[] = [{ text: "church", reason: "religion", accepted: false }];
  const spans = collectSpans(text, [], suggestions);
  assert.equal(whatIsSent(text, [], spans).redactedText, text);
  assert.equal(spans.filter((s) => s.pending).length, 1);
});

test("reviewing again starts from last time's choices", () => {
  const text = "Paul paid Marie 50 EUR.";
  const found = [
    { ...item(text, "Paul", "[PERSON_1]") },
    { ...item(text, "Marie", "[PERSON_2]") },
  ].map(({ enabled: _enabled, ...rest }) => rest);
  // Last time: Paul hidden, Marie left visible, and "50 EUR" hidden by hand.
  const items = restoreChoices(text, found, {
    sent: "[PERSON_1] paid Marie [CUSTOM_1].",
    restore: [
      { placeholder: "[PERSON_1]", original: "Paul" },
      { placeholder: "[CUSTOM_1]", original: "50 EUR" },
    ],
  });
  assert.deepEqual(
    items.map((i) => [i.original, i.enabled, !!i.manual]),
    [
      ["Paul", true, false],
      ["Marie", false, false],
      ["50 EUR", true, true],
    ],
  );
});

test("whole words only", () => {
  assert.ok(containsWord("Tell Paul hi", "Paul"));
  assert.ok(!containsWord("Paula said hi", "Paul"));
  assert.ok(containsWord("Inès, oui", "Inès"));
});

test("long documents are double-checked in parts that end at a line break", () => {
  const message = "Question?";
  const doc = ("line of text\n").repeat(1000);
  const text = `${message}\n\n${doc}`;
  const parts = reviewParts(text.length, message.length, message.length + 2, text);
  assert.deepEqual(parts[0], [0, message.length]);
  // Every character of the documents is in exactly one part.
  for (let i = 1; i < parts.length; i++) {
    assert.equal(parts[i][0], i === 1 ? message.length + 2 : parts[i - 1][1]);
    if (i < parts.length - 1) assert.equal(text[parts[i][1]], "\n");
  }
  assert.equal(parts[parts.length - 1][1], text.length);
  assert.deepEqual(reviewParts(9, 9, null, "Question?"), [[0, 9]]);
});

// Private mode keeps the double-check per part: a new question about the
// same document must cut the document into the same parts.
test("a new question cuts the same document into the same parts", () => {
  const doc = "--- deck.pdf (whole document) ---\n" + Array.from({ length: 400 }, (_, i) => `Slide ${i}: notes by Eddie Lee`).join("\n");
  const partsOf = (message: string) => {
    const text = `${message}\n\n${doc}`;
    const docStart = message.length + 2;
    return reviewParts(text.length, message.length, docStart, text).slice(1).map(([a, b]) => text.slice(a, b));
  };
  const first = partsOf("who made this deck?");
  assert.ok(first.length > 1);
  assert.deepEqual(partsOf("no email?"), first);
});

test("a part checked before is kept, the oldest go first", () => {
  forgetReviews();
  keepReview("part one", [{ text: "Eddie Lee", reason: "name" }]);
  keepReview("part two", []);
  assert.deepEqual(keptReview("part one"), [{ text: "Eddie Lee", reason: "name" }]);
  assert.deepEqual(keptReview("part two"), []);
  assert.equal(keptReview("part three"), null);
  for (let i = 0; i < 60; i++) keepReview(`filler ${i}`, []);
  assert.equal(keptReview("part one"), null);
  forgetReviews();
  assert.equal(keptReview("filler 59"), null);
});
