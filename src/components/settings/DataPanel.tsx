import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { pickFolder } from "../../lib/pick";
import { OpenExistingData } from "./OpenExistingData";
import { currentLang, useT } from "../../i18n";

const GB = 1024 ** 3;

function gb(bytes: number) {
  return `${(bytes / GB).toLocaleString(currentLang(), { maximumFractionDigits: 1, minimumFractionDigits: 1 })} GB`;
}

export function DataPanel() {
  const t = useT();
  const [folder, setFolder] = useState("");
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [confirmText, setConfirmText] = useState("");
  const [deleting, setDeleting] = useState(false);
  // Move: the folder picked, where the data would go and how much, then
  // the copy's progress (Efitra restarts when it's done).
  const [move, setMove] = useState<{ parent: string; target: string; size: number } | null>(null);
  const [moved, setMoved] = useState<{ done: number; total: number } | null>(null);
  // Typed by the user to confirm erasing everything, in their language.
  const confirmWord = t("settings.data.confirmWord");

  useEffect(() => {
    invoke<string>("get_data_folder").then(setFolder).catch(() => setFolder(""));
  }, []);

  async function openFolder() {
    try {
      await invoke("open_data_folder");
    } catch (err) {
      setMessage({ ok: false, text: `${err}` });
    }
  }

  async function pickMoveFolder() {
    setMessage(null);
    const parent = await pickFolder(t("settings.data.moveChoose"));
    if (!parent) return;
    try {
      const m = await invoke<{ target: string; size: number }>("check_data_move", { parent });
      setMove({ parent, ...m });
    } catch (err) {
      setMessage({ ok: false, text: `${err}` });
    }
  }

  async function moveData() {
    if (!move) return;
    setMoved({ done: 0, total: move.size });
    const unlisten = await listen<{ done: number; total: number }>("data-move", (e) => setMoved(e.payload));
    try {
      await invoke("move_data", { parent: move.parent }); // restarts Efitra
    } catch (err) {
      setMessage({ ok: false, text: `${err}` });
      setMoved(null);
      setMove(null);
    } finally {
      unlisten();
    }
  }

  async function exportJournals() {
    const dir = await pickFolder(t("settings.data.chooseFolder"));
    if (!dir) return;
    try {
      const count = await invoke<number>("journal_export_all", { dir });
      setMessage({ ok: true, text: t("settings.data.exported", { count }) });
    } catch (err) {
      setMessage({ ok: false, text: `${err}` });
    }
  }

  async function deleteEverything() {
    setDeleting(true);
    try {
      await invoke("delete_all_data");
      // Every open view holds data that no longer exists; start fresh.
      window.location.reload();
    } catch (err) {
      setMessage({ ok: false, text: `${err}` });
      setDeleting(false);
    }
  }

  return (
    <div className="settings-section data-panel">
      <h3>{t("settings.data.title")}</h3>
      <p className="settings-hint">{t("settings.data.hint")}</p>

      <p className="settings-label">{t("settings.data.storedIn")}</p>
      <div className="data-row">
        <code className="data-path">{folder || "…"}</code>
        <button className="btn-sm" onClick={openFolder}>{t("settings.data.openFolder")}</button>
        <button className="btn-sm" onClick={pickMoveFolder} disabled={!!move}>{t("settings.data.move")}</button>
      </div>
      {move && !moved && (
        <div className="data-confirm">
          <p>{t("settings.data.moveConfirm", { size: gb(move.size), target: move.target })}</p>
          <div className="data-row">
            <button className="btn-sm primary" onClick={moveData}>{t("settings.data.moveButton")}</button>
            <button className="btn-sm" onClick={() => setMove(null)}>{t("settings.data.cancel")}</button>
          </div>
        </div>
      )}
      {moved && (
        <div className="data-confirm">
          <p>{t("settings.data.moving", { done: gb(moved.done), total: gb(moved.total) })}</p>
          <div className="setup-bar">
            <i style={{ width: `${moved.total ? (moved.done / moved.total) * 100 : 0}%` }} />
          </div>
        </div>
      )}

      <OpenExistingData variant="button" />

      <p className="settings-label settings-divided">{t("settings.data.export")}</p>
      <div className="data-row">
        <span className="hw-sub">{t("settings.data.exportHint")}</span>
        <button className="btn-sm" onClick={exportJournals}>{t("settings.data.exportButton")}</button>
      </div>

      {message && (
        <p className={`test-result ${message.ok ? "ok" : "err"} data-message`}>{message.text}</p>
      )}

      <p className="settings-label settings-divided">{t("settings.data.deleteAll")}</p>
      {!confirming ? (
        <div className="data-row">
          <span className="hw-sub">{t("settings.data.deleteHint")}</span>
          <button className="btn-sm danger" onClick={() => setConfirming(true)}>
            {t("settings.data.deleteButton")}
          </button>
        </div>
      ) : (
        <div className="data-confirm">
          <p>
            {t("settings.data.confirmText", { word: `“${confirmWord}”` })}
          </p>
          <div className="data-row">
            <input
              value={confirmText}
              onChange={(e) => setConfirmText(e.target.value)}
              placeholder={confirmWord}
              autoFocus
            />
            <button
              className="btn-sm danger"
              disabled={confirmText.trim().toLowerCase() !== confirmWord || deleting}
              onClick={deleteEverything}
            >
              {deleting ? t("settings.data.deleting") : t("settings.data.deleteAll")}
            </button>
            <button
              className="btn-sm"
              onClick={() => { setConfirming(false); setConfirmText(""); }}
              disabled={deleting}
            >
              {t("settings.data.cancel")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
