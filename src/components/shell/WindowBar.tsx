import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useT } from "../../i18n";
import logoOnDark from "../../assets/logo-on-dark.png";
import logoOnLight from "../../assets/logo-on-light.png";
import { PanelIcon } from "./icons";
import { lockNow, useAppLock } from "../../lib/appLock";

/** On Windows the system title bar is off (tauri.windows.conf.json): the
 * top bar has the window buttons. macOS and Linux keep their own. */
export const customWindowBar = navigator.userAgent.includes("Windows");
/** macOS draws the traffic lights over the top bar's left edge (overlay
 * title bar), so the logo row starts right of them. */
export const overlayTitleBar = navigator.userAgent.includes("Macintosh");

const MinimizeIcon = (
  <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 5h10" stroke="currentColor" /></svg>
);
const MaximizeIcon = (
  <svg width="10" height="10" viewBox="0 0 10 10"><rect x="0.5" y="0.5" width="9" height="9" fill="none" stroke="currentColor" /></svg>
);
const RestoreIcon = (
  <svg width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor">
    <rect x="0.5" y="2.5" width="7" height="7" />
    <path d="M2.5 2.5v-2h7v7h-2" />
  </svg>
);
const LockIcon = (
  <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <rect x="5" y="11" width="14" height="10" rx="2" />
    <path d="M8 11V7a4 4 0 0 1 8 0v4" />
  </svg>
);
const CloseIcon = (
  <svg width="10" height="10" viewBox="0 0 10 10"><path d="M0 0l10 10M10 0L0 10" stroke="currentColor" /></svg>
);

/** The top bar across the whole window, above the two panels: the logo,
 * the Chat / Journal switch in the middle, and on Windows the minimize /
 * maximize / close buttons. Drag it to move the window, double-click to
 * maximize. Without `mode` (loading, onboarding) there is no switch. */
export function TopBar({
  mode,
  onModeChange,
  sidebarCollapsed,
  onToggleSidebar,
}: {
  mode?: "chat" | "journal";
  onModeChange?: (mode: "chat" | "journal") => void;
  sidebarCollapsed?: boolean;
  /** Hides / shows the sidebar: its button sits before the logo. */
  onToggleSidebar?: () => void;
}) {
  const t = useT();
  const [maximized, setMaximized] = useState(false);
  // Settings > Privacy > App lock: a padlock right after the logo locks Efitra.
  const lock = useAppLock();

  useEffect(() => {
    if (!customWindowBar) return;
    const win = getCurrentWindow();
    const sync = () => win.isMaximized().then(setMaximized).catch(() => {});
    sync();
    const unlisten = win.onResized(sync);
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  const win = getCurrentWindow();

  return (
    <div className={"top-bar" + (overlayTitleBar ? " top-bar-macos" : "")} data-tauri-drag-region>
      <div className="top-bar-start" data-tauri-drag-region>
        {onToggleSidebar && (
          <button
            className="sidebar-toggle"
            title={t(sidebarCollapsed ? "sidebar.show" : "sidebar.hide")}
            onClick={onToggleSidebar}
          >
            {PanelIcon}
          </button>
        )}
        {lock?.enabled && !lock.locked && (
          <button className="sidebar-toggle top-bar-lock" title={t("lock.lockEfitra")} onClick={() => lockNow().catch(() => {})}>
            {LockIcon}
          </button>
        )}
        <h1 className="top-bar-logo" data-tauri-drag-region>
          <img className="logo logo-on-dark" src={logoOnDark} alt="Efitra" data-tauri-drag-region />
          <img className="logo logo-on-light" src={logoOnLight} alt="Efitra" data-tauri-drag-region />
        </h1>
      </div>
      {mode && onModeChange && (
        <div className="top-bar-center" data-tauri-drag-region>
          <div className="view-switch" role="tablist">
            <button
              role="tab"
              aria-selected={mode === "chat"}
              className={mode === "chat" ? "active" : ""}
              onClick={() => onModeChange("chat")}
            >
              {t("sidebar.chat")}
            </button>
            <button
              role="tab"
              aria-selected={mode === "journal"}
              className={mode === "journal" ? "active" : ""}
              onClick={() => onModeChange("journal")}
            >
              {t("sidebar.journal")}
            </button>
          </div>
        </div>
      )}
      {customWindowBar ? (
        <div className="window-buttons">
          <button title={t("window.minimize")} onClick={() => win.minimize()}>
            {MinimizeIcon}
          </button>
          <button
            title={t(maximized ? "window.restore" : "window.maximize")}
            onClick={() => win.toggleMaximize()}
          >
            {maximized ? RestoreIcon : MaximizeIcon}
          </button>
          <button className="window-close" title={t("window.close")} onClick={() => win.close()}>
            {CloseIcon}
          </button>
        </div>
      ) : (
        <div />
      )}
    </div>
  );
}
