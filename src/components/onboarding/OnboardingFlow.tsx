import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { pickFolder } from "../../lib/pick";
import { OpenExistingData } from "../settings/OpenExistingData";
import { currentLang, useT, type T } from "../../i18n";
import { useAppLock } from "../../lib/appLock";
import { SetupWizard } from "../lock/SetupWizard";

interface OnboardingStatus {
  /** The local model runtime ships with Efitra: false only if the install is broken. */
  engine_ready: boolean;
}

interface Machine {
  cpu: string;
  ram_mib: number;
  /** [name, MiB] of the graphics card llama.cpp uses, if any. */
  gpu: [string, number] | null;
  /** Card and system share one memory (Apple Silicon). */
  unified: boolean;
}

interface FirstRunModel {
  tag: string;
  name: string;
  note: string;
  size: number;
}

interface FirstRun {
  machine: Machine;
  /** Models that run comfortably here, smallest first. */
  models: FirstRunModel[];
  recommended: string;
  slow: boolean;
  /** 0 when already downloaded. */
  search_size: number;
  private_size: number;
  location: DataLocation;
}

interface DataLocation {
  /** Where Efitra keeps everything (database, key file, models). */
  dir: string;
  /** Free space on that drive, if known. */
  free: number | null;
}

type PartId = "chat" | "search" | "private";

interface Part {
  id: PartId;
  model: string;
  completed: number;
  total: number;
  state: "waiting" | "downloading" | "checking" | "done" | "failed";
}

interface SetupStatus {
  parts: Part[];
  running: boolean;
  error: string | null;
}

const GB = 1024 ** 3;
const MB = 1024 ** 2;

function size(bytes: number) {
  const lang = currentLang();
  if (bytes < GB) return `${Math.round(bytes / MB).toLocaleString(lang)} MB`;
  return `${(bytes / GB).toLocaleString(lang, { maximumFractionDigits: 1, minimumFractionDigits: 1 })} GB`;
}

function machineLine(t: T, m: Machine) {
  const memory = t("onboarding.memory", { size: `${Math.round(m.ram_mib / 1024)} GB` });
  if (m.gpu && !m.unified) {
    return `${m.gpu[0]} (${Math.round(m.gpu[1] / 1024)} GB), ${memory}`;
  }
  return m.cpu ? `${m.cpu}, ${memory}` : memory;
}

/** Plain hint per model, by its place next to the recommended one. */
function hint(t: T, models: FirstRunModel[], i: number, rec: number) {
  let h: string;
  if (i < rec) h = t(i === 0 ? "onboarding.hint.fastest" : "onboarding.hint.fast");
  else if (i === rec) h = t("onboarding.hint.balanced");
  else h = t(i === models.length - 1 ? "onboarding.hint.best" : "onboarding.hint.better");
  return models[i].note === "mistral" ? h + t("onboarding.hint.french") : h;
}

/** The chat can open once the chat model and document search are in. */
function chatReady(st: SetupStatus) {
  return st.parts.filter((p) => p.id !== "private").every((p) => p.state === "done");
}

/**
 * First run: pick a model among those that suit this computer (the
 * recommended one pre-selected), then download it, document search and
 * Private mode's checker one after the other. The chat opens once the
 * first two are in; Private mode's part finishes in the background.
 */
export function OnboardingFlow({ onComplete }: { onComplete: () => void }) {
  const t = useT();
  const [view, setView] = useState<"loading" | "broken" | "pick" | "download">("loading");
  const [info, setInfo] = useState<FirstRun | null>(null);
  const [selected, setSelected] = useState("");
  const [status, setStatus] = useState<SetupStatus | null>(null);
  const [startError, setStartError] = useState<string | null>(null);
  const [locationError, setLocationError] = useState<string | null>(null);
  const [moving, setMoving] = useState(false);
  // First progress seen in this view, for the time left.
  const start = useRef<{ time: number; bytes: number } | null>(null);
  const completed = useRef(false);

  function complete() {
    if (completed.current) return;
    completed.current = true;
    onComplete();
  }

  useEffect(() => {
    const unlisten = listen<SetupStatus>("setup-progress", (e) => setStatus(e.payload));
    (async () => {
      const st = await invoke<SetupStatus>("setup_status").catch(() => null);
      if (st?.running) {
        setStatus(st);
        setView("download");
      }
      const s = await invoke<OnboardingStatus>("get_onboarding_status").catch(() => null);
      if (s && !s.engine_ready) {
        setView("broken");
        return;
      }
      const fr = await invoke<FirstRun>("first_run_models");
      setInfo(fr);
      setSelected(fr.recommended);
      if (!st?.running) setView("pick");
    })().catch(() => setView("broken"));
    return () => {
      unlisten.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (view === "download" && status && status.parts.length > 0 && chatReady(status)) complete();
  }, [status, view]);

  async function download(chat: string) {
    setStartError(null);
    start.current = null;
    try {
      await invoke("start_setup", { chat });
      const st = await invoke<SetupStatus>("setup_status");
      if (!st.running && st.parts.every((p) => p.state === "done")) {
        complete(); // nothing was missing
        return;
      }
      setStatus(st);
      setView("download");
    } catch (e) {
      setStartError(String(e));
    }
  }

  /** Change...: everything moves to an "Efitra" folder inside the one
   * picked, and Efitra restarts (quick: nothing is downloaded yet). */
  async function changeLocation() {
    setLocationError(null);
    const picked = await pickFolder();
    if (!picked) return;
    try {
      await invoke("check_data_move", { parent: picked });
      setMoving(true);
      await invoke("move_data", { parent: picked });
    } catch (e) {
      setMoving(false);
      setLocationError(String(e));
    }
  }

  async function cancel() {
    await invoke("cancel_setup").catch(() => {});
    setView("pick");
  }

  const header = (title: string, sub: string) => (
    <>
      <h1>{title}</h1>
      <p className="setup-sub">{sub}</p>
    </>
  );

  if (view === "loading") return <div className="setup" />;

  if (view === "broken") {
    return (
      <div className="setup">
        {header(t("onboarding.title"), t("onboarding.engine.text"))}
        <div className="setup-skip">
          <button className="btn-ghost" onClick={onComplete}>
            {t("onboarding.skipAll")}
          </button>
        </div>
      </div>
    );
  }

  if (view === "pick" && info) {
    const rec = Math.max(0, info.models.findIndex((m) => m.tag === info.recommended));
    const picked = info.models.find((m) => m.tag === selected);
    const total = (picked?.size ?? 0) + info.search_size + info.private_size;
    // Same rule as the backend (setup.rs): everything plus 1 GB to spare.
    const need = total + GB;
    const noSpace = info.location.free !== null && info.location.free < need;
    const also = [
      info.search_size > 0 && t("onboarding.alsoSearch", { size: size(info.search_size) }),
      info.private_size > 0 && t("onboarding.alsoPrivate", { size: size(info.private_size) }),
    ].filter(Boolean);
    return (
      <div className="setup">
        {header(t("onboarding.title"), t("onboarding.subtitle"))}
        <p className="setup-machine">{t("onboarding.machine", { machine: machineLine(t, info.machine) })}</p>
        <div className="setup-models" role="radiogroup">
          {info.models.map((m, i) => (
            <button
              key={m.tag}
              role="radio"
              aria-checked={m.tag === selected}
              className={`setup-model ${m.tag === selected ? "on" : ""}`}
              onClick={() => setSelected(m.tag)}
            >
              <span className="setup-radio" />
              <span className="setup-model-name">
                {m.name}
                <small>{hint(t, info.models, i, rec)}</small>
              </span>
              {m.tag === info.recommended && !info.slow && <span className="setup-badge">{t("onboarding.recommended")}</span>}
              <span className="setup-size">{size(m.size)}</span>
            </button>
          ))}
        </div>
        {info.slow && <p className="setup-warning">{t("onboarding.slow")}</p>}
        <p className="setup-later">{t("onboarding.later")}</p>
        {also.length > 0 && (
          <div className="setup-also">
            <b>{t("onboarding.also")}</b> {also.join(t("onboarding.and"))}.
          </div>
        )}
        <div className="setup-where">
          <span>
            {t("onboarding.where")} <code>{info.location.dir}</code>
            {info.location.free !== null && ` (${t("onboarding.free", { size: size(info.location.free) })})`}
          </span>
          <button className="btn-sm" onClick={changeLocation} disabled={moving}>
            {moving ? t("onboarding.moving") : t("onboarding.change")}
          </button>
        </div>
        <OpenExistingData variant="link" />
        {noSpace && (
          <p className="step-error">
            {t("onboarding.noSpace", { need: size(need), free: size(info.location.free ?? 0) })}
          </p>
        )}
        {locationError && <p className="step-error">{locationError}</p>}
        {startError && <p className="step-error">{startError}</p>}
        <div className="setup-actions">
          <button className="btn-ghost" onClick={onComplete}>
            {t("onboarding.skipAll")}
          </button>
          <button className="btn-primary" disabled={!picked || noSpace} onClick={() => download(selected)}>
            {t("onboarding.downloadTotal", { size: size(total) })}
          </button>
        </div>
      </div>
    );
  }

  if (view === "download" && status) {
    const done = status.parts.reduce((n, p) => n + p.completed, 0);
    const total = status.parts.reduce((n, p) => n + p.total, 0);
    const now = Date.now();
    if (!start.current && done > 0) start.current = { time: now, bytes: done };
    let left: string | null = null;
    if (start.current && now - start.current.time > 5000 && done > start.current.bytes) {
      const rate = (done - start.current.bytes) / (now - start.current.time);
      const minutes = Math.ceil((total - done) / rate / 60000);
      left = minutes <= 1 ? t("onboarding.left.minute") : t("onboarding.left.minutes", { n: minutes });
    }
    const chatName = info?.models.find((m) => m.tag === status.parts.find((p) => p.id === "chat")?.model)?.name;
    const label = (p: Part) =>
      p.id === "chat" ? chatName ?? p.model : t(p.id === "search" ? "onboarding.part.search" : "onboarding.part.private");
    const state = (p: Part) =>
      p.state === "done"
        ? t("onboarding.state.done")
        : p.state === "waiting"
          ? t("onboarding.state.waiting")
          : p.state === "checking"
            ? t("onboarding.state.checking")
            : p.state === "failed"
              ? t("onboarding.state.failed")
              : t("onboarding.progress", { done: size(p.completed), total: size(p.total) });
    const chatPart = status.parts.find((p) => p.id === "chat")?.model ?? null;
    return (
      <div className="setup">
        {header(t("onboarding.readyTitle"), t("onboarding.readyText"))}
        <div className="setup-downloads">
          {status.parts.map((p) => (
            <div key={p.id} className="setup-download">
              <div className="setup-download-top">
                <span>{label(p)}</span>
                <span className={p.state === "done" ? "setup-done" : ""}>{state(p)}</span>
              </div>
              <div className="setup-bar">
                <i style={{ width: `${p.total ? Math.min(100, (p.completed / p.total) * 100) : 0}%` }} />
              </div>
            </div>
          ))}
        </div>
        <div className="setup-total">
          <span>{t("onboarding.progress", { done: size(done), total: size(total) })}</span>
          {status.running && left && <span>{left}</span>}
        </div>
        {status.error && !status.running && <p className="step-error">{t("onboarding.error", { error: status.error })}</p>}
        <LockOffer />
        <div className="setup-actions">
          {status.running ? (
            <button className="btn-ghost" onClick={cancel}>
              {t("onboarding.cancel")}
            </button>
          ) : (
            <>
              <button className="btn-ghost" onClick={() => setView("pick")}>
                {t("onboarding.back")}
              </button>
              <button className="btn-primary" onClick={() => download(chatPart ?? selected)}>
                {t("onboarding.retry")}
              </button>
            </>
          )}
        </div>
      </div>
    );
  }

  return <div className="setup" />;
}

/** Set when the first-run lock offer was answered: it isn't shown again. */
const LOCK_OFFERED_KEY = "efitra.lockOffered";

/** While the first downloads run: the App lock (and with it, encryption)
 * offered once, since it's off by default. Set up with the same steps as
 * Settings > Privacy; hidden once the lock is on or the user says not now. */
function LockOffer() {
  const t = useT();
  const lock = useAppLock();
  const [answered, setAnswered] = useState(() => {
    try {
      return localStorage.getItem(LOCK_OFFERED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [wizard, setWizard] = useState(false);

  function answer() {
    setAnswered(true);
    try {
      localStorage.setItem(LOCK_OFFERED_KEY, "1");
    } catch {
      // Shown again next time: harmless.
    }
  }

  // The wizard stays until closed: the lock turns on before its last step.
  if (wizard) return <SetupWizard mode="on" onClose={() => setWizard(false)} />;
  if (!lock || lock.enabled || answered) return null;
  return (
    <>
      <div className="setup-lock-offer">
        <h3>{t("onboarding.lockTitle")}</h3>
        <p>{t("onboarding.lockText")}</p>
        <div className="setup-lock-offer-actions">
          <button className="btn-ghost btn-sm" onClick={answer}>
            {t("lock.notNow")}
          </button>
          <button className="btn-primary btn-sm" onClick={() => setWizard(true)}>
            {t("onboarding.lockSet")}
          </button>
        </div>
      </div>
    </>
  );
}
