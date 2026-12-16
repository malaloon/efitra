import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { keepReview, keptReview, type ReviewSuggestion } from "../../lib/reviewCache";
import { restoreChoices, reviewParts, type LlmSuggestion, type LocalRedaction, type RedactedItem } from "./redactionSpans";

// The checks run before the review screen, in order. The local model's
// double-check runs after it opens (see runReview).
export type Step = "read" | "detect";

/**
 * The checks behind the review screen: read the chat's selected documents,
 * find the personal details, then let the local model double-check
 * everything, part by part, while the user reviews. Starts again when the
 * message changes; closing the review stops the double-check.
 */
export function useRedactionChecks(
  message: string,
  conversationId: string | null,
  previous: { sent: string; restore: LocalRedaction[] } | undefined,
) {
  const [items, setItems] = useState<RedactedItem[]>([]);
  const [suggestions, setSuggestions] = useState<LlmSuggestion[]>([]);
  const [mappingId, setMappingId] = useState("");
  const [loading, setLoading] = useState(true);
  const [step, setStep] = useState<Step>("read");
  const [reviewPart, setReviewPart] = useState<{ done: number; total: number } | null>(null);
  // Parts of the double-check that ran out of time or failed.
  const [skippedParts, setSkippedParts] = useState(0);
  // Bumped to stop a running double-check (Skip, a new check, closing).
  const reviewRunRef = useRef(0);
  // Set when the personal-details check itself failed. We must not fall
  // through to the review screen then: with no detected items, the
  // "redacted" text would just be the original message.
  const [failed, setFailed] = useState(false);
  const [reviewing, setReviewing] = useState(false);
  // Everything reviewed: the message, then (after a blank line) passages
  // from the chat's selected documents, which start at `docStart`.
  const [originalText, setOriginalText] = useState(message);
  const [docStart, setDocStart] = useState<number | null>(null);
  const [files, setFiles] = useState<string[]>([]);
  // Selected documents that are images.
  const [images, setImages] = useState<Array<{ id: string; filename: string }>>([]);

  useEffect(() => {
    runRedaction();
  }, [message]);

  // Closing the review stops the double-check.
  useEffect(() => () => {
    reviewRunRef.current++;
  }, []);

  async function runRedaction() {
    setLoading(true);
    setFailed(false);
    setItems([]);
    setSuggestions([]);
    setMappingId("");
    setStep("read");
    setReviewPart(null);
    setSkippedParts(0);
    reviewRunRef.current++;
    setReviewing(false);
    try {
      // If the documents can't be read, fail rather than quietly send the
      // message without them.
      const docs = await invoke<{ files: string[]; images: Array<{ id: string; filename: string }>; text: string }>(
        "private_mode_documents",
        { message, conversationId },
      );
      const withDocs = docs.text.trim() !== "";
      const text = withDocs ? `${message}\n\n${docs.text}` : message;
      setOriginalText(text);
      setDocStart(withDocs ? message.length + 2 : null);
      setFiles(docs.files);
      setImages(docs.images);

      setStep("detect");
      const result = await invoke<{
        redacted_text: string;
        original_text: string;
        items: Array<{
          original: string;
          placeholder: string;
          entity_type: string;
          start: number;
          end: number;
          score: number;
        }>;
        mapping_id: string;
      }>("redact_preview", {
        text,
        // Read as the message, then the documents: the documents' text is
        // often the same for the next question, and then isn't read again.
        pieces: withDocs ? [`${message}\n\n`, docs.text] : null,
      });

      setItems(
        previous
          ? restoreChoices(text, result.items, previous)
          : result.items.map((i) => ({ ...i, enabled: true })),
      );
      setMappingId(result.mapping_id);

      // The review screen opens now; the local model's double-check
      // fills in "Possibly missed" underneath, part by part. A part it
      // already checked (the same document part for a new question, or the
      // eye on a reply) is answered from memory.
      setLoading(false);
      runReview(text, result.items, withDocs ? message.length + 2 : null);
    } catch (err) {
      console.error("Redaction failed:", err);
      setFailed(true);
    } finally {
      setLoading(false);
    }
  }

  // The local model double-checks everything, the documents in parts: it
  // also flags sensitive mentions (religion, health…) that the detector
  // doesn't hide, for the user to tick. The user can send meanwhile.
  // `fresh`: check every part again, even one kept from before.
  async function runReview(
    text: string,
    found: Array<{ placeholder: string; start: number; end: number }>,
    docsFrom: number | null,
    fresh = false,
  ) {
    const run = ++reviewRunRef.current;
    const parts = reviewParts(text.length, message.length, docsFrom, text);
    setReviewing(true);
    for (let p = 0; p < parts.length; p++) {
      if (reviewRunRef.current !== run) return;
      setReviewPart({ done: p, total: parts.length });
      const [from, to] = parts[p];
      const partText = text.slice(from, to);
      const hidden = found.filter((i) => i.start >= from && i.end <= to).sort((a, b) => b.start - a.start);
      // Kept for this text with exactly these words hidden: a name hidden
      // last time only because the question named it may show this time,
      // and then the part must be checked again. Not by the stand-ins
      // themselves, whose numbers shift with the question.
      const key = `${hidden.map((i) => `${i.start - from}-${i.end - from}`).join(",")}\n${partText}`;
      const kept = fresh ? null : keptReview(key);
      if (kept) {
        addSuggestions(kept, text);
        continue;
      }
      let partRedacted = partText;
      for (const i of hidden) {
        partRedacted = partRedacted.slice(0, i.start - from) + i.placeholder + partRedacted.slice(i.end - from);
      }
      try {
        const llmSuggestions = await invoke<Array<{ text: string; reason: string }>>("llm_review_redaction", {
          redactedText: partRedacted,
          originalText: partText,
        });
        if (reviewRunRef.current !== run) return;
        // Only text that is really there, not a stand-in, and once.
        const checked: ReviewSuggestion[] = [];
        for (const sug of llmSuggestions) {
          const clean = sug.text?.trim();
          if (clean && !clean.includes("[") && partText.includes(clean) && !checked.some((f) => f.text === clean)) {
            checked.push({ text: clean, reason: sug.reason });
          }
        }
        // Kept only once the part is fully checked.
        keepReview(key, checked);
        addSuggestions(checked, text);
      } catch {
        // Too slow or failed: the automatic redaction still stands.
        if (reviewRunRef.current === run) setSkippedParts((n) => n + 1);
      }
    }
    if (reviewRunRef.current !== run) return;
    setReviewing(false);
  }

  function addSuggestions(found: ReviewSuggestion[], text: string) {
    setSuggestions((prev) => {
      const next = [...prev];
      for (const sug of found) {
        if (!text.includes(sug.text) || next.some((f) => f.text === sug.text)) continue;
        next.push({ text: sug.text, reason: sug.reason, accepted: false });
      }
      return next;
    });
  }

  // The user asks for the double-check again (the last one may come from
  // memory, or have been skipped). Ticked suggestions stay.
  function recheck() {
    if (loading || failed) return;
    setSkippedParts(0);
    setSuggestions((prev) => prev.filter((sug) => sug.accepted));
    runReview(originalText, items, docStart, true);
  }

  function skipReview() {
    reviewRunRef.current++;
    setReviewing(false);
  }

  return {
    items,
    setItems,
    suggestions,
    setSuggestions,
    mappingId,
    loading,
    step,
    reviewPart,
    skippedParts,
    failed,
    reviewing,
    originalText,
    docStart,
    files,
    images,
    runRedaction,
    recheck,
    skipReview,
  };
}
