import { useEffect, useRef, useState } from "react";
import { entryTitle, formatShortDate } from "../journal/useJournal";
import { useT } from "../../i18n";
import type { SidebarProps } from "./Sidebar";
import { RenameInput, RowChevron, SidebarSearch, useOpenRows } from "./sidebarParts";

/** Journal mode: new journal, search, then the journals, each with its entries. */
export function JournalNav({ page, journal, onShowJournal }: SidebarProps) {
  const {
    books,
    entriesOf,
    activeBook,
    openBook,
    createBook,
    renameBook,
    exportBook,
    setDeleteTarget,
    startEntry,
    editing,
    search,
    setSearch,
    searching,
    results,
  } = journal;
  const t = useT();
  const [creating, setCreating] = useState(false);
  const [newName, setNewName] = useState("");
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const { open: expanded, toggle: toggleExpanded } = useOpenRows();
  const menuRef = useRef<HTMLDivElement>(null);

  // Close the ⋯ menu on any click outside it.
  useEffect(() => {
    if (!menuFor) return;
    function onDown(e: MouseEvent) {
      if (!menuRef.current?.contains(e.target as Node)) setMenuFor(null);
    }
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menuFor]);

  function show(bookId: string, entryId: string | null = null) {
    onShowJournal();
    openBook(bookId, entryId);
  }

  function commitCreate() {
    const name = newName.trim();
    setCreating(false);
    setNewName("");
    if (name) {
      onShowJournal();
      createBook(name);
    }
  }

  function commitRename() {
    if (renamingId && renameValue.trim()) renameBook(renamingId, renameValue);
    setRenamingId(null);
  }

  return (
    <>
      <div className="sidebar-nav">
        <button className="nav-item" onClick={() => setCreating(true)}>
          <span className="icon nav-plus">+</span>
          <span>{t("sidebar.newJournal")}</span>
        </button>
      </div>

      <div className="sidebar-section-label">{results ? t("sidebar.results") : t("sidebar.journals")}</div>
      <SidebarSearch value={search} placeholder={t("sidebar.searchJournals")} onChange={setSearch} />
      <div className="thread-list">
        {results ? (
          <>
            {searching && <div className="thread-list-empty">{t("sidebar.searching")}</div>}
            {!searching && results.length === 0 && (
              <div className="thread-list-empty">{t("sidebar.nothingFound", { query: search })}</div>
            )}
            {results.map((e) => (
              <button
                key={e.id}
                className={`journal-nav-item ${e.id === editing?.id && page === "main" ? "active" : ""}`}
                onClick={() => show(e.journal_id, e.id)}
              >
                <span className="journal-list-date">
                  {e.journal_name} · {formatShortDate(e.created_at)}
                </span>
                <span className="journal-list-preview">{entryTitle(e)}</span>
              </button>
            ))}
          </>
        ) : (
          <>
            {creating && (
              <div className="thread-item">
                <span className="thread-item-chevron-spacer" />
                <input
                  className="thread-item-rename-input"
                  placeholder={t("sidebar.journalName")}
                  value={newName}
                  autoFocus
                  onChange={(e) => setNewName(e.target.value)}
                  onBlur={commitCreate}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") commitCreate();
                    if (e.key === "Escape") {
                      setNewName("");
                      setCreating(false);
                    }
                  }}
                />
              </div>
            )}
            {books.length === 0 && !creating && (
              <div className="thread-list-empty">{t("sidebar.noJournals")}</div>
            )}
            {books.map((b) => {
              const bookEntries = entriesOf(b.id);
              const isOpen = bookEntries.length > 0 && expanded.has(b.id);
              const isActive = b.id === activeBook?.id && page === "main";
              return (
                <div key={b.id} className="thread-group">
                  <div
                    className={`thread-item ${isActive ? "active" : ""} ${menuFor === b.id ? "menu-open" : ""}`}
                    onClick={() => show(b.id)}
                  >
                    <RowChevron
                      show={bookEntries.length > 0}
                      open={isOpen}
                      title={isOpen ? t("sidebar.hideEntries") : t("sidebar.showEntries")}
                      onToggle={() => toggleExpanded(b.id)}
                    />
                    {renamingId === b.id ? (
                      <RenameInput
                        value={renameValue}
                        onChange={setRenameValue}
                        onCommit={commitRename}
                        onCancel={() => setRenamingId(null)}
                      />
                    ) : (
                      <span className="thread-item-title" title={b.name}>
                        {b.name}
                      </span>
                    )}
                    <div className="book-menu-anchor" ref={menuFor === b.id ? menuRef : undefined}>
                      <button
                        className="book-menu-button"
                        title={t("sidebar.journalOptions")}
                        onClick={(e) => {
                          e.stopPropagation();
                          setMenuFor(menuFor === b.id ? null : b.id);
                        }}
                      >
                        ⋯
                      </button>
                      {menuFor === b.id && (
                        <div className="book-menu" onClick={(e) => e.stopPropagation()}>
                          <button
                            onClick={() => {
                              setMenuFor(null);
                              onShowJournal();
                              startEntry(b.id);
                            }}
                          >
                            {t("sidebar.newEntry")}
                          </button>
                          <button
                            onClick={() => {
                              setMenuFor(null);
                              setRenamingId(b.id);
                              setRenameValue(b.name);
                            }}
                          >
                            {t("sidebar.rename")}
                          </button>
                          <button
                            disabled={b.entry_count === 0}
                            onClick={() => {
                              setMenuFor(null);
                              exportBook(b);
                            }}
                          >
                            {t("sidebar.export")}
                          </button>
                          <button
                            className="danger"
                            onClick={() => {
                              setMenuFor(null);
                              setDeleteTarget(b);
                            }}
                          >
                            {t("sidebar.delete")}
                          </button>
                        </div>
                      )}
                    </div>
                  </div>
                  {isOpen && (
                    <div className="thread-docs">
                      {bookEntries.map((e) => (
                        <button
                          key={e.id}
                          className={`thread-doc journal-entry-link ${e.id === editing?.id && isActive ? "active" : ""}`}
                          title={entryTitle(e)}
                          onClick={() => show(b.id, e.id)}
                        >
                          <span className="journal-entry-date">{formatShortDate(e.created_at)}</span>
                          <span className="thread-doc-name">{entryTitle(e)}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </>
        )}
      </div>
    </>
  );
}
