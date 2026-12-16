import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useT } from "../../i18n";
import { pickFolder } from "../../lib/pick";

/** "Open an existing data folder": after a new PC, a reinstall of Windows
 * or from a backup, point Efitra at the data folder kept from before. The
 * backend checks it holds Efitra's data, then Efitra restarts on it.
 * Nothing is copied or deleted. A link on the first-run screen, a button
 * in Settings > Your data. */
export function OpenExistingData({ variant }: { variant: "link" | "button" }) {
  const t = useT();
  const [picked, setPicked] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function pick() {
    setError(null);
    const path = await pickFolder(t("settings.data.existingChoose"));
    if (!path) return;
    try {
      await invoke("check_existing_data", { path });
      setPicked(path);
    } catch (err) {
      setPicked(null);
      const code = String(err);
      setError(
        code === "not_efitra_data"
          ? t("settings.data.existingNotData")
          : code === "already_in_use"
            ? t("settings.data.existingInUse")
            : code,
      );
    }
  }

  async function use() {
    if (!picked) return;
    setBusy(true);
    try {
      await invoke("use_existing_data", { path: picked }); // restarts Efitra
    } catch (err) {
      setError(String(err));
      setBusy(false);
    }
  }

  return (
    <>
      {variant === "link" ? (
        <p className="existing-data-link">
          {t("settings.data.existingLink")}{" "}
          <button className="text-button" onClick={pick} disabled={busy}>
            {t("settings.data.existingLinkAction")}
          </button>
        </p>
      ) : (
        <div className="data-row">
          <span className="hw-sub">{t("settings.data.existingHint")}</span>
          <button className="btn-sm" onClick={pick} disabled={busy}>
            {t("settings.data.existingButton")}
          </button>
        </div>
      )}
      {picked && (
        <div className="data-confirm">
          <p>
            <b>{t("settings.data.existingTitle")}</b>
          </p>
          <p>{t("settings.data.existingText", { path: picked })}</p>
          <div className="data-row">
            <button className="btn-sm primary" onClick={use} disabled={busy}>
              {t("settings.data.existingUse")}
            </button>
            <button className="btn-sm" onClick={() => setPicked(null)} disabled={busy}>
              {t("settings.data.cancel")}
            </button>
          </div>
        </div>
      )}
      {error && <p className="step-error">{error}</p>}
    </>
  );
}
