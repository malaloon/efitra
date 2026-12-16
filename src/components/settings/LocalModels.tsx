import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { currentLang, useT } from "../../i18n";
import { modelName } from "../../lib/modelName";

interface CatalogEntry {
  tag: string;
  name: string;
  /** Key suffix for the "good for" line: qwen, gemma, llama, mistral. */
  note: string;
  size: number;
  /** Billions of parameters. */
  params: number;
  /** Can get the "Recommended" badge (the family Efitra is tuned on). */
  recommendable: boolean;
  installed: boolean;
  /** Runs comfortably on this computer (same rule as the first run). */
  fits: boolean;
  recommended: boolean;
}

interface LocalModelsReport {
  /** label: the list's name, for a model downloaded from it. */
  installed: Array<{ name: string; label: string | null; size: number }>;
  /** Efitra's short list, smallest first. */
  catalog: CatalogEntry[];
  total_ram_bytes: number;
}

interface Progress {
  model: string;
  completed: number;
  total: number;
  finishing: boolean;
}

const GB = 1024 ** 3;

function gb(bytes: number) {
  return `${(bytes / GB).toLocaleString(currentLang(), { maximumFractionDigits: 1, minimumFractionDigits: 1 })} GB`;
}

const NOTE_KEYS: Record<string, "settings.local.note.qwen" | "settings.local.note.mistral"> = {
  qwen: "settings.local.note.qwen",
  mistral: "settings.local.note.mistral",
};

/**
 * Settings > Models > On this computer: the installed local models (pick,
 * remove) and, to download more, the models from Efitra's short list this
 * computer runs comfortably (engine::fit, shared with the first run).
 */
export function LocalModels({
  selectedModel,
  onSelectModel,
}: {
  selectedModel: string;
  onSelectModel: (model: string) => void;
}) {
  const t = useT();
  // null until the list has loaded, so a failed request isn't read as
  // "no models downloaded".
  const [report, setReport] = useState<LocalModelsReport | null>(null);
  const [downloads, setDownloads] = useState<Record<string, Progress>>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [showMore, setShowMore] = useState(false);
  const [showByName, setShowByName] = useState(false);
  const [byName, setByName] = useState("");
  // The model the field last added, and an error looking it up.
  const [byNameTag, setByNameTag] = useState<string | null>(null);
  const [byNameError, setByNameError] = useState<string | null>(null);
  const [lookingUp, setLookingUp] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState<string | null>(null);
  const [removeError, setRemoveError] = useState<string | null>(null);
  // The download listener is set up once; it reads the current pick here.
  const selectedRef = useRef(selectedModel);
  selectedRef.current = selectedModel;

  async function load() {
    try {
      const r = await invoke<LocalModelsReport>("local_models_report");
      setReport(r);
      return r;
    } catch {
      setReport(null);
      return null;
    }
  }

  useEffect(() => {
    load().then((r) => {
      // Nothing installed yet: open the list straight away.
      if (r && r.installed.length === 0) setShowMore(true);
    });
  }, []);

  // Downloads are followed through events, so one started before leaving
  // Settings still shows when coming back.
  useEffect(() => {
    const progress = listen<Progress>("model-download", (e) => {
      setDownloads((prev) => ({ ...prev, [e.payload.model]: e.payload }));
    });
    const done = listen<{ model: string; error: string | null }>("model-download-done", async (e) => {
      const { model, error } = e.payload;
      setDownloads((prev) => {
        const next = { ...prev };
        delete next[model];
        return next;
      });
      if (error && error !== "cancelled") {
        setErrors((prev) => ({ ...prev, [model]: error }));
        return;
      }
      if (error) return;
      await load();
      if (!selectedRef.current) onSelectModel(model);
    });
    return () => {
      progress.then((f) => f());
      done.then((f) => f());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function download(name: string) {
    const model = name.trim();
    if (!model || downloads[model]) return;
    setErrors((prev) => {
      const next = { ...prev };
      delete next[model];
      return next;
    });
    setDownloads((prev) => ({ ...prev, [model]: { model, completed: 0, total: 0, finishing: false } }));
    // The result arrives as a "model-download-done" event.
    invoke("download_local_model", { name: model }).catch(() => {});
  }

  /** A Hugging Face name: looked up and remembered, then downloaded. */
  async function addByName() {
    const name = byName.trim();
    if (!name || lookingUp) return;
    setByNameError(null);
    setLookingUp(true);
    try {
      const tag = await invoke<string>("add_local_model", { name });
      setByNameTag(tag);
      download(tag);
    } catch (err) {
      setByNameError(`${err}`);
    } finally {
      setLookingUp(false);
    }
  }

  async function remove(name: string) {
    setRemoveError(null);
    try {
      await invoke("delete_local_model", { name });
    } catch (err) {
      setRemoveError(`${err}`);
      return;
    }
    setConfirmRemove(null);
    const r = await load();
    if (name === selectedModel) onSelectModel(r?.installed[0]?.name ?? "");
  }

  if (!report) return null;

  // Only what runs comfortably here (worked out from this computer's
  // memory, as on the first run); anything else is under Advanced.
  const suitable = report.catalog.filter((m) => m.fits);
  const recommended = report.catalog.find((m) => m.recommended)?.tag;
  const offered = suitable.filter((m) => !m.installed);
  const listed = new Set(offered.map((m) => m.tag));
  // Downloads of models added by name (not in the list).
  const otherDownloads = Object.values(downloads).filter(
    (d) => !listed.has(d.model) && !report.installed.some((m) => m.name === d.model),
  );

  return (
    <>
      {report.installed.length > 0 ? (
        <div className="local-models">
          {report.installed.map((m) => (
            <div key={m.name} className="local-model-row">
              <button
                className={`local-model-item selectable ${m.name === selectedModel ? "active" : ""}`}
                onClick={() => onSelectModel(m.name)}
              >
                <span className="local-model-radio" />
                <span className="local-model-name" title={m.name}>{m.label ?? modelName(m.name)}</span>
                <span className="local-model-size">{gb(m.size)}</span>
              </button>
              <button
                className="local-model-remove"
                onClick={() => {
                  setRemoveError(null);
                  setConfirmRemove(confirmRemove === m.name ? null : m.name);
                }}
                title={t("settings.local.remove")}
                aria-label={t("settings.local.remove")}
              >
                <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
                  <path d="M3 6h18" />
                  <path d="M8 6V4h8v2" />
                  <path d="M19 6l-1 14H6L5 6" />
                </svg>
              </button>
              {confirmRemove === m.name && (
                <div className="local-model-confirm">
                  <span>{t("settings.local.removeConfirm", { name: m.label ?? modelName(m.name), size: gb(m.size) })}</span>
                  <button className="btn-sm danger" onClick={() => remove(m.name)}>
                    {t("settings.local.remove")}
                  </button>
                  <button className="btn-sm" onClick={() => setConfirmRemove(null)}>
                    {t("settings.cloud.cancel")}
                  </button>
                  {removeError && <span className="test-result err">{removeError}</span>}
                </div>
              )}
            </div>
          ))}
        </div>
      ) : (
        <div className="settings-warning">{t("settings.local.noModels")}</div>
      )}

      <button className="local-more-toggle" onClick={() => setShowMore((v) => !v)} aria-expanded={showMore}>
        <span className="provider-row-chevron">{showMore ? "▾" : "▸"}</span>
        {t("settings.local.more")}
      </button>

      {showMore && (
        <div className="local-more">
          {offered.length > 0 ? (
            <div className="catalog">
              {offered.map((m) => (
                <CatalogRow
                  key={m.tag}
                  entry={m}
                  recommended={m.tag === recommended}
                  progress={downloads[m.tag]}
                  error={errors[m.tag]}
                  onDownload={() => download(m.tag)}
                />
              ))}
            </div>
          ) : (
            <p className="settings-hint">{t("settings.local.allInstalled")}</p>
          )}

          <button className="local-more-toggle small" onClick={() => setShowByName((v) => !v)} aria-expanded={showByName}>
            <span className="provider-row-chevron">{showByName ? "▾" : "▸"}</span>
            {t("settings.local.byName")}
          </button>
          {showByName && (
            <div className="local-advanced">
              <p className="settings-hint">
                {t("settings.local.byNameHint")}{" "}
                <a
                  href="https://huggingface.co/models"
                  onClick={(e) => {
                    e.preventDefault();
                    invoke("open_key_page", { providerId: "hf-gguf" }).catch(() => {});
                  }}
                >
                  https://huggingface.co/models
                </a>
              </p>
              <div className="local-advanced-row">
                <input
                  value={byName}
                  onChange={(e) => setByName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") addByName();
                  }}
                  placeholder="unsloth/Phi-4-mini-instruct-GGUF"
                  spellCheck={false}
                />
                <button
                  className="btn-sm primary"
                  disabled={!byName.trim() || lookingUp || (byNameTag !== null && !!downloads[byNameTag])}
                  onClick={addByName}
                >
                  {lookingUp ? t("settings.local.lookingUp") : t("settings.local.download")}
                </button>
              </div>
              {(byNameError || (byNameTag && errors[byNameTag])) && (
                <span className="test-result err">{byNameError || (byNameTag && errors[byNameTag])}</span>
              )}
            </div>
          )}

          {otherDownloads.map((d) => (
            <div key={d.model} className="catalog-row">
              <div className="catalog-main">
                <span className="catalog-name" title={d.model}>{modelName(d.model)}</span>
              </div>
              <DownloadProgress progress={d} />
            </div>
          ))}
        </div>
      )}
    </>
  );
}

function CatalogRow({
  entry,
  recommended,
  progress,
  error,
  onDownload,
}: {
  entry: CatalogEntry;
  recommended: boolean;
  progress: Progress | undefined;
  error: string | undefined;
  onDownload: () => void;
}) {
  const t = useT();
  return (
    <div className="catalog-row">
      <div className="catalog-main">
        <div className="catalog-title">
          <span className="catalog-name">{entry.name}</span>
          <span className="catalog-tag">{entry.tag}</span>
          {recommended && <span className="catalog-badge">{t("settings.local.recommended")}</span>}
        </div>
        {NOTE_KEYS[entry.note] && <div className="catalog-note">{t(NOTE_KEYS[entry.note])}</div>}
        <div className="catalog-meta">
          <span>{gb(entry.size)}</span>
        </div>
        {error && <div className="test-result err">{error}</div>}
      </div>
      {progress ? (
        <DownloadProgress progress={progress} />
      ) : (
        <button className="btn-sm" onClick={onDownload}>
          {t("settings.local.download")}
        </button>
      )}
    </div>
  );
}

function DownloadProgress({ progress }: { progress: Progress }) {
  const t = useT();
  const pct = progress.total ? Math.min(100, Math.round((progress.completed / progress.total) * 100)) : 0;
  return (
    <div className="catalog-progress">
      <div className="catalog-progress-text">
        {progress.finishing
          ? t("settings.local.finishing")
          : progress.total
            ? t("settings.local.downloading", { done: gb(progress.completed), total: gb(progress.total), percent: pct })
            : t("settings.local.dlStarting")}
      </div>
      <div className="hw-bar">
        <div className="hw-bar-fill" style={{ width: `${progress.finishing ? 100 : pct}%` }} />
      </div>
      {!progress.finishing && (
        <button
          className="btn-sm"
          onClick={() => invoke("cancel_model_download", { name: progress.model }).catch(() => {})}
        >
          {t("settings.cloud.cancel")}
        </button>
      )}
    </div>
  );
}
