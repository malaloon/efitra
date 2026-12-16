import { useEffect, useMemo, useRef, useState } from "react";
import type { DocumentInfo } from "../../lib/types";
import { invoke } from "@tauri-apps/api/core";
import { currentLang, useT } from "../../i18n";

interface DocumentsPageProps {
  /** The chat on screen: ticking a file selects it there. */
  conversationId: string | null;
  onClose: () => void;
  /** Carries on a paused analysis. */
  onResume: (docId: string) => void;
  onDocumentsChanged: () => void;
}

/** Which documents the table shows: picked in the side menu. */
type Group = { kind: "all" } | { kind: "chat" } | { kind: "untagged" } | { kind: "tag"; tag: string };

function sameGroup(a: Group, b: Group): boolean {
  if (a.kind === "tag" && b.kind === "tag") return a.tag === b.tag;
  return a.kind === b.kind;
}

// Feather-style icons, as in the Settings menu.
const navIcon = {
  width: 16,
  height: 16,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 2,
  strokeLinecap: "round" as const,
  strokeLinejoin: "round" as const,
  "aria-hidden": true,
};
const FilesIcon = (
  <svg {...navIcon}>
    <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
    <path d="M14 2v6h6" />
  </svg>
);
const ChatIcon = (
  <svg {...navIcon}>
    <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
  </svg>
);
const TagIcon = (
  <svg {...navIcon}>
    <path d="M20.59 13.41 13.42 20.58a2 2 0 0 1-2.83 0L2 12V2h10l8.59 8.59a2 2 0 0 1 0 2.82z" />
    <path d="M7 7h.01" />
  </svg>
);

type SortKey = "filename" | "created_at" | "tag";
type SortDir = "asc" | "desc";

function formatDate(iso: string): string {
  try {
    return new Date(iso.replace(" ", "T") + "Z").toLocaleDateString(currentLang(), {
      year: "numeric",
      month: "short",
      day: "numeric",
    });
  } catch {
    return iso;
  }
}

export function DocumentsPage({ conversationId, onClose, onResume, onDocumentsChanged }: DocumentsPageProps) {
  const t = useT();
  const [documents, setDocuments] = useState<DocumentInfo[]>([]);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(new Set());
  const [editingTag, setEditingTag] = useState<string | null>(null);
  const [tagValue, setTagValue] = useState("");
  const [loading, setLoading] = useState(true);
  const [search, setSearch] = useState("");
  const [sortKey, setSortKey] = useState<SortKey>("created_at");
  const [sortDir, setSortDir] = useState<SortDir>("desc");
  const [group, setGroup] = useState<Group>({ kind: "all" });

  useEffect(() => {
    load();
  }, []);

  async function load() {
    try {
      const [docs, selected] = await Promise.all([
        invoke<DocumentInfo[]>("get_documents"),
        invoke<string[]>("get_selected_documents", { conversationId }),
      ]);
      setDocuments(docs.filter((d) => !d.chat_only));
      setSelectedIds(new Set(selected));
    } finally {
      setLoading(false);
    }
  }

  async function toggleSelected(doc: DocumentInfo) {
    const isSelected = selectedIds.has(doc.id);
    // Optimistic — the checkbox should feel instant, not wait on a round trip.
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (isSelected) next.delete(doc.id);
      else next.add(doc.id);
      return next;
    });
    try {
      await invoke(isSelected ? "deselect_document" : "select_document", { docId: doc.id, conversationId });
      // The sidebar lists each chat's files.
      onDocumentsChanged();
    } catch {
      // Revert on failure.
      setSelectedIds((prev) => {
        const next = new Set(prev);
        if (isSelected) next.add(doc.id);
        else next.delete(doc.id);
        return next;
      });
    }
  }

  // Header checkbox: includes every listed document (only those matching
  // the search), or leaves them all out when they're all already included.
  async function toggleAll() {
    const include = !visibleDocs.every((d) => selectedIds.has(d.id));
    const changed = visibleDocs.filter((d) => selectedIds.has(d.id) !== include);
    setSelectedIds((prev) => {
      const next = new Set(prev);
      for (const d of changed) {
        if (include) next.add(d.id);
        else next.delete(d.id);
      }
      return next;
    });
    const failed = new Set<string>();
    await Promise.all(
      changed.map((d) =>
        invoke(include ? "select_document" : "deselect_document", { docId: d.id, conversationId }).catch(() => {
          failed.add(d.id);
        })
      )
    );
    onDocumentsChanged();
    if (failed.size > 0) {
      setSelectedIds((prev) => {
        const next = new Set(prev);
        for (const id of failed) {
          if (include) next.delete(id);
          else next.add(id);
        }
        return next;
      });
    }
  }

  function startEditTag(doc: DocumentInfo) {
    setEditingTag(doc.id);
    setTagValue(doc.tag ?? "");
  }

  async function commitTag(doc: DocumentInfo) {
    const trimmed = tagValue.trim();
    setEditingTag(null);
    if (trimmed === (doc.tag ?? "")) return;
    await invoke("set_document_tag", { docId: doc.id, tag: trimmed || null });
    setDocuments((prev) =>
      prev.map((d) => (d.id === doc.id ? { ...d, tag: trimmed || null } : d))
    );
  }

  async function handleDelete(doc: DocumentInfo) {
    await invoke("delete_document", { docId: doc.id });
    setDocuments((prev) => prev.filter((d) => d.id !== doc.id));
    setSelectedIds((prev) => {
      const next = new Set(prev);
      next.delete(doc.id);
      return next;
    });
    onDocumentsChanged();
  }

  function toggleSort(key: SortKey) {
    if (sortKey === key) {
      setSortDir((d) => (d === "asc" ? "desc" : "asc"));
    } else {
      setSortKey(key);
      setSortDir("asc");
    }
  }

  // The side menu: every tag, A to Z, with how many documents have it.
  const tags = useMemo(() => {
    const counts = new Map<string, number>();
    for (const d of documents) if (d.tag) counts.set(d.tag, (counts.get(d.tag) ?? 0) + 1);
    return [...counts.entries()].sort((a, b) => a[0].localeCompare(b[0], currentLang()));
  }, [documents]);
  const untaggedCount = documents.filter((d) => !d.tag).length;

  // A tag renamed or removed takes its group with it: back to all.
  useEffect(() => {
    if (group.kind === "tag" && !tags.some(([tag]) => tag === group.tag)) setGroup({ kind: "all" });
    if (group.kind === "untagged" && untaggedCount === 0) setGroup({ kind: "all" });
  }, [tags, untaggedCount, group]);

  const groupDocs = useMemo(() => {
    switch (group.kind) {
      case "all":
        return documents;
      case "chat":
        return documents.filter((d) => selectedIds.has(d.id));
      case "untagged":
        return documents.filter((d) => !d.tag);
      case "tag":
        return documents.filter((d) => d.tag === group.tag);
    }
  }, [documents, selectedIds, group]);

  const visibleDocs = useMemo(() => {
    const q = search.trim().toLowerCase();
    const filtered = q
      ? groupDocs.filter(
          (d) =>
            d.filename.toLowerCase().includes(q) || (d.tag ?? "").toLowerCase().includes(q)
        )
      : groupDocs;

    const sorted = [...filtered].sort((a, b) => {
      let cmp = 0;
      if (sortKey === "filename") cmp = a.filename.localeCompare(b.filename);
      else if (sortKey === "created_at") cmp = a.created_at.localeCompare(b.created_at);
      else cmp = (a.tag ?? "").localeCompare(b.tag ?? "");
      return sortDir === "asc" ? cmp : -cmp;
    });
    return sorted;
  }, [groupDocs, search, sortKey, sortDir]);

  const includedCount = visibleDocs.filter((d) => selectedIds.has(d.id)).length;
  const allIncluded = visibleDocs.length > 0 && includedCount === visibleDocs.length;
  const selectAllRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate = includedCount > 0 && !allIncluded;
    }
  }, [includedCount, allIncluded]);

  function sortArrow(key: SortKey) {
    if (sortKey !== key) return "";
    return sortDir === "asc" ? " ▲" : " ▼";
  }

  function navItem(g: Group, icon: React.ReactNode, label: string, count: number) {
    return (
      <button
        key={g.kind === "tag" ? `tag:${g.tag}` : g.kind}
        className={`settings-nav-item ${sameGroup(group, g) ? "active" : ""}`}
        onClick={() => setGroup(g)}
      >
        <span className="settings-nav-icon">{icon}</span>
        <span className="docs-nav-label" title={label}>{label}</span>
        <span className="docs-nav-count">{count}</span>
      </button>
    );
  }

  const groupName =
    group.kind === "all"
      ? t("docs.group.all")
      : group.kind === "chat"
        ? t("docs.group.chat")
        : group.kind === "untagged"
          ? t("docs.untagged")
          : group.tag;

  return (
    <div className="settings-page">
      <div className="settings-body">
        <div className="settings-nav" data-tauri-drag-region>
          <button className="journal-back settings-back" onClick={onClose} title={t("settings.close")} aria-label={t("settings.close")}>
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
          <h2 className="settings-title">{t("docs.title")}</h2>
          {navItem({ kind: "all" }, FilesIcon, t("docs.group.all"), documents.length)}
          {navItem({ kind: "chat" }, ChatIcon, t("docs.group.chat"), selectedIds.size)}
          {/* Tags only once there is one: until then everything is untagged. */}
          {tags.length > 0 && <div className="docs-nav-heading">{t("docs.group.tags")}</div>}
          {tags.map(([tag, count]) => navItem({ kind: "tag", tag }, TagIcon, tag, count))}
          {tags.length > 0 && untaggedCount > 0 &&
            navItem({ kind: "untagged" }, TagIcon, t("docs.untagged"), untaggedCount)}
        </div>

        <div className="settings-main">
          <div className="settings-content">
            <div className="settings-section docs-section">
              <h3 className="docs-group-title">{groupName}</h3>
      <div className="documents-body">
        <p className="settings-hint">{t("docs.hint")}</p>

        <div className="search-field doc-search-field">
          <input
            className="doc-search"
            placeholder={t("docs.search")}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => e.key === "Escape" && setSearch("")}
          />
          {search && (
            <button className="search-clear" title={t("journal.list.clearSearch")} onClick={() => setSearch("")}>
              ✕
            </button>
          )}
        </div>

        {loading ? (
          <div className="settings-hint">{t("docs.loading")}</div>
        ) : documents.length === 0 ? (
          <div className="settings-hint">{t("docs.none")}</div>
        ) : visibleDocs.length === 0 ? (
          <div className="settings-hint">{t("docs.noMatch", { query: search })}</div>
        ) : (
          <div className="doc-table">
            <div className="doc-table-header">
              <span className="doc-col-check">
                <input
                  ref={selectAllRef}
                  type="checkbox"
                  checked={allIncluded}
                  onChange={toggleAll}
                  title={t(allIncluded ? "docs.includeNone" : "docs.includeAll")}
                />
              </span>
              <button className="doc-sort-btn" onClick={() => toggleSort("filename")}>
                {t("docs.name")}{sortArrow("filename")}
              </button>
              <button className="doc-sort-btn" onClick={() => toggleSort("created_at")}>
                {t("docs.date")}{sortArrow("created_at")}
              </button>
              <button className="doc-sort-btn" onClick={() => toggleSort("tag")}>
                {t("docs.tag")}{sortArrow("tag")}
              </button>
              <span className="doc-col-actions" />
            </div>
            {visibleDocs.map((doc) => (
              <div key={doc.id} className="doc-row">
                <span className="doc-col-check">
                  <input
                    type="checkbox"
                    checked={selectedIds.has(doc.id)}
                    onChange={() => toggleSelected(doc)}
                    title={t("docs.include")}
                  />
                </span>
                <span className="doc-col-name" title={doc.filename}>
                  <span className="doc-name-text">{doc.filename}</span>
                  {doc.paused && doc.chunks_left > 0 && (
                    <span className="doc-paused">
                      {t("docs.paused")}
                      <button
                        className="doc-resume-btn"
                        onClick={() => {
                          onResume(doc.id);
                          setDocuments((prev) => prev.map((d) => (d.id === doc.id ? { ...d, paused: false } : d)));
                        }}
                      >
                        {t("docs.resume")}
                      </button>
                    </span>
                  )}
                </span>
                <span className="doc-col-date">{formatDate(doc.created_at)}</span>
                <span className="doc-col-tag">
                  {editingTag === doc.id ? (
                    <input
                      className="doc-tag-input"
                      value={tagValue}
                      autoFocus
                      placeholder={t("docs.untagged")}
                      onChange={(e) => setTagValue(e.target.value)}
                      onBlur={() => commitTag(doc)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") commitTag(doc);
                        if (e.key === "Escape") setEditingTag(null);
                      }}
                    />
                  ) : (
                    <button className="doc-tag-pill" onClick={() => startEditTag(doc)}>
                      {doc.tag || t("docs.addTag")}
                    </button>
                  )}
                </span>
                <span className="doc-col-actions">
                  <button
                    className="doc-delete-btn"
                    title={t("docs.remove", { name: doc.filename })}
                    aria-label={t("docs.remove", { name: doc.filename })}
                    onClick={() => handleDelete(doc)}
                  >
                    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor"
                      strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                      <path d="M3 6h18" />
                      <path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2" />
                      <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" />
                      <path d="M10 11v6M14 11v6" />
                    </svg>
                  </button>
                </span>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
          </div>
        </div>
      </div>
    </div>
  );
}
