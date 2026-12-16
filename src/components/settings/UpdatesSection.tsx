import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useT } from "../../i18n";

export interface UpdateInfo {
  version: string;
  current: string;
  notes: string;
}

type Status =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "latest" }
  | { kind: "found"; update: UpdateInfo }
  | { kind: "downloading"; update: UpdateInfo; percent: number | null }
  | { kind: "installing"; update: UpdateInfo }
  | { kind: "checkFailed"; error: string }
  | { kind: "installFailed"; update: UpdateInfo; error: string };

// Settings > About: check for a new version, install it, and the choice
// to check when Efitra starts (off unless turned on: it asks the internet).
export function UpdatesSection({ found }: { found: UpdateInfo | null }) {
  const t = useT();
  const [status, setStatus] = useState<Status>(found ? { kind: "found", update: found } : { kind: "idle" });
  const [atStart, setAtStart] = useState(false);

  useEffect(() => {
    invoke<boolean>("update_check_at_start").then(setAtStart).catch(() => {});
    const progress = listen<{ done: number; total: number | null }>("update-progress", (e) => {
      const { done, total } = e.payload;
      setStatus((s) => {
        if (s.kind !== "downloading") return s;
        if (total && done >= total) return { kind: "installing", update: s.update };
        return { ...s, percent: total ? Math.round((done / total) * 100) : null };
      });
    });
    return () => {
      progress.then((f) => f());
    };
  }, []);

  async function check() {
    setStatus({ kind: "checking" });
    try {
      const update = await invoke<UpdateInfo | null>("update_check");
      setStatus(update ? { kind: "found", update } : { kind: "latest" });
    } catch (err) {
      setStatus({ kind: "checkFailed", error: String(err) });
    }
  }

  async function install(update: UpdateInfo) {
    setStatus({ kind: "downloading", update, percent: 0 });
    try {
      // Efitra closes and reopens on the new version: this only returns on error.
      await invoke("update_install");
    } catch (err) {
      setStatus({ kind: "installFailed", update, error: String(err) });
    }
  }

  function toggleAtStart() {
    const on = !atStart;
    setAtStart(on);
    invoke("set_update_check_at_start", { on }).catch(() => setAtStart(!on));
  }

  const busy = status.kind === "checking" || status.kind === "downloading" || status.kind === "installing";
  const update = "update" in status ? status.update : null;

  return (
    <div className="updates">
      <p className="settings-label settings-divided">{t("settings.updates.title")}</p>

      {update ? (
        <div className="updates-found">
          <p>{t("settings.updates.available", { version: update.version })}</p>
          {update.notes.trim() && <p className="settings-hint updates-notes">{update.notes.trim()}</p>}
          {status.kind === "downloading" ? (
            <p className="settings-hint">
              {status.percent === null
                ? t("settings.updates.downloading")
                : t("settings.updates.downloadingPercent", { percent: status.percent })}
            </p>
          ) : status.kind === "installing" ? (
            <p className="settings-hint">{t("settings.updates.installing")}</p>
          ) : (
            <button className="btn-sm primary" onClick={() => install(update)}>
              {t("settings.updates.install")}
            </button>
          )}
          {status.kind === "installFailed" && (
            <p className="settings-hint updates-error">{t("settings.updates.installFailed", { error: status.error })}</p>
          )}
        </div>
      ) : (
        <div className="updates-row">
          <button className="btn-sm" onClick={check} disabled={busy}>
            {status.kind === "checking" ? t("settings.updates.checking") : t("settings.updates.check")}
          </button>
          {status.kind === "latest" && <span className="settings-hint">{t("settings.updates.latest")}</span>}
          {status.kind === "checkFailed" && (
            <span className="settings-hint updates-error">{t("settings.updates.checkFailed", { error: status.error })}</span>
          )}
        </div>
      )}

      <div className="app-lock-head updates-at-start">
        <p className="settings-hint">{t("settings.updates.atStart")}</p>
        <button
          role="switch"
          aria-checked={atStart}
          aria-label={t("settings.updates.atStart")}
          className={`lock-switch ${atStart ? "on" : ""}`}
          onClick={toggleAtStart}
        />
      </div>
      <p className="settings-hint">{t("settings.updates.hint")}</p>
    </div>
  );
}
