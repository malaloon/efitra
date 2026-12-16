import { useState } from "react";
import type { Journal } from "../journal/useJournal";
import { useT } from "../../i18n";
import type { DocumentInfo, Thread } from "../../lib/types";
import { SettingsIcon } from "./icons";
import { ChatNav } from "./ChatNav";
import { JournalNav } from "./JournalNav";

export type Mode = "chat" | "journal";
export type Page = "main" | "documents" | "settings";

export interface SidebarProps {
  mode: Mode;
  /** Hidden entirely; toggled from the top bar. */
  collapsed: boolean;
  page: Page;
  threads: Thread[];
  activeThreadId: string | null;
  onNewThread: () => void;
  onSelectThread: (id: string) => void;
  onDeleteThread: (id: string) => void;
  onRenameThread: (id: string, title: string) => void;
  onOpenSettings: () => void;
  onOpenDocuments: () => void;
  documents: DocumentInfo[];
  importingFiles: string[];
  /** Imported documents still being prepared for questions. */
  preparingIds: string[];
  journal: Journal;
  /** Leave Settings/Documents so the journal view is showing. */
  onShowJournal: () => void;
}

const COLLAPSED_KEY = "efitra.sidebarCollapsed";
const WIDTH_KEY = "efitra.sidebarWidth";
const DEFAULT_WIDTH = 240;
const MIN_WIDTH = 200;
const MAX_WIDTH = 420;

/** Whether the sidebar is hidden (the top bar's button). */
export function loadSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

function loadWidth(): number {
  try {
    const n = Number(localStorage.getItem(WIDTH_KEY));
    return n >= MIN_WIDTH && n <= MAX_WIDTH ? n : DEFAULT_WIDTH;
  } catch {
    return DEFAULT_WIDTH;
  }
}

function remember(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: the layout applies until the app restarts.
  }
}

export function saveSidebarCollapsed(collapsed: boolean) {
  remember(COLLAPSED_KEY, collapsed ? "1" : "0");
}

function SettingsButton({ page, onOpenSettings }: Pick<SidebarProps, "page" | "onOpenSettings">) {
  const t = useT();
  return (
    <button
      className={`nav-item ${page === "settings" ? "active" : ""}`}
      onClick={onOpenSettings}
    >
      <span className="icon">{SettingsIcon}</span>
      <span>{t("sidebar.settings")}</span>
    </button>
  );
}

// Two modes, one sidebar (the Chat / Journal switch is in the top bar).
// Chat mode: new chat, documents, then history (ChatNav). Journal mode: new
// journal, search, then journals (JournalNav). Settings is pinned at the
// bottom in both; the list fades out above it. The sidebar can be dragged
// wider/narrower and hidden from the top bar.
export function Sidebar(props: SidebarProps) {
  const { mode, page, onOpenSettings, collapsed } = props;
  const [width, setWidth] = useState(loadWidth);

  function startResize(e: React.PointerEvent<HTMLDivElement>) {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = width;
    let latest = startWidth;
    document.body.classList.add("sidebar-resizing");
    function onMove(ev: PointerEvent) {
      latest = Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, startWidth + ev.clientX - startX));
      setWidth(latest);
    }
    function onUp() {
      document.body.classList.remove("sidebar-resizing");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      remember(WIDTH_KEY, String(latest));
    }
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  }

  function resetWidth() {
    setWidth(DEFAULT_WIDTH);
    remember(WIDTH_KEY, String(DEFAULT_WIDTH));
  }

  // Collapsed: the sidebar is gone entirely; the top bar's button brings it back.
  if (collapsed) return null;

  return (
    <div className="sidebar" style={{ width }}>
      <div className="sidebar-resize" onPointerDown={startResize} onDoubleClick={resetWidth} />
      {mode === "chat" ? <ChatNav {...props} /> : <JournalNav {...props} />}

      <div className="sidebar-actions">
        <SettingsButton page={page} onOpenSettings={onOpenSettings} />
      </div>
    </div>
  );
}
