import { useState, useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { pickFiles } from "./lib/pick";
import { Sidebar, loadSidebarCollapsed, saveSidebarCollapsed, type Mode, type Page } from "./components/shell/Sidebar";
import { TopBar } from "./components/shell/WindowBar";
import { ChatPanel } from "./components/chat/ChatPanel";
import { SettingsPage } from "./components/settings/SettingsPage";
import type { UpdateInfo } from "./components/settings/UpdatesSection";
import { DocumentsPage } from "./components/documents/DocumentsPage";
import { JournalView } from "./components/journal/JournalView";
import { JournalList } from "./components/journal/JournalList";
import { DeleteJournalDialog } from "./components/journal/DeleteJournalDialog";
import { NameJournalDialog } from "./components/journal/NameJournalDialog";
import { useJournal, type ChatJournalDraft } from "./components/journal/useJournal";
import { OnboardingFlow } from "./components/onboarding/OnboardingFlow";
import { useT } from "./i18n";
import { loadJournalLanguage } from "./lib/journalLanguage";
import type { LocalStatus } from "./lib/modes";
import type { DocumentInfo, Message, Thread } from "./lib/types";

/** A scanned PDF being read: page `page` of `pages` scanned pages. */
interface ImportPages {
  page: number;
  pages: number;
}

/** The "documents-preparing" event: documents not ready for search yet. */
interface Preparing {
  document_ids: string[];
  done: number;
  total: number;
  /** Estimated by the backend from its speed; null until known. */
  seconds_left: number | null;
}

/** Whole minutes still to go, or null while unknown or under a minute. */
function minutesLeft(seconds: number | null): number | null {
  return seconds === null || seconds < 60 ? null : Math.ceil(seconds / 60);
}

interface ImportResult {
  id: string;
  filename: string;
  word_count: number;
  status: "stuffed" | "indexed" | "table";
}

const IMPORT_EXTENSIONS = [
  "pdf", "docx", "xlsx", "xlsm", "xls", "ods", "csv", "html", "htm", "txt", "md", "json", "log", "xml",
  "png", "jpg", "jpeg", "tiff", "tif", "bmp",
];

function basename(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/** Set once the check at start ran in this launch. */
let updateCheckedAtStart = false;

function App() {
  const t = useT();
  // Whether the local model engine (llama.cpp, shipped with Efitra) is
  // there. "starting" until the first check.
  const [localStatus, setLocalStatus] = useState<LocalStatus>("starting");
  const [selectedModel, setSelectedModel] = useState("");
  // Always opens on Chat; the Chat/Journal choice isn't remembered.
  const [mode, setMode] = useState<Mode>("chat");
  const [page, setPage] = useState<Page>("main");
  // A newer version found by the check at start (when turned on), and
  // whether Settings opens on About to show it.
  const [foundUpdate, setFoundUpdate] = useState<UpdateInfo | null>(null);
  const [updateDismissed, setUpdateDismissed] = useState(false);
  const [settingsOn, setSettingsOn] = useState<"about" | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(loadSidebarCollapsed);
  const [hasProvider, setHasProvider] = useState(false);
  const [showOnboarding, setShowOnboarding] = useState(false);
  const [checkingSetup, setCheckingSetup] = useState(true);
  const [threads, setThreads] = useState<Thread[]>([]);
  const [activeThreadId, setActiveThreadId] = useState<string | null>(null);
  // The chat on screen, for commands: they say which chat they are for, so
  // switching chats while one runs (a long import) can't send it elsewhere.
  // A ref, so callbacks made before a switch still read the current chat.
  const chatRef = useRef<string | null>(null);
  function showChat(id: string) {
    chatRef.current = id;
    setActiveThreadId(id);
  }
  const [initialMessages, setInitialMessages] = useState<Message[]>([]);
  const [documents, setDocuments] = useState<DocumentInfo[]>([]);
  // The documents the current chat can see (named above the message box).
  const [selectedDocIds, setSelectedDocIds] = useState<string[]>([]);
  const [importingFiles, setImportingFiles] = useState<string[]>([]);
  // Scanned pages read so far, by file name, while a PDF is imported.
  const [importPages, setImportPages] = useState<Record<string, ImportPages>>({});
  // Documents still being prepared for questions (search vectors), after
  // their import has finished.
  const [preparing, setPreparing] = useState<Preparing>({ document_ids: [], done: 0, total: 0, seconds_left: null });
  const [importError, setImportError] = useState<string | null>(null);
  const [draftingJournal, setDraftingJournal] = useState(false);
  const [draftError, setDraftError] = useState<string | null>(null);
  // "Save to journal" with no journal yet waits here while one is named.
  const [namingJournalFor, setNamingJournalFor] = useState<Message[] | null>(null);
  // A chat with chat-only files waits for this confirmation to be deleted.
  const [pendingDelete, setPendingDelete] = useState<{ id: string; files: string[] } | null>(null);

  useEffect(() => {
    const pages = listen<{ name: string } & ImportPages>("document-progress", (e) => {
      const { name, page, pages } = e.payload;
      setImportPages((prev) => ({ ...prev, [name]: { page, pages } }));
    });
    const ready = listen<Preparing>("documents-preparing", (e) => {
      setPreparing(e.payload);
      // A run ended: refresh how far each file got (shown when paused).
      if (e.payload.document_ids.length === 0) loadDocuments();
    });
    return () => {
      pages.then((f) => f());
      ready.then((f) => f());
    };
  }, []);

  // Check for a new version once per launch, only if the user turned it
  // on (App lock remounts this page after each unlock: checked once).
  useEffect(() => {
    if (updateCheckedAtStart) return;
    updateCheckedAtStart = true;
    invoke<boolean>("update_check_at_start")
      .then((on) => (on ? invoke<UpdateInfo | null>("update_check") : null))
      .then((u) => u && setFoundUpdate(u))
      .catch(() => {
        // Offline or the release page unreachable: try again next launch.
      });
  }, []);

  useEffect(() => {
    initialCheck();
    loadThreads();
    // The chat the backend starts on, until the user opens another.
    invoke<string>("current_thread")
      .then((id) => {
        if (!chatRef.current) showChat(id);
      })
      .catch(() => {})
      .finally(() => loadDocuments());
  }, []);

  // Measure how much text the chosen local model can take on this machine
  // (once per model; instant after that). Runs in the background: a
  // message sent meanwhile just waits for it.
  useEffect(() => {
    if (!selectedModel) return;
    invoke<number>("prepare_model", { model: selectedModel }).catch(() => {
      // Not measured: the default size is used until the next try.
    });
  }, [selectedModel]);

  const journal = useJournal();

  useEffect(() => {
    checkLocal();
    if (page !== "settings") {
      checkProviders();
      return;
    }
    // Settings shows the local status: keep it live while it's open.
    const timer = setInterval(checkLocal, 5000);
    return () => clearInterval(timer);
  }, [page]);

  function handleModeChange(next: Mode) {
    setMode(next);
    setPage("main");
  }

  async function initialCheck() {
    setCheckingSetup(true);
    const models = await checkLocal();
    const hasCloudProvider = await checkProviders();
    if (models <= 0 && !hasCloudProvider) {
      setShowOnboarding(true);
    }
    if (models < 0) setLocalStatus("off");
    setCheckingSetup(false);
  }

  /** Number of local chat models, or -1 when the local engine is missing. */
  async function checkLocal(): Promise<number> {
    try {
      const connected = await invoke<boolean>("check_local_runtime");
      if (!connected) throw new Error("not connected");
      setLocalStatus("connected");
      const modelList = await invoke<string[]>("list_models");
      // From the current value, not this render's: Settings calls this on a
      // timer made when it opened, and its `selectedModel` would be stale,
      // switching the user's pick back every 5 seconds. A pick that was
      // removed falls back to the first model too.
      if (modelList.length > 0) {
        setSelectedModel((cur) => (cur && modelList.includes(cur) ? cur : modelList[0]));
      }
      return modelList.length;
    } catch {
      // While still starting, a miss just means "not yet".
      setLocalStatus((s) => (s === "starting" ? s : "off"));
      return -1;
    }
  }

  async function checkProviders(): Promise<boolean> {
    try {
      const providers = await invoke<Array<{ id: string }>>("get_providers");
      const has = providers.length > 0;
      setHasProvider(has);
      return has;
    } catch {
      setHasProvider(false);
      return false;
    }
  }

  async function handleOnboardingComplete() {
    setShowOnboarding(false);
    await checkLocal();
    await checkProviders();
  }

  async function loadThreads() {
    try {
      const list = await invoke<Thread[]>("list_threads");
      setThreads(list);
    } catch {
      setThreads([]);
    }
  }

  async function handleNewThread() {
    const id = await invoke<string>("new_thread");
    showChat(id);
    setInitialMessages([]);
    setPage("main");
    loadDocuments();
  }

  async function handleSelectThread(id: string) {
    const msgs = await invoke<Message[]>("switch_thread", { threadId: id });
    showChat(id);
    setInitialMessages(msgs);
    setPage("main");
    loadDocuments();
  }

  // A chat with files kept only for it asks first: they go with it.
  async function handleDeleteThread(id: string) {
    const files = documents.filter((d) => d.chat_only === id).map((d) => d.filename);
    if (files.length > 0) {
      setPendingDelete({ id, files });
      return;
    }
    await deleteThread(id);
  }

  async function deleteThread(id: string) {
    setPendingDelete(null);
    await invoke("delete_thread", { threadId: id });
    if (id === activeThreadId) {
      await handleNewThread();
    }
    await loadThreads();
    await loadDocuments();
  }

  async function handleRenameThread(id: string, title: string) {
    await invoke("rename_thread", { threadId: id, title });
    await loadThreads();
  }

  async function loadDocuments() {
    try {
      const [docs, selected] = await Promise.all([
        invoke<DocumentInfo[]>("get_documents"),
        invoke<string[]>("get_selected_documents", { conversationId: chatRef.current }),
      ]);
      setDocuments(docs);
      setSelectedDocIds(selected);
    } catch {
      // Database not ready yet: the sidebar just shows no files.
    }
  }

  async function handleAttach() {
    setImportError(null);
    const paths = await pickFiles({ filterName: t("app.allSupportedFiles"), extensions: IMPORT_EXTENSIONS });
    if (paths.length === 0) return; // dialog closed
    // The chat the files were added in, even if the user switches meanwhile.
    const conversationId = chatRef.current;
    for (const filePath of paths) {
      const name = basename(filePath);
      setImportingFiles((prev) => [...prev, name]);
      try {
        await invoke<ImportResult>("import_document", { filePath, conversationId });
        await loadDocuments();
      } catch (err) {
        // The backend's code for a file it couldn't read, said in the app's language.
        const codes: Record<string, Parameters<typeof t>[0]> = {
          unreadable_file: "app.unreadableFile",
          unreadable_image: "app.unreadableImage",
          unsupported_file: "app.unsupportedFile",
          reader_missing: "app.readerMissing",
          file_too_large: "app.fileTooLarge",
        };
        const code = codes[String(err)];
        setImportError(code ? t(code, { name }) : t("app.importFailed", { name, error: String(err) }));
      } finally {
        // One entry off the list: another file of the same name may still
        // be importing (added while this one was).
        setImportingFiles((prev) => {
          const i = prev.indexOf(name);
          return i < 0 ? prev : [...prev.slice(0, i), ...prev.slice(i + 1)];
        });
        // Its page count goes; one still importing sends it again.
        setImportPages(({ [name]: _, ...rest }) => rest);
      }
    }
  }

  // Drafts a journal entry from the chat on the local model. The page opens at
  // once and the text streams in as it's written; the user reviews and saves
  // it when it's done.
  async function handleSaveToJournal(messages: Message[], target?: string) {
    if (!selectedModel) return;
    if (!target && journal.books.length === 0) {
      setNamingJournalFor(messages);
      return;
    }
    const journalLanguage = loadJournalLanguage();
    const bookId = journal.beginChatDraft(target);
    if (!bookId) return;
    handleModeChange("journal");
    setDraftingJournal(true);
    setDraftError(null);
    const unlisten = await listen<{ title: string; content: string }>("journal-draft-progress", (e) =>
      journal.streamChatDraft(bookId, e.payload.title, e.payload.content),
    );
    try {
      const lines = messages.map((m) => ({ role: m.role, content: m.content }));
      const result = await invoke<ChatJournalDraft>("journal_draft_from_chat", {
        messages: lines,
        model: selectedModel,
        language: journalLanguage === "chat" ? null : journalLanguage,
        conversationId: chatRef.current,
      });
      journal.finishChatDraft(bookId, result);
    } catch (err) {
      journal.failChatDraft(bookId);
      handleModeChange("chat");
      // Stopped by the user: back to the chat, no error.
      if (String(err) !== "stopped") setDraftError(t("app.draftFailed", { error: String(err) }));
    } finally {
      unlisten();
      setDraftingJournal(false);
    }
  }

  // "Keep / Only for this chat" after an import, or "Keep in Efitra" later.
  async function handleSetChatOnly(docId: string, chatOnly: boolean) {
    try {
      await invoke("set_document_chat_only", { docId, chatOnly, conversationId: chatRef.current });
    } finally {
      await loadDocuments();
    }
  }

  // × on a chat-only file: it isn't kept anywhere else, so it's erased.
  async function handleEraseDocument(docId: string) {
    try {
      await invoke("delete_document", { docId });
    } finally {
      await loadDocuments();
    }
  }

  async function handleDeselectDocument(docId: string) {
    setSelectedDocIds((prev) => prev.filter((id) => id !== docId));
    try {
      await invoke("deselect_document", { docId, conversationId: chatRef.current });
    } finally {
      loadDocuments();
    }
  }

  // Pause: the backend stops after the batch it is on and keeps what's done.
  async function handlePauseAnalysis(ids: string[]) {
    // Shown as paused at once, not only when that batch is done.
    setDocuments((prev) => prev.map((d) => (ids.includes(d.id) ? { ...d, paused: true } : d)));
    try {
      await invoke("pause_documents", { docIds: ids });
    } finally {
      loadDocuments();
    }
  }

  async function handleResumeAnalysis(ids: string[]) {
    try {
      await invoke("resume_documents", { docIds: ids });
    } finally {
      loadDocuments();
    }
  }

  async function handleOpenChat(conversationId: string) {
    handleModeChange("chat");
    await handleSelectThread(conversationId);
  }

  if (checkingSetup) {
    return (
      <div className="app-frame">
        <TopBar />
        <div className="app-layout">
          <div className="main-content">
            <div className="welcome-screen">
              <h2>{t("app.loading")}</h2>
            </div>
          </div>
        </div>
      </div>
    );
  }

  if (showOnboarding) {
    return (
      <div className="app-frame">
        <TopBar />
        <div className="app-layout">
          <div className="main-content">
            <OnboardingFlow onComplete={handleOnboardingComplete} />
          </div>
        </div>
      </div>
    );
  }

  const hasLocalModel = localStatus === "connected" && !!selectedModel;
  const canChat = hasLocalModel || hasProvider;
  // Being analysed now (a paused file leaves the pill at once, even though
  // the backend still finishes the batch it is on).
  const analysing = documents.filter((d) => preparing.document_ids.includes(d.id) && !d.paused);
  // This chat's files whose analysis is paused: the pill offers Resume.
  const pausedHere = documents.filter((d) => d.paused && d.chunks_left > 0 && selectedDocIds.includes(d.id));
  const pausedChunks = pausedHere.reduce((n, d) => n + d.chunk_count, 0);
  const pausedProgress =
    pausedChunks > 0 ? 1 - pausedHere.reduce((n, d) => n + d.chunks_left, 0) / pausedChunks : null;

  return (
    <div className="app-frame">
      <TopBar
        mode={mode}
        onModeChange={handleModeChange}
        sidebarCollapsed={sidebarCollapsed}
        onToggleSidebar={() => {
          saveSidebarCollapsed(!sidebarCollapsed);
          setSidebarCollapsed(!sidebarCollapsed);
        }}
      />
      <div className="app-layout">
        <Sidebar
          mode={mode}
          collapsed={sidebarCollapsed}
          page={page}
          threads={threads}
          activeThreadId={activeThreadId}
          onNewThread={handleNewThread}
          onSelectThread={handleSelectThread}
          onDeleteThread={handleDeleteThread}
          onRenameThread={handleRenameThread}
          onOpenSettings={() => setPage("settings")}
          onOpenDocuments={() => setPage("documents")}
          documents={documents}
          importingFiles={importingFiles}
          preparingIds={analysing.map((d) => d.id)}
          journal={journal}
          onShowJournal={() => setPage("main")}
        />
        <div className="main-content">
          {page === "documents" ? (
            <DocumentsPage
              conversationId={activeThreadId}
              onClose={() => setPage("main")}
              onResume={(id) => handleResumeAnalysis([id])}
              onDocumentsChanged={loadDocuments}
            />
          ) : page === "settings" ? (
            <SettingsPage
              onClose={() => {
                setPage("main");
                setSettingsOn(null);
              }}
              initialCategory={settingsOn ?? undefined}
              foundUpdate={foundUpdate}
              selectedModel={selectedModel}
              onSelectModel={setSelectedModel}
              localStatus={localStatus}
            />
          ) : mode === "journal" && journal.view === "list" ? (
            <JournalList
              journal={journal}
              chatExists={(id) => threads.some((t) => t.id === id)}
              onDeleteChat={handleDeleteThread}
            />
          ) : mode === "journal" ? (
            <JournalView
              key={`${journal.activeBook?.id}:${journal.editing?.id ?? "new"}`}
              journal={journal}
              localModel={hasLocalModel ? selectedModel : null}
              onOpenChat={handleOpenChat}
              chatExists={(id) => threads.some((t) => t.id === id)}
              onStopDraft={() => invoke("stop_generation", { task: "draft" })}
            />
          ) : null}
          {/* The chat stays mounted while another page shows, so a reply
              still being written carries on and is there on return. */}
          <div style={{ display: page === "main" && mode === "chat" ? "contents" : "none" }}>
            {!canChat && (
              <div className="setup-banner">
                <span>{t("app.notSetUp")}</span>
                <span>{t("app.goToSettings")}</span>
              </div>
            )}
            {foundUpdate && !updateDismissed && (
              <div className="setup-banner update-banner">
                <span>{t("app.updateAvailable", { version: foundUpdate.version })}</span>
                <span className="composer-spacer" />
                <button
                  className="btn-sm primary"
                  onClick={() => {
                    setSettingsOn("about");
                    setPage("settings");
                  }}
                >
                  {t("app.seeUpdate")}
                </button>
                <button className="hl-clear" title={t("app.later")} aria-label={t("app.later")} onClick={() => setUpdateDismissed(true)}>
                  ✕
                </button>
              </div>
            )}
            {importError && <div className="setup-banner">{importError}</div>}
            {draftError && <div className="setup-banner">{draftError}</div>}
            <ChatPanel
              key={activeThreadId ?? "current"}
              conversationId={activeThreadId}
              disabled={!canChat}
              selectedModel={selectedModel}
              hasLocalModel={hasLocalModel}
              hasProvider={hasProvider}
              localStatus={localStatus}
              onAttach={handleAttach}
              initialMessages={initialMessages}
              onActivity={() => { loadThreads(); loadDocuments(); }}
              importingFiles={importingFiles}
              importPages={importPages}
              preparingDocs={analysing}
              preparingProgress={preparing.total > 0 ? preparing.done / preparing.total : null}
              preparingMinutesLeft={minutesLeft(preparing.seconds_left)}
              onStopPreparing={() => handlePauseAnalysis(analysing.map((d) => d.id))}
              pausedDocs={pausedHere}
              pausedProgress={pausedProgress}
              onResumePaused={() => handleResumeAnalysis(pausedHere.map((d) => d.id))}
              onSaveToJournal={handleSaveToJournal}
              draftingJournal={draftingJournal}
              onOpenSettings={() => setPage("settings")}
              selectedDocs={documents.filter((d) => selectedDocIds.includes(d.id))}
              onDeselectDocument={handleDeselectDocument}
            onSetChatOnly={handleSetChatOnly}
            onEraseDocument={handleEraseDocument}
              onOpenDocuments={() => setPage("documents")}
            />
          </div>
        </div>
      </div>
      <DeleteJournalDialog journal={journal} />
      {namingJournalFor && (
        <NameJournalDialog
          onCancel={() => setNamingJournalFor(null)}
          onCreate={async (name) => {
            const messages = namingJournalFor;
            setNamingJournalFor(null);
            const bookId = await journal.createBook(name);
            if (bookId) handleSaveToJournal(messages, bookId);
          }}
        />
      )}
      {pendingDelete && (
        <div className="dialog-backdrop" onClick={() => setPendingDelete(null)}>
          <div className="dialog" role="alertdialog" onClick={(e) => e.stopPropagation()}>
            <h3>{t("chat.chatOnly.deleteTitle")}</h3>
            <p>{t("chat.chatOnly.deleteText")}</p>
            <p>
              {t("chat.chatOnly.deleteFiles", {
                count: pendingDelete.files.length,
                names: pendingDelete.files.join(", "),
              })}
            </p>
            <div className="dialog-actions">
              <button className="btn-sm" onClick={() => setPendingDelete(null)}>
                {t("chat.chatOnly.cancel")}
              </button>
              <button className="btn-sm danger solid" onClick={() => deleteThread(pendingDelete.id)}>
                {t("chat.chatOnly.delete")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
