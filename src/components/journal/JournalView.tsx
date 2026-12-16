import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { Journal, Draft } from "./useJournal";
import { formatStamp } from "./useJournal";
import { useT } from "../../i18n";
import type { Highlight } from "./highlights";
import { HIGHLIGHT_COLORS, applyHighlight, clearRange, diffWords, remapHighlights } from "./highlights";
import type { Decision, Piece } from "./corrections";
import { applyDecisions, groupChanges } from "./corrections";

interface JournalViewProps {
  journal: Journal;
  /** The local model picked in Settings. Journal help never uses a cloud model. */
  localModel: string | null;
  /** Opens a chat an AI-drafted entry came from, if that chat still exists. */
  onOpenChat: (conversationId: string) => void;
  chatExists: (conversationId: string) => boolean;
  /** Stops the model writing a draft from a chat. */
  onStopDraft: () => void;
}

interface Suggestion {
  start: number;
  end: number;
  pieces: Piece[];
  /** Changes to the title, when it was checked and had mistakes. */
  titlePieces?: Piece[];
}

const SpellcheckIcon = (
  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <path d="m6 15 6-12 6 12" />
    <path d="M8 11h8" />
    <path d="M4 20c1.2 0 1.2-1 2.4-1s1.2 1 2.4 1 1.2-1 2.4-1 1.2 1 2.4 1 1.2-1 2.4-1 1.2 1 2.4 1 1.2-1 2.4-1" />
  </svg>
);

// The "Save to" option that creates a new journal instead of picking one.
const NEW_BOOK = "__new__";

function isSaveShortcut(e: React.KeyboardEvent) {
  return (e.key === "Enter" || e.key === "s") && (e.ctrlKey || e.metaKey);
}

// Renders the text with highlight backgrounds, laid out exactly like the
// textarea above it. The text itself is transparent; the textarea draws it.
function Backdrop({ text, highlights }: { text: string; highlights: Highlight[] }) {
  const parts: React.ReactNode[] = [];
  let pos = 0;
  for (const h of highlights) {
    if (h.start < pos || h.end > text.length) continue;
    if (h.start > pos) parts.push(text.slice(pos, h.start));
    parts.push(
      <mark key={h.start} style={{ background: HIGHLIGHT_COLORS[h.color] ?? HIGHLIGHT_COLORS.yellow }}>
        {text.slice(h.start, h.end)}
      </mark>,
    );
    pos = h.end;
  }
  parts.push(text.slice(pos) + "\n");
  return <>{parts}</>;
}

// The writing page: blank for a new entry, or holding an entry opened from
// the list or the sidebar. The journal's list of entries is JournalList.
export function JournalView({ journal, localModel, onStopDraft }: JournalViewProps) {
  const t = useT();
  const noMistakes = t("journal.view.noMistakes");
  const {
    books,
    moveDraft,
    moveDraftToNewBook,
    discardDraft,
    activeBook,
    entriesOf,
    draft,
    setDraft,
    saveDraft,
    composerRef,
    editing,
    setEditing,
    saveEdit,
    editDirty,
    entryById,
    showList,
    deleteEntry,
    saving,
    error,
    notice,
  } = journal;
  const backdropRef = useRef<HTMLDivElement>(null);
  const [selection, setSelection] = useState({ start: 0, end: 0 });
  const [checking, setChecking] = useState(false);
  const [suggestion, setSuggestion] = useState<Suggestion | null>(null);
  const [decisions, setDecisions] = useState<Record<number, Decision>>({});
  const [helpError, setHelpError] = useState<string | null>(null);
  // Set while the user types a name for a new journal to save the draft to.
  const [newBookName, setNewBookName] = useState<string | null>(null);
  const cancelNewBook = useRef(false);
  const [askDiscard, setAskDiscard] = useState(false);

  if (!activeBook) {
    return (
      <div className="welcome-screen">
        <h2>{t("journal.welcome.title")}</h2>
        <p>{t("journal.welcome.text")}</p>
      </div>
    );
  }

  const opened = editing ? entryById(editing.id) : undefined;
  // The page edits either the opened entry or this journal's unsaved draft.
  const page: Draft = editing ?? draft;
  const update = (patch: Partial<Draft>) => (editing ? setEditing({ ...editing, ...patch }) : setDraft(patch));
  const save = editing ? saveEdit : saveDraft;
  const streaming = !editing && !!draft.streaming;
  const canSave = !!page.content.trim() && !saving && !suggestion && !streaming && (!editing || editDirty());
  const count = entriesOf(activeBook.id).length;
  const hasSelection = selection.end > selection.start;
  const aiDraft = !editing ? draft.origin : undefined;

  function setContent(content: string) {
    update({ content, highlights: remapHighlights(page.content, content, page.highlights) });
  }

  function onKeyDown(e: React.KeyboardEvent) {
    if (isSaveShortcut(e)) {
      e.preventDefault();
      if (canSave) save();
    }
  }

  function trackSelection(e: React.SyntheticEvent<HTMLTextAreaElement>) {
    const t = e.currentTarget;
    setSelection({ start: t.selectionStart, end: t.selectionEnd });
  }

  function highlight(color: string | null) {
    const { start, end } = selection;
    update({
      highlights: color ? applyHighlight(page.highlights, start, end, color) : clearRange(page.highlights, start, end),
    });
  }

  async function fixSpelling() {
    if (!localModel) return;
    const [start, end] = hasSelection ? [selection.start, selection.end] : [0, page.content.length];
    const original = page.content.slice(start, end);
    // The title is checked too, unless the user picked part of the text.
    const title = hasSelection ? "" : page.title;
    if (!original.trim() && !title.trim()) return;
    setChecking(true);
    setHelpError(null);
    try {
      const correct = async (text: string) =>
        text.trim() ? await invoke<string>("journal_correct", { text, model: localModel }) : text;
      const fixedTitle = (await correct(title)).split("\n")[0];
      const corrected = await correct(original);
      const titleChanged = fixedTitle.trim() !== title.trim();
      if (corrected.trim() === original.trim() && !titleChanged) {
        setHelpError(noMistakes);
      } else {
        const pieces = groupChanges(diffWords(original, corrected));
        // Title changes get ids after the text's, so one review covers both.
        const offset = pieces.filter((p) => p.kind === "change").length;
        const titlePieces = titleChanged
          ? groupChanges(diffWords(title, fixedTitle.trim())).map((p) =>
              p.kind === "change" ? { ...p, id: p.id + offset } : p,
            )
          : undefined;
        setDecisions({});
        setSuggestion({ start, end, pieces, titlePieces });
      }
    } catch (err) {
      if (String(err) !== "stopped") setHelpError(t("journal.view.checkFailed", { error: String(err) }));
    } finally {
      setChecking(false);
    }
  }

  function stopFixing() {
    invoke("stop_generation", { task: "spelling" }).catch(() => {});
  }

  // Throws away the entry being written, or the unsaved changes to an
  // opened entry (back to the list).
  const canDiscard = !streaming && !checking && (editing ? editDirty() : !!page.content.trim());
  function discardPage() {
    setAskDiscard(false);
    setSuggestion(null);
    setHelpError(null);
    if (editing) showList();
    else discardDraft();
  }

  function decide(id: number, decision: Decision | null) {
    setDecisions((prev) => {
      const next = { ...prev };
      if (decision) next[id] = decision;
      else delete next[id];
      return next;
    });
  }

  function acceptAll() {
    if (!suggestion) return;
    const all: Record<number, Decision> = {};
    for (const p of allPieces) if (p.kind === "change") all[p.id] = "accept";
    setDecisions(all);
  }

  function applySuggestion() {
    if (!suggestion) return;
    const { start, end, pieces, titlePieces } = suggestion;
    const content = page.content.slice(0, start) + applyDecisions(pieces, decisions) + page.content.slice(end);
    update({
      content,
      highlights: remapHighlights(page.content, content, page.highlights),
      ...(titlePieces ? { title: applyDecisions(titlePieces, decisions) } : {}),
    });
    setSuggestion(null);
    setSelection({ start: 0, end: 0 });
  }

  function renderPieces(pieces: Piece[]) {
    return pieces.map((p, i) => {
      if (p.kind === "same") return p.text;
      const d = decisions[p.id];
      return (
        <span key={i} className={`correction ${d ?? "pending"}`}>
          {d === "accept" ? (
            <span className="diff-ins">{p.ins}</span>
          ) : d === "reject" ? (
            <span>{p.del}</span>
          ) : (
            <>
              {p.del && <span className="diff-del">{p.del}</span>}
              {p.ins && <span className="diff-ins">{p.ins}</span>}
            </>
          )}
          {d ? (
            <button className="correction-btn" title={t("journal.view.undoChoice")} onClick={() => decide(p.id, null)}>
              ↺
            </button>
          ) : (
            <>
              <button className="correction-btn accept" title={t("journal.view.accept")} onClick={() => decide(p.id, "accept")}>
                ✓
              </button>
              <button className="correction-btn" title={t("journal.view.keepOriginal")} onClick={() => decide(p.id, "reject")}>
                ✕
              </button>
            </>
          )}
        </span>
      );
    });
  }

  const allPieces = suggestion ? [...(suggestion.titlePieces ?? []), ...suggestion.pieces] : [];
  const changeCount = allPieces.filter((p) => p.kind === "change").length;
  const status = helpError ?? error ?? notice;
  const statusIsError = !!error || (!!helpError && helpError !== noMistakes);

  return (
    <>
      <div className="journal-view-header">
        <button className="journal-back" onClick={showList} title={t("journal.view.backHint")} aria-label={t("journal.view.backHint")}>
          <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
            <path d="m15 18-6-6 6-6" />
          </svg>
        </button>
        <span className="journal-view-name">{activeBook.name}</span>
        <span className="journal-view-count">
          {opened
            ? t("journal.view.written", { date: formatStamp(opened.created_at) }) +
              (opened.updated_at !== opened.created_at
                ? t("journal.view.edited", { date: formatStamp(opened.updated_at, opened.created_at) })
                : "")
            : aiDraft
            ? t("journal.view.draftFromChat")
            : t("journal.view.newEntry", { count })}
        </span>
        <div className="composer-spacer" />
        {!aiDraft && (
          <button className="btn-sm" onClick={() => setAskDiscard(true)} disabled={!canDiscard}>
            {t("journal.view.discard")}
          </button>
        )}
        {aiDraft && (
          <>
            <label className="journal-draft-target">
              {t("journal.view.saveTo")}
              {newBookName === null ? (
                <select
                  value={activeBook.id}
                  onChange={(e) => (e.target.value === NEW_BOOK ? setNewBookName("") : moveDraft(e.target.value))}
                >
                  {books.map((b) => (
                    <option key={b.id} value={b.id}>
                      {b.name}
                    </option>
                  ))}
                  <option value={NEW_BOOK}>{t("sidebar.newJournal")}…</option>
                </select>
              ) : (
                <input
                  autoFocus
                  value={newBookName}
                  placeholder={t("sidebar.journalName")}
                  onChange={(e) => setNewBookName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") e.currentTarget.blur();
                    if (e.key === "Escape") {
                      cancelNewBook.current = true;
                      e.currentTarget.blur();
                    }
                  }}
                  onBlur={() => {
                    const name = cancelNewBook.current ? "" : newBookName.trim();
                    cancelNewBook.current = false;
                    setNewBookName(null);
                    if (name) moveDraftToNewBook(name);
                  }}
                />
              )}
            </label>
            <button className="btn-sm" onClick={discardDraft}>
              {t("journal.view.discardDraft")}
            </button>
          </>
        )}
        {opened && (
          <>
            <button className="btn-sm danger" onClick={() => deleteEntry(opened)}>
              {t("journal.view.delete")}
            </button>
          </>
        )}
      </div>

      <div className="journal-page-area">
        {streaming && (
          <div className="journal-review" role="status">
            <span className="spinner" /> {t("journal.view.drafting", { model: localModel ?? "" })}
            <button className="btn-sm journal-stop" onClick={onStopDraft}>
              {t("journal.view.stopDraft")}
            </button>
          </div>
        )}
        {aiDraft && (
          <div className="journal-review" role="note">
            <div>
              <strong>{t("journal.view.reviewTitle")}</strong>{" "}
              {t("journal.view.reviewText", {
                model: aiDraft.model,
                chat: aiDraft.conversation_title
                  ? t("journal.view.reviewChat", { title: aiDraft.conversation_title })
                  : "",
              })}
            </div>
            {draft.truncated && <div>{t("journal.view.truncated")}</div>}
            {aiDraft.documents.length > 0 && (
              <div className="journal-review-docs">
                {t("journal.view.linkedDocs", { names: aiDraft.documents.map((d) => d.filename).join(", ") })}
              </div>
            )}
          </div>
        )}
        <div className="composer-card journal-sheet">
          {suggestion?.titlePieces ? (
            <div className="journal-composer-title journal-title-review">{renderPieces(suggestion.titlePieces)}</div>
          ) : (
            <input
              className="journal-composer-title"
              placeholder={t("journal.view.titlePlaceholder")}
              value={page.title}
              readOnly={streaming || !!suggestion}
              onChange={(e) => update({ title: e.target.value })}
              onKeyDown={onKeyDown}
            />
          )}

          {suggestion ? (
            <div className="journal-suggestion">
              <div className="journal-suggestion-label">
                {suggestion.end - suggestion.start < page.content.length
                  ? t("journal.view.suggestedSelection")
                  : t("journal.view.suggested")}
              </div>
              <div className="journal-suggestion-text">
                {renderPieces(suggestion.pieces)}
              </div>
              <div className="journal-suggestion-actions">
                <span className="journal-suggestion-count">
                  {t("journal.view.reviewed", { done: Object.keys(decisions).length, total: changeCount })}
                </span>
                <div className="composer-spacer" />
                <button className="btn-sm" onClick={() => setSuggestion(null)}>
                  {t("journal.view.discard")}
                </button>
                <button className="btn-sm" onClick={acceptAll}>
                  {t("journal.view.acceptAll")}
                </button>
                <button className="btn-sm primary" onClick={applySuggestion}>
                  {t("journal.view.useCorrections")}
                </button>
              </div>
            </div>
          ) : (
            <div className="hl-wrap">
              <div className="hl-backdrop" ref={backdropRef} aria-hidden>
                <Backdrop text={page.content} highlights={page.highlights} />
              </div>
              <textarea
                ref={(el) => {
                  composerRef.current = el;
                  if (el && streaming) el.scrollTop = el.scrollHeight;
                }}
                className="chat-input journal-sheet-text"
                placeholder={t("journal.view.writeIn", { name: activeBook.name })}
                value={page.content}
                onChange={(e) => {
                  setContent(e.target.value);
                  setHelpError(null);
                }}
                onSelect={trackSelection}
                onScroll={(e) => {
                  if (backdropRef.current) backdropRef.current.scrollTop = e.currentTarget.scrollTop;
                }}
                onKeyDown={onKeyDown}
                readOnly={checking || streaming}
              />
            </div>
          )}

          <div className="composer-toolbar">
            {hasSelection && !suggestion && (
              <div className="hl-bar" onMouseDown={(e) => e.preventDefault()}>
                {Object.entries(HIGHLIGHT_COLORS).map(([name, color]) => (
                  <button
                    key={name}
                    className="hl-dot"
                    style={{ background: color }}
                    title={t("journal.view.highlight", {
                      color: t(`journal.color.${name as "yellow" | "green" | "purple" | "pink" | "blue"}`),
                    })}
                    onClick={() => highlight(name)}
                  />
                ))}
                <button className="hl-clear" title={t("journal.view.removeHighlight")} onClick={() => highlight(null)}>
                  ✕
                </button>
              </div>
            )}
            {!suggestion && !aiDraft && !streaming && (
              <button
                className="btn-sm journal-fix"
                onMouseDown={(e) => e.preventDefault()}
                onClick={checking ? stopFixing : fixSpelling}
                disabled={!checking && (!localModel || !(page.content.trim() || page.title.trim()))}
                aria-label={
                  checking
                    ? t("journal.view.stopDraft")
                    : hasSelection
                      ? t("journal.view.fixSelection")
                      : t("journal.view.fixSpelling")
                }
                title={
                  checking
                    ? t("journal.view.stopDraft")
                    : localModel
                      ? t("journal.view.fixHint", { model: localModel })
                      : t("journal.view.fixNoModel")
                }
              >
                {checking ? (
                  <span className="spinner-stop">
                    <span className="spinner" />
                    <span className="spinner-stop-square" />
                  </span>
                ) : (
                  SpellcheckIcon
                )}
              </button>
            )}
            <div className="composer-spacer" />
            {status && <span className={statusIsError ? "journal-error" : "journal-notice"}>{status}</span>}
            <button className="btn-sm primary" onClick={save} disabled={!canSave}>
              {t("journal.view.save")}
            </button>
          </div>
        </div>
      </div>
      {askDiscard && (
        <div className="dialog-backdrop" onClick={() => setAskDiscard(false)}>
          <div className="dialog" role="dialog" onClick={(e) => e.stopPropagation()}>
            <h3>{t(editing ? "journal.view.discardAskEdit" : "journal.view.discardAskNew")}</h3>
            <p>{t(editing ? "journal.view.discardTextEdit" : "journal.view.discardTextNew")}</p>
            <div className="dialog-actions">
              <button className="btn-sm" onClick={() => setAskDiscard(false)} autoFocus>
                {t("journal.dialog.cancel")}
              </button>
              <button className="btn-sm danger solid" onClick={discardPage}>
                {t("journal.view.discard")}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
