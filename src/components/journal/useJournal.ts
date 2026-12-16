import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { pickSaveFile } from "../../lib/pick";
import type { Highlight } from "./highlights";
import { currentLang, useT, type T } from "../../i18n";

export interface JournalEntry {
  id: string;
  journal_id: string;
  journal_name: string;
  title: string;
  content: string;
  highlights: Highlight[];
  /** "user", or "ai" / "ai_edited" for an entry drafted from a chat. */
  source: string;
  source_conversation_id: string | null;
  source_conversation_title: string;
  source_documents: DocRef[];
  source_model: string;
  created_at: string;
  updated_at: string;
  version_count: number;
}

export interface JournalBook {
  id: string;
  name: string;
  created_at: string;
  entry_count: number;
}

export interface DocRef {
  id: string;
  filename: string;
}

/** Where an AI draft of a chat came from. Sent along when it's saved. */
export interface DraftOrigin {
  conversation_id: string | null;
  conversation_title: string;
  documents: DocRef[];
  model: string;
  original_content: string;
}

/** What `journal_draft_from_chat` returns. */
export interface ChatJournalDraft {
  title: string;
  content: string;
  truncated: boolean;
  conversation_id: string;
  conversation_title: string;
  documents: DocRef[];
  model: string;
}

export interface Draft {
  title: string;
  content: string;
  highlights: Highlight[];
  /** Set while the page holds an AI draft of a chat that isn't saved yet. */
  origin?: DraftOrigin;
  truncated?: boolean;
  /** True while the model is still writing this draft into the page. */
  streaming?: boolean;
}

export interface EditState extends Draft {
  id: string;
}

const EMPTY_DRAFT: Draft = { title: "", content: "", highlights: [] };

function toEditState(e: JournalEntry): EditState {
  return { id: e.id, title: e.title, content: e.content, highlights: e.highlights };
}
const ACTIVE_KEY = "efitra.journal";

function loadActive(): string | null {
  try {
    return localStorage.getItem(ACTIVE_KEY);
  } catch {
    return null;
  }
}

function slug(name: string): string {
  return name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "journal";
}

// Journal state is shared by the sidebar (journals, entries, search) and the
// main view (entry list + writing page), so it lives in App through this hook. That
// also keeps unsent drafts — one per journal — across mode switches.
export function useJournal() {
  const t = useT();
  const [books, setBooks] = useState<JournalBook[]>([]);
  const [entries, setEntries] = useState<JournalEntry[]>([]);
  const [activeBookId, setActiveBookId] = useState<string | null>(loadActive);
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const [editing, setEditing] = useState<EditState | null>(null);
  // A journal opens on its list of entries; "write" is the writing page,
  // holding either the opened entry (`editing`) or the journal's draft.
  const [view, setView] = useState<"list" | "write">("list");
  const [deleteTarget, setDeleteTarget] = useState<JournalBook | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // The chat an entry was just drafted from and saved, so the list can
  // offer to delete it.
  const [savedChat, setSavedChat] = useState<{ id: string; title: string } | null>(null);
  const [search, setSearch] = useState("");
  const [results, setResults] = useState<JournalEntry[] | null>(null);
  const [searching, setSearching] = useState(false);
  const composerRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    load();
  }, []);

  // Search by meaning runs on the local embedding model, so debounce it.
  useEffect(() => {
    const q = search.trim();
    if (!q) {
      setResults(null);
      setSearching(false);
      return;
    }
    setSearching(true);
    // A slower earlier search must not overwrite a newer one (or fill the
    // results after the box was cleared): only the latest one answers.
    let cancelled = false;
    const timer = setTimeout(async () => {
      try {
        const found = await invoke<JournalEntry[]>("journal_search", { query: q });
        if (!cancelled) setResults(found);
      } catch (err) {
        if (!cancelled) setError(t("journal.msg.searchFailed", { error: String(err) }));
      } finally {
        if (!cancelled) setSearching(false);
      }
    }, 350);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [search]);

  function rememberActive(id: string | null) {
    setActiveBookId(id);
    try {
      if (id) localStorage.setItem(ACTIVE_KEY, id);
      else localStorage.removeItem(ACTIVE_KEY);
    } catch {
      // Storage unavailable — the last journal just won't be remembered.
    }
  }

  async function load() {
    try {
      const [b, e] = await Promise.all([
        invoke<JournalBook[]>("journal_books"),
        invoke<JournalEntry[]>("journal_list"),
      ]);
      setBooks(b);
      setEntries(e);
      setActiveBookId((cur) => (cur && b.some((x) => x.id === cur) ? cur : b[0]?.id ?? null));
    } catch (err) {
      setError(t("journal.msg.loadFailed", { error: String(err) }));
    }
  }

  const activeBook = books.find((b) => b.id === activeBookId) ?? null;
  const draft = (activeBookId && drafts[activeBookId]) || EMPTY_DRAFT;

  function entriesOf(bookId: string): JournalEntry[] {
    return entries.filter((e) => e.journal_id === bookId);
  }

  function editDirty(): boolean {
    if (!editing) return false;
    const e = entries.find((x) => x.id === editing.id);
    return (
      !!e &&
      (e.title !== editing.title ||
        e.content !== editing.content ||
        JSON.stringify(e.highlights) !== JSON.stringify(editing.highlights))
    );
  }

  function confirmDiscardEdit(): boolean {
    return !editDirty() || window.confirm(t("journal.msg.discardChanges"));
  }

  /** Show a journal's list of entries, or with `entryId` that entry's writing page. */
  function openBook(id: string, entryId: string | null = null) {
    const target = entryId ? entries.find((e) => e.id === entryId) ?? null : null;
    if ((editing?.id ?? null) !== (target?.id ?? null) && !confirmDiscardEdit()) return;
    setEditing(target && toEditState(target));
    setView(target ? "write" : "list");
    rememberActive(id);
    setError(null);
    setNotice(null);
    setSavedChat(null);
  }

  /** The writing page for a new entry (or the journal's unsaved draft). */
  function newEntry() {
    if (activeBookId) startEntry(activeBookId);
  }

  /** The writing page for a new entry in `bookId`, which becomes the active journal. */
  function startEntry(bookId: string) {
    if (!confirmDiscardEdit()) return;
    setEditing(null);
    setView("write");
    rememberActive(bookId);
    setError(null);
    setNotice(null);
    setSavedChat(null);
    focusComposer();
  }

  /** Back to the current journal's list. An unsaved new entry is kept as its draft. */
  function showList() {
    if (!confirmDiscardEdit()) return;
    setEditing(null);
    setView("list");
    setError(null);
    setNotice(null);
  }

  function focusComposer() {
    setTimeout(() => composerRef.current?.focus(), 0);
  }

  function setDraft(patch: Partial<Draft>) {
    if (!activeBookId) return;
    setDrafts((d) => ({ ...d, [activeBookId]: { ...(d[activeBookId] ?? EMPTY_DRAFT), ...patch } }));
  }

  /** Creates a journal and opens it. Returns its id, or null if it failed. */
  async function createBook(name: string): Promise<string | null> {
    try {
      const book = await invoke<JournalBook>("journal_book_create", { name });
      await load();
      openBook(book.id);
      focusComposer();
      return book.id;
    } catch (err) {
      setError(`${err}`);
      return null;
    }
  }

  /**
   * Opens an empty draft that the model's text will stream into. Returns the
   * journal the draft is in, or null if the user chose to keep what they
   * were writing instead.
   */
  function beginChatDraft(target?: string): string | null {
    const bookId = target ?? activeBookId ?? books[0]?.id;
    if (!bookId) {
      setError(t("journal.msg.createFirst"));
      return null;
    }
    if (!confirmDiscardEdit()) return null;
    if (drafts[bookId]?.content.trim() && !window.confirm(t("journal.msg.replaceDraft"))) {
      return null;
    }
    setEditing(null);
    setView("write");
    setDrafts((d) => ({ ...d, [bookId]: { ...EMPTY_DRAFT, streaming: true } }));
    rememberActive(bookId);
    setError(null);
    setNotice(null);
    return bookId;
  }

  /** The entry so far, while the model is still writing it. */
  function streamChatDraft(bookId: string, title: string, content: string) {
    setDrafts((d) => (d[bookId]?.streaming ? { ...d, [bookId]: { ...d[bookId], title, content } } : d));
  }

  /** The finished draft, ready for the user to review. */
  function finishChatDraft(bookId: string, result: ChatJournalDraft) {
    setDrafts((d) => ({
      ...d,
      [bookId]: {
        title: result.title,
        content: result.content,
        highlights: [],
        origin: {
          conversation_id: result.conversation_id,
          conversation_title: result.conversation_title,
          documents: result.documents,
          model: result.model,
          original_content: result.content,
        },
        truncated: result.truncated,
      },
    }));
  }

  /** Drops a draft that failed before it was finished. */
  function failChatDraft(bookId: string) {
    setDrafts((d) => ({ ...d, [bookId]: EMPTY_DRAFT }));
  }

  /** Moves the unsaved draft to another journal, so it's saved there. */
  function moveDraft(toId: string) {
    if (!activeBookId || toId === activeBookId) return;
    if (drafts[toId]?.content.trim() && !window.confirm(t("journal.msg.replaceInTarget"))) return;
    setDrafts((d) => ({ ...d, [toId]: d[activeBookId] ?? EMPTY_DRAFT, [activeBookId]: EMPTY_DRAFT }));
    rememberActive(toId);
  }

  /** Creates a journal named `name` and moves the unsaved draft into it. */
  async function moveDraftToNewBook(name: string) {
    const from = activeBookId;
    if (!from) return;
    try {
      const book = await invoke<JournalBook>("journal_book_create", { name });
      await load();
      setDrafts((d) => ({ ...d, [book.id]: d[from] ?? EMPTY_DRAFT, [from]: EMPTY_DRAFT }));
      rememberActive(book.id);
    } catch (err) {
      setError(`${err}`);
    }
  }

  function discardDraft() {
    if (!activeBookId) return;
    setDrafts((d) => ({ ...d, [activeBookId]: EMPTY_DRAFT }));
  }

  async function renameBook(id: string, name: string) {
    try {
      await invoke("journal_book_rename", { id, name });
      await load();
    } catch (err) {
      setError(`${err}`);
    }
  }

  /** Returns true if the file was written. */
  async function exportBook(book: JournalBook): Promise<boolean> {
    setError(null);
    setNotice(null);
    const today = new Date().toISOString().slice(0, 10);
    const path = await pickSaveFile({
      defaultName: `efitra-${slug(book.name)}-${today}.md`,
      filterName: "Markdown",
      extensions: ["md"],
    });
    if (!path) return false; // dialog closed
    try {
      await invoke("journal_export", { journalId: book.id, path });
      setNotice(t("journal.msg.exported", { name: book.name }));
      return true;
    } catch (err) {
      setError(`${err}`);
      return false;
    }
  }

  async function deleteBook(book: JournalBook) {
    try {
      await invoke("journal_book_delete", { id: book.id });
      setDrafts(({ [book.id]: _, ...rest }) => rest);
      setResults((r) => r?.filter((e) => e.journal_id !== book.id) ?? null);
      if (editing && entries.find((e) => e.id === editing.id)?.journal_id === book.id) setEditing(null);
      if (book.id === activeBookId) rememberActive(books.find((b) => b.id !== book.id)?.id ?? null);
      setDeleteTarget(null);
      await load();
    } catch (err) {
      setError(t("journal.msg.deleteFailed", { error: String(err) }));
    }
  }

  async function saveDraft() {
    if (!activeBookId || !draft.content.trim() || saving) return;
    setSaving(true);
    setError(null);
    try {
      await invoke<JournalEntry>("journal_create", {
        journalId: activeBookId,
        title: draft.title,
        content: draft.content,
        highlights: draft.highlights,
        origin: draft.origin ?? null,
      });
      setDrafts((d) => ({ ...d, [activeBookId]: EMPTY_DRAFT }));
      await load();
      setView("list");
      const origin = draft.origin;
      setSavedChat(origin?.conversation_id ? { id: origin.conversation_id, title: origin.conversation_title } : null);
      setNotice(t("journal.msg.savedTo", { name: activeBook?.name ?? t("journal.msg.yourJournal") }));
    } catch (err) {
      setError(t("journal.msg.saveFailed", { error: String(err) }));
    } finally {
      setSaving(false);
    }
  }

  async function saveEdit() {
    if (!editing || !editing.content.trim() || saving) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await invoke<JournalEntry>("journal_update", {
        id: editing.id,
        title: editing.title,
        content: editing.content,
        highlights: editing.highlights,
      });
      setEditing(toEditState(saved));
      await load();
      setNotice(t("journal.msg.changesSaved"));
    } catch (err) {
      setError(t("journal.msg.saveFailed", { error: String(err) }));
    } finally {
      setSaving(false);
    }
  }

  async function deleteEntry(e: JournalEntry) {
    if (!window.confirm(t("journal.msg.deleteEntry"))) return;
    try {
      await invoke("journal_delete", { id: e.id });
      if (editing?.id === e.id) {
        setEditing(null);
        setView("list");
      }
      setResults((r) => r?.filter((x) => x.id !== e.id) ?? null);
      await load();
    } catch (err) {
      setError(t("journal.msg.deleteFailed", { error: String(err) }));
    }
  }

  return {
    books,
    entriesOf,
    activeBook,
    openBook,
    createBook,
    renameBook,
    exportBook,
    deleteBook,
    deleteTarget,
    setDeleteTarget,
    draft,
    setDraft,
    saveDraft,
    beginChatDraft,
    streamChatDraft,
    finishChatDraft,
    failChatDraft,
    moveDraft,
    moveDraftToNewBook,
    discardDraft,
    composerRef,
    focusComposer,
    editing,
    setEditing,
    view,
    newEntry,
    startEntry,
    showList,
    editDirty,
    entryById: (id: string) => entries.find((e) => e.id === id),
    saveEdit,
    deleteEntry,
    saving,
    error,
    notice,
    savedChat,
    clearSavedChat: () => setSavedChat(null),
    search,
    setSearch,
    searching,
    results,
  };
}

export type Journal = ReturnType<typeof useJournal>;

// SQLite's datetime('now') is UTC without a zone marker.
function parseUtc(s: string): Date {
  return new Date(s.replace(" ", "T") + "Z");
}

export function formatShortDate(s: string): string {
  const d = parseUtc(s);
  if (isNaN(d.getTime())) return s;
  const sameYear = d.getFullYear() === new Date().getFullYear();
  return d.toLocaleDateString(currentLang(), sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" });
}

/** "12 Oct, 11:41" (with the year if it isn't this year), or just "17:55" when `sameDayAs` is the same day. */
export function formatStamp(s: string, sameDayAs?: string): string {
  const d = parseUtc(s);
  if (isNaN(d.getTime())) return s;
  const time = d.toLocaleTimeString(currentLang(), { hour: "2-digit", minute: "2-digit" });
  const other = sameDayAs ? parseUtc(sameDayAs) : null;
  if (other && other.toDateString() === d.toDateString()) return time;
  return `${formatShortDate(s)}, ${time}`;
}

/** `Drafted by AI from chat "…", edited by you` — null for the user's own entries. */
export function originLabel(t: T, e: JournalEntry): string | null {
  if (!e.source.startsWith("ai")) return null;
  let label = e.source_conversation_title
    ? t("journal.origin.fromChat", { title: e.source_conversation_title })
    : t("journal.origin.fromAChat");
  if (e.source === "ai_edited") label += t("journal.origin.edited");
  return label;
}

/** The entry's title, or its first line when it has none. */
export function entryTitle(e: JournalEntry): string {
  if (e.title.trim()) return e.title.trim();
  const firstLine = e.content.trim().split("\n")[0] ?? "";
  return firstLine.length > 60 ? firstLine.slice(0, 60) + "…" : firstLine || "…";
}

/** "29 Sept 2026, 13:23" in the user's locale: the entry list's date column. */
export function formatRowDate(s: string): string {
  const d = parseUtc(s);
  return isNaN(d.getTime())
    ? s
    : d.toLocaleString(currentLang(), { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
}
