import { useEffect, useState } from "react";
import { pickSaveFile } from "../../lib/pick";
import { useI18n, type T } from "../../i18n";
import {
  CHECK_POSITIONS,
  MIN_PASSWORD_CHARS,
  enableLock,
  newWords,
  replaceWords,
  sameWord,
  saveWords,
} from "../../lib/appLock";
import { PasswordField } from "./PasswordField";
import { Working } from "./Working";

/** "on": turning the lock on. "legacy": a lock from before encryption,
 * finishing its set-up. "words": new recovery words. */
export type WizardMode = "on" | "legacy" | "words";
type Step = "password" | "words" | "check" | "done";

/** The backend's refusals, in words. */
export function lockErrorText(t: T, err: unknown): string {
  const code = String(err);
  if (code === "wrong_password") return t("lock.wrong");
  if (code === "wait") return t("lock.tooMany");
  if (code === "too_short") return t("lock.tooShort", { min: MIN_PASSWORD_CHARS });
  if (code.startsWith("no_space:")) {
    const gb = Number(code.slice(9)) / 1024 ** 3;
    return t("lock.noSpace", { size: gb < 1 ? `${Math.ceil(gb * 1024)} MB` : `${gb.toFixed(1)} GB` });
  }
  return t("lock.failed", { error: code });
}

/** Turning the App lock on: password, recovery words, check, encryption.
 * Also used for new recovery words (password, words, check). */
export function SetupWizard({ mode, onClose }: { mode: WizardMode; onClose: () => void }) {
  const { t, lang } = useI18n();
  const [step, setStep] = useState<Step>("password");
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [words, setWords] = useState<string[]>([]);
  const [saved, setSaved] = useState(false);
  const [checks, setChecks] = useState<string[]>(CHECK_POSITIONS.map(() => ""));
  const [wrongAt, setWrongAt] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  // The words are made when first shown, and kept if the user goes back.
  useEffect(() => {
    if (step === "words" && words.length === 0) {
      newWords(lang)
        .then(setWords)
        .catch((e) => setError(lockErrorText(t, e)));
    }
  }, [step, words.length, lang, t]);

  function submitPassword(e: React.FormEvent) {
    e.preventDefault();
    if (mode !== "words") {
      if (first.length < MIN_PASSWORD_CHARS) return setError(t("lock.tooShort", { min: MIN_PASSWORD_CHARS }));
      if (first !== second) return setError(t("lock.mismatch"));
    } else if (!first) {
      return;
    }
    setError(null);
    setStep("words");
  }

  async function submitCheck(e: React.FormEvent) {
    e.preventDefault();
    const wrong = CHECK_POSITIONS.findIndex((pos, i) => !sameWord(checks[i], words[pos - 1]));
    if (wrong >= 0) {
      setWrongAt(CHECK_POSITIONS[wrong]);
      return;
    }
    setWrongAt(null);
    setBusy(true);
    setError(null);
    try {
      if (mode === "words") await replaceWords(first);
      else await enableLock(first);
      setStep("done");
    } catch (err) {
      setError(lockErrorText(t, err));
      if (String(err) === "wrong_password") {
        setFirst("");
        setStep("password");
      }
    } finally {
      setBusy(false);
    }
  }

  async function saveFile() {
    const path = await pickSaveFile({ defaultName: t("lock.wordsFileName"), filterName: "Text", extensions: ["txt"] });
    if (!path) return;
    try {
      await saveWords(path, t("lock.sheetTitle"), t("lock.sheetNote"));
    } catch (err) {
      setError(lockErrorText(t, err));
    }
  }

  const stepIndex = ["password", "words", "check", "done"].indexOf(step);
  const title =
    mode === "words"
      ? t("lock.newWordsTitle")
      : mode === "legacy"
        ? t("lock.legacyTitle")
        : t("lock.turnOnTitle");

  return (
    <div className="dialog-backdrop" onClick={step === "done" ? onClose : undefined}>
      <div className="dialog lock-dialog lock-wizard" role="dialog" onClick={(e) => e.stopPropagation()}>
        {step !== "done" && (
          <div className="lock-steps" aria-hidden>
            {[0, 1, 2, 3].map((i) => (
              <span key={i} className={i <= stepIndex ? "on" : ""} />
            ))}
          </div>
        )}

        {step === "password" && (
          <form onSubmit={submitPassword}>
            <h3>{title}</h3>
            {mode === "legacy" && <p>{t("lock.legacyText")}</p>}
            {mode === "words" ? (
              <>
                <p>{t("lock.newWordsText")}</p>
                <label className="lock-field">
                  <span>{t("lock.current")}</span>
                  <PasswordField value={first} onChange={setFirst} autoFocus />
                </label>
              </>
            ) : (
              <>
                <label className="lock-field">
                  <span>{t("lock.choose")}</span>
                  <PasswordField value={first} onChange={setFirst} autoFocus />
                </label>
                <label className="lock-field">
                  <span>{t("lock.again")}</span>
                  <PasswordField value={second} onChange={setSecond} />
                </label>
                <p className="dialog-warning">{t("lock.forget")}</p>
              </>
            )}
            {error && <p className="test-result err">{error}</p>}
            <div className="dialog-actions">
              <button type="button" className="btn-sm" onClick={onClose}>
                {t(mode === "legacy" ? "lock.notNow" : "lock.cancel")}
              </button>
              <button type="submit" className="btn-sm primary">
                {t("lock.next")}
              </button>
            </div>
          </form>
        )}

        {step === "words" && (
          <div>
            <h3>{t("lock.wordsTitle")}</h3>
            <p>{t("lock.wordsText")}</p>
            <ol className="recovery-words">
              {words.map((w, i) => (
                <li key={i}>
                  <i>{i + 1}</i>
                  <b>{w}</b>
                </li>
              ))}
            </ol>
            <div className="recovery-save">
              <button type="button" className="btn-sm" onClick={() => window.print()} disabled={!words.length}>
                {t("lock.print")}
              </button>
              <button type="button" className="btn-sm" onClick={saveFile} disabled={!words.length}>
                {t("lock.saveFile")}
              </button>
            </div>
            <label className="recovery-saved">
              <input type="checkbox" checked={saved} onChange={(e) => setSaved(e.target.checked)} />
              {t("lock.saved")}
            </label>
            {error && <p className="test-result err">{error}</p>}
            <div className="dialog-actions">
              <button type="button" className="btn-sm" onClick={() => setStep("password")}>
                {t("lock.back")}
              </button>
              <button type="button" className="btn-sm primary" disabled={!saved} onClick={() => setStep("check")}>
                {t("lock.next")}
              </button>
            </div>
            <RecoverySheet words={words} />
          </div>
        )}

        {step === "check" && (
          <form onSubmit={submitCheck}>
            <h3>{t("lock.checkTitle")}</h3>
            <p>{t("lock.checkText", { a: CHECK_POSITIONS[0], b: CHECK_POSITIONS[1], c: CHECK_POSITIONS[2] })}</p>
            <div className="recovery-check">
              {CHECK_POSITIONS.map((pos, i) => (
                <label key={pos} className={wrongAt === pos ? "bad" : ""}>
                  <span>{t("lock.wordN", { n: pos })}</span>
                  <input
                    value={checks[i]}
                    autoFocus={i === 0}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => setChecks((c) => c.map((v, j) => (j === i ? e.target.value : v)))}
                  />
                </label>
              ))}
            </div>
            {wrongAt !== null && <p className="test-result err">{t("lock.wordNoMatch", { n: wrongAt })}</p>}
            {error && <p className="test-result err">{error}</p>}
            <div className="dialog-actions">
              <button type="button" className="btn-sm" onClick={() => setStep("words")} disabled={busy}>
                {t("lock.back")}
              </button>
              <button type="submit" className="btn-sm primary" disabled={busy || checks.some((c) => !c.trim())}>
                {t(mode === "words" ? "lock.saveWords" : "lock.encrypt")}
              </button>
            </div>
          </form>
        )}

        {step === "done" && (
          <div>
            <h3>{t(mode === "words" ? "lock.wordsDone" : "lock.encrypted")}</h3>
            <p>{t(mode === "words" ? "lock.wordsDoneText" : "lock.encryptedText")}</p>
            <div className="dialog-actions">
              <button type="button" className="btn-sm primary" autoFocus onClick={onClose}>
                {t("lock.done")}
              </button>
            </div>
          </div>
        )}
      </div>
      {busy && mode !== "words" && <Working label={t("lock.encrypting")} />}
    </div>
  );
}

/** The page "Print recovery sheet" prints (only visible when printing). */
function RecoverySheet({ words }: { words: string[] }) {
  const { t, lang } = useI18n();
  const date = new Date().toLocaleDateString(lang, { day: "numeric", month: "long", year: "numeric" });
  return (
    <div className="recovery-sheet">
      <h1>{t("lock.sheetTitle")}</h1>
      <p className="recovery-sheet-date">{t("lock.sheetDate", { date })}</p>
      <ol>
        {words.map((w, i) => (
          <li key={i}>
            <i>{i + 1}</i>
            <b>{w}</b>
          </li>
        ))}
      </ol>
      <p>{t("lock.sheetNote")}</p>
      <p>{t("lock.sheetHow")}</p>
    </div>
  );
}
