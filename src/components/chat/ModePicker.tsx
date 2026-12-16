import { useEffect, useRef, useState } from "react";
import { MODE_CONFIG, modeDescription, modeLabel, type LocalStatus, type Mode } from "../../lib/modes";
import { useT } from "../../i18n";
import { ALL_MODES, missingFor } from "./chatModes";

/** The mode pill in the composer and its menu. */
export function ModePicker({
  mode,
  hasLocalModel,
  hasProvider,
  localStatus,
  onPick,
  onOpenSettings,
}: {
  mode: Mode | null;
  hasLocalModel: boolean;
  hasProvider: boolean;
  localStatus: LocalStatus;
  /** A usable mode was picked. */
  onPick: (mode: Mode) => void;
  onOpenSettings: () => void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  // Close the menu on a click outside it, or on Escape.
  useEffect(() => {
    if (!open) return;
    function onDown(e: MouseEvent) {
      if (!menuRef.current?.contains(e.target as Node)) setOpen(false);
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape") setOpen(false);
    }
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <div className="mode-picker" ref={menuRef}>
      <button
        className="mode-pill"
        onClick={() => setOpen((v) => !v)}
        title={mode ? modeDescription(t, mode) : undefined}
      >
        <span className="mode-dot" style={{ background: mode ? MODE_CONFIG[mode].color : undefined }} />
        {mode ? modeLabel(t, mode) : t("chat.noModel")}
      </button>
      {open && (
        <div className="mode-menu">
          {/* All three modes are always listed; one that can't be
              used yet is dimmed and opens Settings (what it needs is
              written on the welcome screen and in the tooltip). */}
          {ALL_MODES.map((m) => {
            const missing = missingFor(m, hasLocalModel, hasProvider, localStatus);
            return (
              <button
                key={m}
                className={`mode-menu-item ${m === mode ? "active" : ""} ${missing ? "unavailable" : ""}`}
                title={missing ? t(missing) : undefined}
                onClick={() => {
                  setOpen(false);
                  if (missing) {
                    onOpenSettings();
                    return;
                  }
                  onPick(m);
                }}
              >
                <span className="mode-dot" style={{ background: MODE_CONFIG[m].color }} />
                <div>
                  <div className="mode-menu-label">{modeLabel(t, m)}</div>
                  <div className="mode-menu-desc">{modeDescription(t, m)}</div>
                </div>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
