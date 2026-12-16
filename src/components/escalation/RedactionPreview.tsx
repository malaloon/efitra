import { useState, useEffect, useRef } from "react";
import { useT } from "../../i18n";
import { ImageMarker } from "./ImageMarker";
import { WorkingDots } from "../chat/WorkingDots";
import { collectSpans, customItem, isWordChar, whatIsSent, type LlmSuggestion, type LocalRedaction, type Span } from "./redactionSpans";
import { useRedactionChecks } from "./useRedactionChecks";
import { ReviewText, selectionRange } from "./ReviewText";
import { SelectionBar, BAR_HEIGHT, type PendingSelection } from "./SelectionBar";
import { DocPanel } from "./DocPanel";
import { CloseIcon, FileIcon, ShieldIcon } from "./icons";

export type { LocalRedaction } from "./redactionSpans";

interface RedactionPreviewProps {
  /** What the user typed. Passages from the chat's selected documents are added after it. */
  message: string;
  /** The chat it's asked in, whose selected documents are added. */
  conversationId: string | null;
  /** `released`: placeholders of detected items the user chose to leave visible.
      `originalText`: everything that was reviewed, message and document passages.
      `restore`: every stand-in sent and its real value, to show the reply as it streams. */
  onSend: (
    redactedText: string,
    mappingId: string,
    released: string[],
    localRedactions: LocalRedaction[],
    originalText: string,
    restore: LocalRedaction[]
  ) => void;
  onCopy: (redactedText: string) => void;
  onCancel: () => void;
  /** Reviewing an earlier question again: what was sent then and what was
      hidden, so the same choices start out ticked. The card then opens
      under that reply, without repeating the question. */
  previous?: { sent: string; restore: LocalRedaction[] };
}

const STEP_KEYS = {
  read: "redaction.step.read",
  detect: "redaction.step.detect",
} as const;

export function RedactionPreview({
  message,
  conversationId,
  onSend,
  onCopy,
  onCancel,
  previous,
}: RedactionPreviewProps) {
  const t = useT();
  const {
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
    skipReview,
    recheck,
  } = useRedactionChecks(message, conversationId, previous);
  // Text the user selected, and where to float the "Hide it?" question.
  const [pendingSelection, setPendingSelection] = useState<PendingSelection | null>(null);
  const sourceRef = useRef<HTMLDivElement>(null);
  const docRef = useRef<HTMLDivElement>(null);
  // The selected image open to mark by hand.
  const [marking, setMarking] = useState<{ id: string; filename: string } | null>(null);
  // Marked on an image but not in the text going to the cloud this time.
  const [notInText, setNotInText] = useState(0);

  // The chat scrolls to the review card once the checks are done.
  const cardRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!loading) cardRef.current?.scrollIntoView({ block: "end" });
  }, [loading]);
  // The document passages, in a side panel, closed by default.
  const [showDocs, setShowDocs] = useState(false);
  // Seconds the checks have run, for the note on long documents.
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    if (!loading) return;
    setSeconds(0);
    const timer = setInterval(() => setSeconds((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, [loading]);

  // The floating question sits at a fixed spot on screen, so it goes away
  // when the text scrolls out from under it.
  useEffect(() => {
    if (!pendingSelection) return;
    const close = () => setPendingSelection(null);
    window.addEventListener("scroll", close, true);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", close);
    };
  }, [pendingSelection]);

  const spans = collectSpans(originalText, items, suggestions);
  const { redactedText, released, localRedactions, restore } = whatIsSent(originalText, items, spans);

  // Every find of the same text goes together: it is one row in the list.
  function toggleItem(index: number) {
    const { original, enabled } = items[index];
    setItems((prev) => prev.map((it) => (it.original === original ? { ...it, enabled: !enabled } : it)));
  }

  function setSuggestion(index: number, patch: Partial<LlmSuggestion>) {
    setSuggestions((prev) => prev.map((s, i) => (i === index ? { ...s, ...patch } : s)));
  }

  /** A click on a stand-in or a mark: hide it or let the cloud see it. */
  function toggleSpan(s: Span) {
    const { kind, index } = s.source;
    if (kind === "item") toggleItem(index);
    else setSuggestion(index, { accepted: !suggestions[index].accepted });
  }

  function handleMouseUp(container: HTMLDivElement | null) {
    if (!container) return;
    const range = selectionRange(container);
    const text = range ? originalText.slice(range.start, range.end) : "";
    if (!range || !text.trim()) {
      setPendingSelection(null);
      return;
    }
    const rect = window.getSelection()!.getRangeAt(0).getBoundingClientRect();
    // Near the bottom of the window it goes above the selection instead.
    const above = rect.bottom + 6 + BAR_HEIGHT > window.innerHeight;
    setPendingSelection({
      ...range,
      text,
      top: above ? rect.top - 6 - BAR_HEIGHT : rect.bottom + 6,
      left: Math.max(8, Math.min(rect.left, window.innerWidth - 340)),
    });
  }

  // Text marked on an image: hidden like a selection, where it appears in
  // the text (only the image's text is sent, never the image).
  function hideFromImage(texts: string[]) {
    let missing = 0;
    const next = [...items];
    let manual = items.filter((i) => i.manual).length;
    for (const text of texts) {
      if (next.some((i) => i.enabled && i.original === text)) continue;
      let start = originalText.indexOf(text);
      while (start >= 0 && (isWordChar(originalText[start - 1]) || isWordChar(originalText[start + text.length]))) {
        start = originalText.indexOf(text, start + 1);
      }
      if (start < 0) {
        missing++;
        continue;
      }
      manual++;
      next.push(customItem(text, start, manual));
    }
    setItems(next);
    setNotInText(missing);
  }

  function confirmManualRedaction() {
    if (!pendingSelection) return;
    const manualCount = items.filter((i) => i.manual).length + 1;
    const { text, start } = pendingSelection;
    setItems((prev) => [...prev, customItem(text, start, manualCount)]);
    setPendingSelection(null);
    window.getSelection()?.removeAllRanges();
  }

  // Shown in the chat: the question as the user's bubble, then the review
  // as a reply bubble.
  const filesRow = files.length > 0 && (
    <div className="redaction-files">
      {files.map((f) => (
        <span key={f} className="redaction-file">
          {FileIcon}
          {f}
        </span>
      ))}
    </div>
  );

  // Reviewing an earlier question again: it's already in the chat above.
  const again = !!previous;
  const closeButton = (
    <button className="redaction-card-close" onClick={onCancel} title={t("redaction.close")} aria-label={t("redaction.close")}>
      {CloseIcon}
    </button>
  );

  if (loading) {
    return (
      <div className="redaction-inline">
        {!again && <div className="message user">{message}</div>}
        <div className="message assistant status-message">
          <span>{t(STEP_KEYS[step])}</span>
          <WorkingDots />
        </div>
        {seconds >= 5 && <div className="redaction-wait-note">{t("redaction.checkingNote")}</div>}
      </div>
    );
  }

  if (failed || !mappingId) {
    return (
      <div className="redaction-inline">
        {!again && <div className="message user">{message}</div>}
        <div className="message assistant redaction-card">
          <div className="redaction-card-title">
            <span>{t("redaction.failedTitle")}</span>
            {closeButton}
          </div>
          <p className="redaction-card-hint">{t("redaction.failedText")}</p>
          <button className="btn-primary redaction-send" onClick={runRedaction}>
            {t("redaction.tryAgain")}
          </button>
          <div className="redaction-links">
            <button className="redaction-link" onClick={onCancel}>
              {t("redaction.cancel")}
            </button>
          </div>
        </div>
      </div>
    );
  }

  // One row per text found, however many times it appears.
  const rows: Array<{ key: string; text: string; type: string; checked: boolean; toggle: () => void }> = [];
  const listed = new Set<string>();
  items.forEach((it, index) => {
    if (listed.has(it.original)) return;
    listed.add(it.original);
    rows.push({
      key: `i${index}`,
      text: it.original,
      type: it.manual ? t("redaction.type.yours") : it.entity_type.replace(/_/g, " "),
      checked: it.enabled,
      toggle: () => toggleItem(index),
    });
  });
  suggestions.forEach((s, index) => {
    if (s.dismissed || listed.has(s.text) || !originalText.includes(s.text)) return;
    listed.add(s.text);
    rows.push({
      key: `s${index}`,
      text: s.text,
      type: t("redaction.type.suggested"),
      checked: s.accepted,
      toggle: () => setSuggestion(index, { accepted: !s.accepted }),
    });
  });

  const hiddenCount = restore.length;
  // Only the suggestions marked in the text: one inside text that's already
  // hidden is covered by it and isn't shown.
  const pendingCount = new Set(spans.filter((s) => s.pending).map((s) => s.source.index)).size;

  return (
    <div className="redaction-inline">
      {!again && filesRow}
      {!again && (
        <div className="message user redaction-bubble" ref={sourceRef} onMouseUp={() => handleMouseUp(sourceRef.current)}>
          <ReviewText
            originalText={originalText}
            spans={spans}
            suggestions={suggestions}
            from={0}
            to={message.length}
            isDocument={false}
            onToggle={toggleSpan}
          />
        </div>
      )}

      {/* Same live stand-ins as the bubble. */}
      {docStart !== null && showDocs && (
        <DocPanel
          files={files}
          textRef={docRef}
          onMouseUp={() => handleMouseUp(docRef.current)}
          onClose={() => setShowDocs(false)}
        >
          <ReviewText
            originalText={originalText}
            spans={spans}
            suggestions={suggestions}
            from={docStart}
            to={originalText.length}
            isDocument
            onToggle={toggleSpan}
          />
        </DocPanel>
      )}

      {marking && (
        <ImageMarker
          documentId={marking.id}
          filename={marking.filename}
          hidden={restore.map((r) => r.original)}
          onHide={hideFromImage}
          onClose={() => setMarking(null)}
        />
      )}

      {pendingSelection && (
        <SelectionBar
          selection={pendingSelection}
          onHide={confirmManualRedaction}
          onCancel={() => setPendingSelection(null)}
        />
      )}

      <div className="message assistant redaction-card" ref={cardRef}>
        <div className="redaction-card-title">
          {ShieldIcon}
          <span>{t("redaction.hiddenOnComputer", { count: hiddenCount })}</span>
          {closeButton}
        </div>

        {!loading && !failed && (
          <div className="redaction-status">
            {pendingCount > 0 && <span className="redaction-status-pending">{t("redaction.toCheck", { count: pendingCount })}</span>}
            {reviewing && (
              <span className="review-progress">
                <span className="spinner" />
                <span className="review-progress-text">
                  {reviewPart && reviewPart.total > 1
                    ? t("redaction.step.reviewPart", { n: reviewPart.done + 1, total: reviewPart.total })
                    : t("redaction.doubleChecking")}
                </span>
                <button className="btn-sm" onClick={skipReview}>
                  {t("redaction.skipReview")}
                </button>
              </span>
            )}
            {skippedParts > 0 && !reviewing && (
              <span className="review-skipped">{t("redaction.reviewSkipped", { count: skippedParts })}</span>
            )}
            {!reviewing && (
              <button className="btn-sm redaction-recheck" onClick={recheck} title={t("redaction.recheckHint")}>
                {t("redaction.recheck")}
              </button>
            )}
          </div>
        )}

        {rows.length > 0 ? (
          <div className="redaction-list">
            {rows.map((r) => (
              <label key={r.key} className="redaction-row">
                <input type="checkbox" checked={r.checked} onChange={r.toggle} />
                <span className="redaction-row-text" title={r.text}>{r.text}</span>
                <span className="redaction-row-type">{r.type}</span>
              </label>
            ))}
          </div>
        ) : (
          <p className="redaction-card-hint">{t("redaction.nothingFound")}</p>
        )}
        <p className="redaction-card-hint">{t(again ? "redaction.cardHintAgain" : "redaction.cardHint")}</p>

        {(docStart !== null || images.length > 0) && (
          <div className="redaction-toggles">
            {docStart !== null && (
              <button className={`btn-sm redaction-docs-btn ${showDocs ? "active" : ""}`} onClick={() => setShowDocs((v) => !v)} aria-expanded={showDocs}>
                {FileIcon}
                {t("redaction.showDocs")}
              </button>
            )}
            {images.map((img) => (
              <button key={img.id} className="redaction-toggle" onClick={() => setMarking(img)}>
                {t("redaction.image.open", { name: img.filename })}
              </button>
            ))}
            {notInText > 0 && <span className="review-skipped">{t("redaction.image.notInText", { count: notInText })}</span>}
          </div>
        )}

        <button
          className="btn-primary redaction-send"
          onClick={() => onSend(redactedText, mappingId, released, localRedactions, originalText, restore)}
        >
          {t("redaction.sendToCloud")}
        </button>
        <div className="redaction-links">
          <button className="redaction-link" onClick={() => onCopy(redactedText)}>
            {t("redaction.copyInstead")}
          </button>
          <span aria-hidden>·</span>
          <button className="redaction-link" onClick={onCancel}>
            {t("redaction.cancel")}
          </button>
        </div>
      </div>
    </div>
  );
}
