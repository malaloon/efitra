import { useEffect, useRef, useState } from "react";
import { useT } from "../../i18n";
import { MIN_PASSWORD_CHARS, WORD_COUNT, isKnownWord, knownWords, recover, unlock } from "../../lib/appLock";
import { PasswordField } from "./PasswordField";
import appIcon from "../../assets/app-icon.png";
import logoOnDark from "../../assets/logo-on-dark.png";
import logoOnLight from "../../assets/logo-on-light.png";

/** The whole window while Efitra is locked (the top bar stays above it).
 * Nothing from the app is drawn behind it. */
export function LockScreen({
  initialWait,
  problem,
  canRecover,
}: {
  initialWait: number;
  problem: string | null;
  canRecover: boolean;
}) {
  const [recovering, setRecovering] = useState(false);
  return (
    <div className="lock-screen">
      {recovering ? (
        <RecoverForm onBack={() => setRecovering(false)} />
      ) : (
        <PasswordForm
          initialWait={initialWait}
          problem={problem}
          onForgot={canRecover ? () => setRecovering(true) : undefined}
        />
      )}
    </div>
  );
}

function Logo() {
  return (
    <>
      <img className="lock-app-icon" src={appIcon} alt="" />
      <img className="lock-wordmark logo-on-dark" src={logoOnDark} alt="Efitra" />
      <img className="lock-wordmark logo-on-light" src={logoOnLight} alt="Efitra" />
    </>
  );
}

function PasswordForm({
  initialWait,
  problem,
  onForgot,
}: {
  initialWait: number;
  problem: string | null;
  onForgot?: () => void;
}) {
  const t = useT();
  const [password, setPassword] = useState("");
  const [wrong, setWrong] = useState(false);
  const [wait, setWait] = useState(initialWait);
  const [checking, setChecking] = useState(false);
  const box = useRef<HTMLFormElement>(null);

  // Count the wait down, one second at a time; then back to typing.
  useEffect(() => {
    if (wait <= 0) {
      box.current?.querySelector("input")?.focus();
      return;
    }
    const timer = setTimeout(() => setWait((w) => w - 1), 1000);
    return () => clearTimeout(timer);
  }, [wait]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (!password || wait > 0 || checking) return;
    setChecking(true);
    try {
      const result = await unlock(password);
      if (!result.ok) {
        setWrong(true);
        setWait(result.retry_in);
        setPassword("");
      }
    } catch {
      setWrong(true);
    } finally {
      setChecking(false);
    }
  }

  return (
    <form className="lock-box" ref={box} onSubmit={submit}>
      <Logo />
      {problem ? (
        // The database couldn't be opened: no password field, just why.
        <>
          <p className="lock-error">
            {problem === "missing_key" ? t("lock.missingKey") : t("lock.problem", { error: problem })}
          </p>
          <p className="lock-title">{t("lock.stillThere")}</p>
        </>
      ) : (
        <>
          <div className="lock-row">
            <PasswordField
              value={password}
              onChange={(v) => setPassword(v)}
              placeholder={t("lock.password")}
              autoFocus
              disabled={wait > 0}
            />
            <button type="submit" className="btn-sm primary" disabled={!password || wait > 0 || checking}>
              {t("lock.unlock")}
            </button>
          </div>
          <p className="lock-error">
            {wrong && t("lock.wrong")}
            {wait > 0 && ` ${t("lock.wait", { seconds: wait })}`}
          </p>
          {onForgot && (
            <button type="button" className="lock-link" onClick={onForgot}>
              {t("lock.forgot")}
            </button>
          )}
        </>
      )}
    </form>
  );
}

/** Forgotten password: the 12 recovery words, then a new password. */
function RecoverForm({ onBack }: { onBack: () => void }) {
  const t = useT();
  const [words, setWords] = useState<string[]>(Array(WORD_COUNT).fill(""));
  const [list, setList] = useState<string[]>([]);
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [wait, setWait] = useState(0);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    knownWords().then(setList).catch(() => {});
  }, []);

  useEffect(() => {
    if (wait <= 0) return;
    const timer = setTimeout(() => setWait((w) => w - 1), 1000);
    return () => clearTimeout(timer);
  }, [wait]);

  // Pasting all the words into one box fills them all.
  function setWord(i: number, value: string) {
    const parts = value.trim().split(/[\s,;.]+/).filter(Boolean);
    if (parts.length > 1) {
      setWords((w) => w.map((old, j) => (j >= i && j - i < parts.length ? parts[j - i] : old)));
    } else {
      setWords((w) => w.map((old, j) => (j === i ? value : old)));
    }
  }

  const unknown = words.findIndex((w) => !isKnownWord(w, list));

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    if (checking || wait > 0) return;
    if (words.some((w) => !w.trim())) return setError(t("lock.recoverCount"));
    if (unknown >= 0) return;
    if (first.length < MIN_PASSWORD_CHARS) return setError(t("lock.tooShort", { min: MIN_PASSWORD_CHARS }));
    if (first !== second) return setError(t("lock.mismatch"));
    setChecking(true);
    setError(null);
    try {
      const result = await recover(words, first);
      if (!result.ok) {
        const code = result.error ?? "";
        if (code.startsWith("unknown:")) setError(t("lock.recoverUnknown", { n: code.slice(8) }));
        else if (code === "checksum") setError(t("lock.recoverChecksum"));
        else if (code === "count") setError(t("lock.recoverCount"));
        else setError(t("lock.recoverWrong"));
        setWait(result.retry_in);
      }
    } catch (err) {
      setError(t("lock.failed", { error: String(err) }));
    } finally {
      setChecking(false);
    }
  }

  return (
    <form className="lock-box lock-recover" onSubmit={submit}>
      <img className="lock-app-icon" src={appIcon} alt="" />
      <p className="lock-recover-title">{t("lock.recoverTitle")}</p>
      <ol className="recovery-words recovery-inputs">
        {words.map((w, i) => (
          <li key={i} className={i === unknown ? "bad" : ""}>
            <i>{i + 1}</i>
            <input
              value={w}
              autoFocus={i === 0}
              autoComplete="off"
              spellCheck={false}
              aria-label={t("lock.wordN", { n: i + 1 })}
              onChange={(e) => setWord(i, e.target.value)}
            />
          </li>
        ))}
      </ol>
      {unknown >= 0 && <p className="lock-error">{t("lock.notAWord", { word: words[unknown].trim() })}</p>}
      <label className="lock-field">
        <span>{t("lock.new")}</span>
        <PasswordField value={first} onChange={setFirst} />
      </label>
      <label className="lock-field">
        <span>{t("lock.again")}</span>
        <PasswordField value={second} onChange={setSecond} />
      </label>
      <p className="lock-error">
        {error}
        {wait > 0 && ` ${t("lock.wait", { seconds: wait })}`}
      </p>
      <div className="lock-recover-actions">
        <button type="button" className="lock-link" onClick={onBack}>
          {t("lock.back")}
        </button>
        <button type="submit" className="btn-sm primary" disabled={checking || wait > 0}>
          {t("lock.unlock")}
        </button>
      </div>
    </form>
  );
}
