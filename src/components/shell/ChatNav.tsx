import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useT } from "../../i18n";
import type { Thread } from "../../lib/types";
import type { SidebarProps } from "./Sidebar";
import { DocumentsIcon, Spinner } from "./icons";
import { RenameInput, RowChevron, SidebarSearch, useOpenRows } from "./sidebarParts";

/** Chat mode: new chat, documents, then the chats, each with the files it used. */
export function ChatNav({
  page,
  threads,
  activeThreadId,
  onNewThread,
  onSelectThread,
  onDeleteThread,
  onRenameThread,
  onOpenDocuments,
  documents,
  importingFiles,
  preparingIds,
}: SidebarProps) {
  const t = useT();
  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const { open: expanded, toggle: toggleExpanded } = useOpenRows();
  const [search, setSearch] = useState("");
  // The chats matching the search (title or messages); null = no search.
  const [found, setFound] = useState<string[] | null>(null);

  useEffect(() => {
    const q = search.trim();
    if (!q) {
      setFound(null);
      return;
    }
    let cancelled = false;
    const timer = setTimeout(() => {
      invoke<string[]>("search_threads", { query: q })
        .then((ids) => !cancelled && setFound(ids))
        .catch(() => !cancelled && setFound([]));
    }, 200);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [search]);

  const shownThreads = found ? threads.filter((th) => found.includes(th.id)) : threads;

  function startRename(thread: Thread) {
    setRenamingId(thread.id);
    setRenameValue(thread.title);
  }

  function commitRename() {
    if (renamingId) {
      onRenameThread(renamingId, renameValue);
    }
    setRenamingId(null);
  }

  return (
    <>
      <div className="sidebar-nav">
        <button className="nav-item" onClick={onNewThread}>
          <span className="icon nav-plus">+</span>
          <span>{t("sidebar.newChat")}</span>
        </button>
        <button
          className={`nav-item ${page === "documents" ? "active" : ""}`}
          onClick={onOpenDocuments}
        >
          <span className="icon">{DocumentsIcon}</span>
          <span>{t("sidebar.documents")}</span>
        </button>
      </div>

      <div className="sidebar-section-label">{t("sidebar.recents")}</div>
      {threads.length > 0 && (
        <SidebarSearch value={search} placeholder={t("sidebar.searchChats")} onChange={setSearch} />
      )}
      <div className="thread-list">
        {threads.length === 0 ? (
          <div className="thread-list-empty">{t("sidebar.noConversations")}</div>
        ) : found && shownThreads.length === 0 ? (
          <div className="thread-list-empty">{t("sidebar.nothingFound", { query: search.trim() })}</div>
        ) : (
          shownThreads.map((thread) => {
            // Every file this chat has used, even if unticked since, whether
            // added here or picked from the Documents page.
            const threadDocs = documents.filter((d) => d.used_in.includes(thread.id));
            const isActive = thread.id === activeThreadId && page === "main";
            const importing = thread.id === activeThreadId ? importingFiles : [];
            const hasFiles = threadDocs.length > 0 || importing.length > 0;
            // A file being imported opens its chat's list so the progress is visible.
            const isOpen =
              hasFiles && (expanded.has(thread.id) || importing.length > 0);
            return (
              <div key={thread.id} className="thread-group">
                <div
                  className={`thread-item ${isActive ? "active" : ""}`}
                  onClick={() => onSelectThread(thread.id)}
                >
                  <RowChevron
                    show={hasFiles}
                    open={isOpen}
                    title={isOpen ? t("sidebar.hideFiles") : t("sidebar.showFiles")}
                    onToggle={() => toggleExpanded(thread.id)}
                  />
                  {renamingId === thread.id ? (
                    <RenameInput
                      value={renameValue}
                      onChange={setRenameValue}
                      onCommit={commitRename}
                      onCancel={() => setRenamingId(null)}
                    />
                  ) : (
                    <span
                      className="thread-item-title"
                      title={thread.title}
                      onDoubleClick={(e) => {
                        e.stopPropagation();
                        startRename(thread);
                      }}
                    >
                      {thread.title}
                    </span>
                  )}
                  <button
                    className="thread-item-rename"
                    title={t("sidebar.renameConversation")}
                    onClick={(e) => {
                      e.stopPropagation();
                      startRename(thread);
                    }}
                  >
                    ✎
                  </button>
                  <button
                    className="thread-item-delete"
                    title={t("sidebar.deleteConversation")}
                    onClick={(e) => {
                      e.stopPropagation();
                      onDeleteThread(thread.id);
                    }}
                  >
                    ×
                  </button>
                </div>
                {isOpen && (
                  <div className="thread-docs">
                    {threadDocs.map((doc) => (
                      <div
                        key={doc.id}
                        className={"thread-doc" + (preparingIds.includes(doc.id) ? " processing" : "")}
                        title={preparingIds.includes(doc.id) ? t("chat.analysingFile", { name: doc.filename }) : doc.filename}
                      >
                        {preparingIds.includes(doc.id) ? <Spinner /> : <span className="thread-doc-icon">▤</span>}
                        <span className="thread-doc-name">{doc.filename}</span>
                      </div>
                    ))}
                    {importing.map((name) => (
                      <div
                        key={name}
                        className="thread-doc processing"
                        title={t("sidebar.processing", { name })}
                      >
                        <Spinner />
                        <span className="thread-doc-name">{name}</span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </>
  );
}
