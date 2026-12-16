import { useState } from "react";
import type { Journal, JournalEntry } from "./useJournal";
import { entryTitle, formatRowDate } from "./useJournal";
import { useT } from "../../i18n";

function matches(e: JournalEntry, q: string): boolean {
  const hay = [e.title, e.content, e.source_documents.map((d) => d.filename).join(" ")]
    .join(" ")
    .toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((word) => hay.includes(word));
}

// Journal mode's main area when no entry is open: one compact row per entry,
// newest first, and a button next to the title to start a new one.
interface JournalListProps {
  journal: Journal;
  chatExists: (conversationId: string) => boolean;
  /** Deletes a chat, after an entry drafted from it was saved. */
  onDeleteChat: (conversationId: string) => void;
}

export function JournalList({ journal, chatExists, onDeleteChat }: JournalListProps) {
  const t = useT();
  const { activeBook, entriesOf, openBook, newEntry, draft, notice, error, savedChat, clearSavedChat } = journal;
  const [query, setQuery] = useState("");

  if (!activeBook) {
    return (
      <div className="welcome-screen">
        <h2>{t("journal.welcome.title")}</h2>
        <p>{t("journal.welcome.text")}</p>
      </div>
    );
  }

  const all = entriesOf(activeBook.id);
  const shown = query.trim() ? all.filter((e) => matches(e, query)) : all;
  const hasDraft = !!draft.content.trim() || !!draft.title.trim();

  return (
    <div className="journal-list-page">
      {/* Lined up with the sidebar: the name with "+ New journal", the
          search with the sidebar's search. */}
      <div className="journal-list-header">
        <div className="journal-list-title-row">
          <div className="journal-list-name">{activeBook.name}</div>
          <button className="btn-sm primary journal-list-new" onClick={newEntry}>
            {hasDraft ? (
              t("journal.list.continue")
            ) : (
              <>
                <span aria-hidden>+</span> {t("journal.list.start")}
              </>
            )}
          </button>
        </div>
        <div className="journal-list-count">
          {t("journal.list.entries", { count: all.length })}
        </div>
      </div>

      <div className="journal-list-search">
        <span aria-hidden>⌕</span>
        <input
          placeholder={t("journal.list.search", { name: activeBook.name })}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        {query && (
          <button className="journal-list-clear" onClick={() => setQuery("")} title={t("journal.list.clearSearch")}>
            ✕
          </button>
        )}
      </div>

      {(notice || error) && (
        <div className={error ? "journal-error" : "journal-notice"}>{error ?? notice}</div>
      )}
      {savedChat && chatExists(savedChat.id) && (
        <div className="journal-ask">
          <span>{t("journal.list.deleteChatAsk", { title: savedChat.title })}</span>
          <div className="composer-spacer" />
          <button
            className="btn-sm danger"
            onClick={() => {
              onDeleteChat(savedChat.id);
              clearSavedChat();
            }}
          >
            {t("journal.list.deleteChat")}
          </button>
          <button className="btn-sm" onClick={clearSavedChat}>
            {t("journal.list.keepChat")}
          </button>
        </div>
      )}

      <div className="journal-list">
        {hasDraft && !query && (
          <button className="journal-row draft" onClick={newEntry}>
            <span className="journal-row-title">{draft.title.trim() || draft.content.trim().split("\n")[0]}</span>
            <span className="journal-row-chips">
              <span className="journal-chip unsaved">{t("journal.list.notSaved")}</span>
            </span>
            <span className="journal-row-time" />
          </button>
        )}
        {shown.map((e) => (
          <button key={e.id} className="journal-row" onClick={() => openBook(activeBook.id, e.id)}>
            <span className="journal-row-title">{entryTitle(e)}</span>
            <span className="journal-row-chips" />
            <span className="journal-row-time">{formatRowDate(e.created_at)}</span>
          </button>
        ))}
        {all.length === 0 && !hasDraft && (
          <p className="journal-list-empty">{t("journal.list.empty")}</p>
        )}
        {all.length > 0 && shown.length === 0 && (
          <p className="journal-list-empty">{t("journal.list.noMatch", { query })}</p>
        )}
      </div>
    </div>
  );
}
