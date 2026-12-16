import { useState } from "react";
import { useT, type T } from "../../i18n";
import {
  LOCK_AFTER_CHOICES,
  MIN_PASSWORD_CHARS,
  changePassword,
  disableLock,
  setLockAfter,
  useAppLock,
} from "../../lib/appLock";
import { PasswordField } from "../lock/PasswordField";
import { SetupWizard, lockErrorText, type WizardMode } from "../lock/SetupWizard";
import { Working } from "../lock/Working";

type Dialog = WizardMode | "off" | "change" | null;

function afterLabel(t: T, minutes: number): string {
  if (minutes === 0) return t("lock.onOpen");
  if (minutes === 60) return t("lock.hour");
  return t("lock.minutes", { minutes });
}

/** Settings > Privacy > App lock: off by default. On, the data is
 * encrypted and can be opened with the password or the recovery words. */
export function AppLockSettings() {
  const t = useT();
  const lock = useAppLock();
  const [dialog, setDialog] = useState<Dialog>(null);
  if (!lock) return null;

  return (
    <div className="app-lock-settings">
      <div className="app-lock-head">
        <p className="settings-label">{t("lock.title")}</p>
        <button
          role="switch"
          aria-checked={lock.enabled}
          aria-label={t("lock.title")}
          className={`lock-switch ${lock.enabled ? "on" : ""}`}
          onClick={() => setDialog(lock.enabled ? "off" : "on")}
        />
      </div>

      {!lock.enabled && (
        <>
          <p className="settings-hint app-lock-hint">{t("lock.hint")}</p>
          <p className="app-lock-status">{t("lock.notEncrypted")}</p>
        </>
      )}

      {lock.enabled && (
        <>
          {lock.encrypted ? (
            <p className="settings-hint app-lock-hint app-lock-encrypted">
              {t("lock.encryptedHint")}
            </p>
          ) : (
            <div className="app-lock-status">
              <p>{t("lock.legacyNotice")}</p>
              <button className="btn-sm primary" onClick={() => setDialog("legacy")}>
                {t("lock.setUp")}
              </button>
            </div>
          )}
          <div className="lock-after">
            <label className="settings-label" htmlFor="lock-after-select">{t("lock.after")}</label>
            <select
              id="lock-after-select"
              className="settings-select"
              value={lock.after_minutes}
              onChange={(e) => setLockAfter(Number(e.target.value)).catch(() => {})}
            >
              {LOCK_AFTER_CHOICES.map((m) => (
                <option key={m} value={m}>
                  {afterLabel(t, m)}
                </option>
              ))}
            </select>
          </div>
          {lock.encrypted && (
            <div className="app-lock-actions">
              <button className="btn-sm" onClick={() => setDialog("change")}>
                {t("lock.change")}
              </button>
            </div>
          )}
        </>
      )}

      {(dialog === "on" || dialog === "legacy" || dialog === "words") && (
        <SetupWizard mode={dialog} onClose={() => setDialog(null)} />
      )}
      {(dialog === "off" || dialog === "change") && (
        <PasswordDialog kind={dialog} encrypted={lock.encrypted} onClose={() => setDialog(null)} />
      )}
    </div>
  );
}

/** Turning the lock off, or changing the password. */
function PasswordDialog({
  kind,
  encrypted,
  onClose,
}: {
  kind: "off" | "change";
  encrypted: boolean;
  onClose: () => void;
}) {
  const t = useT();
  const [current, setCurrent] = useState("");
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (busy) return;
    if (kind === "change") {
      if (first.length < MIN_PASSWORD_CHARS) return setError(t("lock.tooShort", { min: MIN_PASSWORD_CHARS }));
      if (first !== second) return setError(t("lock.mismatch"));
    }
    setBusy(true);
    setError(null);
    try {
      if (kind === "off") await disableLock(current);
      else await changePassword(current, first);
      onClose();
    } catch (err) {
      setError(lockErrorText(t, err));
      setCurrent("");
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="dialog-backdrop" onClick={busy ? undefined : onClose}>
      <form className="dialog lock-dialog" role="dialog" onClick={(e) => e.stopPropagation()} onSubmit={submit}>
        <h3>{t(kind === "off" ? "lock.turnOffTitle" : "lock.change")}</h3>
        <label className="lock-field">
          <span>{t(kind === "off" ? "lock.password" : "lock.current")}</span>
          <PasswordField value={current} onChange={setCurrent} autoFocus />
        </label>
        {kind === "change" && (
          <>
            <label className="lock-field">
              <span>{t("lock.new")}</span>
              <PasswordField value={first} onChange={setFirst} />
            </label>
            <label className="lock-field">
              <span>{t("lock.again")}</span>
              <PasswordField value={second} onChange={setSecond} />
            </label>
          </>
        )}
        {kind === "off" && encrypted && <p className="dialog-warning">{t("lock.turnOffText")}</p>}
        {error && <p className="test-result err">{error}</p>}
        <div className="dialog-actions">
          <button type="button" className="btn-sm" onClick={onClose} disabled={busy}>
            {t("lock.cancel")}
          </button>
          <button type="submit" className={`btn-sm ${kind === "off" ? "danger solid" : "primary"}`} disabled={busy}>
            {t(kind === "off" ? "lock.turnOff" : "lock.save")}
          </button>
        </div>
      </form>
      {busy && kind === "off" && encrypted && <Working label={t("lock.decrypting")} />}
    </div>
  );
}
