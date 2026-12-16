import React from "react";
import { useT } from "../../i18n";
import type { LlmSuggestion, Span } from "./redactionSpans";

/** The " | " between a spreadsheet's or table's cells (see engine/parse.rs). */
const CELL_SEP = / \|(?= |$)/gm;

/**
 * The text as the cloud will get it: what's hidden is its stand-in, and
 * changes as the boxes are ticked. A click on a stand-in lets the cloud
 * see it; a click on a mark (left visible, or a suggestion) hides it.
 * Plain pieces carry where they start in the text, so selecting any of
 * them offers to hide it (see `selectionRange`).
 */
export function ReviewText({
  originalText,
  spans,
  suggestions,
  from,
  to,
  isDocument,
  onToggle,
}: {
  originalText: string;
  spans: Span[];
  suggestions: LlmSuggestion[];
  from: number;
  to: number;
  /** Document passages: table cell bars are drawn invisible. */
  isDocument: boolean;
  onToggle: (span: Span) => void;
}) {
  const t = useT();
  const keyPrefix = isDocument ? "doc" : "msg";
  const out: React.ReactElement[] = [];
  const piece = (a: number, b: number, key: string) => {
    if (!isDocument) {
      return (
        <span key={key} data-start={a}>
          {originalText.slice(a, b)}
        </span>
      );
    }
    // Table cells come joined by " | " (kept for the model): the bar is
    // drawn invisible but stays in the text, so selections keep their place.
    const parts: React.ReactElement[] = [];
    let at = a;
    for (const sep of originalText.slice(a, b).matchAll(CELL_SEP)) {
      const bar = a + sep.index! + 1;
      if (bar > at) parts.push(<span key={at} data-start={at}>{originalText.slice(at, bar)}</span>);
      parts.push(<span key={bar} data-start={bar} className="cell-sep">|</span>);
      at = bar + 1;
    }
    if (at < b) parts.push(<span key={at} data-start={at}>{originalText.slice(at, b)}</span>);
    return <span key={key}>{parts}</span>;
  };
  let cursor = from;
  spans.forEach((s, i) => {
    const start = Math.max(s.start, from);
    const end = Math.min(s.end, to);
    if (end <= start || start < cursor) return;
    if (start > cursor) out.push(piece(cursor, start, `${keyPrefix}t${i}`));
    if (s.enabled) {
      out.push(
        <span
          key={`${keyPrefix}p${i}`}
          className="redaction-standin"
          title={t("redaction.standinTitle", { text: s.original })}
          onClick={() => onToggle(s)}
        >
          {s.placeholder}
        </span>,
      );
    } else {
      out.push(
        <mark
          key={`${keyPrefix}m${i}`}
          data-start={start}
          className={`redaction-mark ${s.pending ? "pending" : "shown"}`}
          title={
            s.pending
              ? t("redaction.suggestedBecause", { reason: suggestions[s.source.index]?.reason ?? "" })
              : t("redaction.hideAgain")
          }
          onClick={() => onToggle(s)}
        >
          {originalText.slice(start, end)}
        </mark>,
      );
    }
    cursor = end;
  });
  if (cursor < to) out.push(piece(cursor, to, `${keyPrefix}t-last`));
  return <>{out}</>;
}

/** The selection's [start, end) in the reviewed text, from the data-start
    of the text pieces it begins and ends in (a stand-in has none). The
    visible text is split across many highlight elements, not one text node. */
export function selectionRange(container: HTMLElement): { start: number; end: number } | null {
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return null;
  const range = sel.getRangeAt(0);
  const at = (node: Node, offset: number) => {
    if (node.nodeType !== Node.TEXT_NODE) return -1;
    const piece = node.parentElement?.closest("[data-start]");
    if (!piece || !container.contains(piece)) return -1;
    return Number(piece.getAttribute("data-start")) + offset;
  };
  const start = at(range.startContainer, range.startOffset);
  const end = at(range.endContainer, range.endOffset);
  return start < 0 || end <= start ? null : { start, end };
}
