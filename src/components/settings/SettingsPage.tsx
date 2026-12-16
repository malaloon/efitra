import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { PrivacyPanel } from "./PrivacyPanel";
import { HardwarePanel } from "./HardwarePanel";
import { DataPanel } from "./DataPanel";
import { AboutPanel } from "./AboutPanel";
import type { UpdateInfo } from "./UpdatesSection";
import { AppearancePanel } from "./AppearancePanel";
import { RunOnChoice } from "./RunOnChoice";
import { LocalModels } from "./LocalModels";
import { SETTINGS_ICONS } from "./icons";
import { useT } from "../../i18n";
import type { LocalStatus } from "../../lib/modes";

interface Provider {
  id: string;
  name: string;
  api_url: string;
  /** Last 4 characters of the key; the key itself never leaves the backend. */
  key_hint: string;
  model: string;
}

/** Result of `list_provider_models`. */
interface ProviderModels {
  models: string[];
  default_model: string;
  /** The user's pick; null means the default is used. */
  selected: string | null;
  /** The pick was no longer offered by the provider and was just reset. */
  reset: boolean;
}

type ModelListState = { loading: true } | { error: string } | ProviderModels;

/** Progress of trying a newly picked model before it's saved. */
type ModelCheck = { checking?: string; failed?: string; error?: string };

// The backend sets each provider's default model and name
// (`provider_model_and_name`); these values are only what gets saved.
// Logos in public/providers/: claude, openai and mistral are from Jan
// (janhq/jan, Apache-2.0), ollama-cloud from AnythingLLM (MIT). The marks are
// the providers' trademarks, used only to identify them; before a public
// release, consider the files from each company's official brand page.
const CLOUD_PRESETS = [
  { id: "claude", name: "Claude (Anthropic)", api_url: "https://api.anthropic.com/v1/messages", model: "claude-haiku-4-5", key_url: "https://console.anthropic.com/settings/keys", logo: "/providers/claude.svg" },
  { id: "openai", name: "ChatGPT (OpenAI)", api_url: "https://api.openai.com/v1/chat/completions", model: "gpt-5", key_url: "https://platform.openai.com/api-keys", logo: "/providers/openai.svg" },
  { id: "mistral", name: "Mistral", api_url: "https://api.mistral.ai/v1/chat/completions", model: "ministral-3b-2512", key_url: "https://console.mistral.ai/api-keys", logo: "/providers/mistral.svg" },
  { id: "ollama-cloud", name: "Ollama Cloud", api_url: "https://ollama.com/v1/chat/completions", model: "gpt-oss:20b", key_url: "https://ollama.com/settings/keys", logo: "/providers/ollama-cloud.png" },
];
interface SettingsPageProps {
  onClose: () => void;
  selectedModel: string;
  onSelectModel: (model: string) => void;
  localStatus: LocalStatus;
  /** Open on this part (the update notice opens About). */
  initialCategory?: "about";
  /** A newer version found by the check at start. */
  foundUpdate: UpdateInfo | null;
}

export function SettingsPage({
  onClose,
  selectedModel,
  onSelectModel,
  localStatus,
  initialCategory,
  foundUpdate,
}: SettingsPageProps) {
  const t = useT();
  const [providers, setProviders] = useState<Provider[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [apiKey, setApiKey] = useState("");
  const [guideOpen, setGuideOpen] = useState(false);
  const [testing, setTesting] = useState<string | null>(null);
  const [testResult, setTestResult] = useState<{ id: string; ok: boolean; msg: string } | null>(null);
  const [modelLists, setModelLists] = useState<Record<string, ModelListState>>({});
  const [modelChecks, setModelChecks] = useState<Record<string, ModelCheck>>({});

  useEffect(() => {
    loadProviders();
  }, []);

  async function loadProviders() {
    const list = await invoke<Provider[]>("get_providers");
    setProviders(list);
    setActiveId(await invoke<string | null>("get_active_provider"));
    list
      .filter((p) => CLOUD_PRESETS.some((preset) => preset.id === p.id) && p.key_hint)
      .forEach((p) => loadModelList(p.id));
  }

  /** Asks the provider (through the backend, which holds the key) which models this key can use. */
  async function loadModelList(id: string) {
    setModelLists((prev) => ({ ...prev, [id]: { loading: true } }));
    try {
      const result = await invoke<ProviderModels>("list_provider_models", { id });
      setModelLists((prev) => ({ ...prev, [id]: result }));
    } catch (err) {
      setModelLists((prev) => ({ ...prev, [id]: { error: `${err}` } }));
    }
  }

  /** The backend tries the model before saving it, so this can fail (e.g. not in the key's plan). */
  async function chooseModel(id: string, model: string) {
    setModelChecks((prev) => ({ ...prev, [id]: { checking: model } }));
    try {
      await invoke("set_provider_model", { id, model: model || null });
      setModelLists((prev) => {
        const current = prev[id];
        if (!current || !("models" in current)) return prev;
        return { ...prev, [id]: { ...current, selected: model || null, reset: false } };
      });
      setModelChecks((prev) => ({ ...prev, [id]: {} }));
    } catch (err) {
      setModelChecks((prev) => ({ ...prev, [id]: { failed: model, error: `${err}` } }));
    }
  }

  async function useProvider(id: string) {
    await invoke("set_active_provider", { id });
    // Re-read rather than trusting `id`: the backend won't pick a provider
    // this build can't talk to, and the badge should show what it really uses.
    await loadProviders();
  }

  async function saveProvider(preset: typeof CLOUD_PRESETS[number]) {
    if (!apiKey.trim()) return;
    try {
      await invoke("save_provider", {
        id: preset.id,
        name: preset.name,
        apiKey: apiKey.trim(),
        model: preset.model,
      });
    } catch (err) {
      setTestResult({ id: preset.id, ok: false, msg: `${err}` });
      return;
    }
    setApiKey("");
    setEditing(null);
    await loadProviders();
  }

  async function removeProvider(id: string) {
    await invoke("remove_provider", { id });
    await loadProviders();
  }

  async function testProvider(p: Provider) {
    setTesting(p.id);
    setTestResult(null);
    try {
      await invoke<boolean>("test_provider", { id: p.id });
      setTestResult({ id: p.id, ok: true, msg: t("settings.cloud.connected") });
    } catch (err) {
      setTestResult({ id: p.id, ok: false, msg: `${err}` });
    } finally {
      setTesting(null);
      // The test falls back to the default if the picked model is gone;
      // reload so the dropdown shows that.
      await loadModelList(p.id);
    }
  }

  const CATEGORIES = [
    { id: "models", icon: SETTINGS_ICONS.models },
    { id: "appearance", icon: SETTINGS_ICONS.appearance },
    { id: "privacy", icon: SETTINGS_ICONS.privacy },
    { id: "hardware", icon: SETTINGS_ICONS.hardware },
    { id: "data", icon: SETTINGS_ICONS.data },
    { id: "about", icon: SETTINGS_ICONS.about },
  ] as const;
  const [category, setCategory] = useState<(typeof CATEGORIES)[number]["id"]>(initialCategory ?? "models");
  const [expanded, setExpanded] = useState<string | null>(null);

  // One row per provider Efitra offers, plus any saved provider this version
  // no longer offers (so its key can still be removed).
  const rows: {
    id: string;
    name: string;
    logo: string | null;
    preset: (typeof CLOUD_PRESETS)[number] | null;
    saved: Provider | null;
  }[] = [
    ...CLOUD_PRESETS.map((preset) => ({
      id: preset.id,
      name: preset.name,
      logo: preset.logo,
      preset,
      saved: providers.find((p) => p.id === preset.id) ?? null,
    })),
    ...providers
      .filter((p) => !CLOUD_PRESETS.some((preset) => preset.id === p.id))
      .map((p) => ({ id: p.id, name: p.name, logo: null, preset: null, saved: p })),
  ];

  return (
    <div className="settings-page">
      <div className="settings-body">
        <div className="settings-nav" data-tauri-drag-region>
          <button className="journal-back settings-back" onClick={onClose} title={t("settings.close")} aria-label={t("settings.close")}>
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
              <path d="m15 18-6-6 6-6" />
            </svg>
          </button>
          <h2 className="settings-title">{t("settings.title")}</h2>
          {CATEGORIES.map((c) => (
            <button
              key={c.id}
              className={`settings-nav-item ${category === c.id ? "active" : ""}`}
              onClick={() => setCategory(c.id)}
            >
              <span className="settings-nav-icon">{c.icon}</span>
              {t(`settings.nav.${c.id}`)}
            </button>
          ))}
        </div>

        <div className="settings-main">
        <div className="settings-content">
      {category === "appearance" && <AppearancePanel />}
      {category === "privacy" && <PrivacyPanel />}
      {category === "hardware" && <HardwarePanel />}
      {category === "data" && <DataPanel />}
      {category === "about" && <AboutPanel foundUpdate={foundUpdate} />}

      {category === "models" && (
      <>
      <div className="settings-section">
        <div className="settings-section-head">
          <h3>{t("settings.local.title")}</h3>
        </div>
        <p className="settings-hint">{t("settings.local.hint")}</p>
        {localStatus === "off" ? (
          <div className="settings-warning">{t("settings.local.none")}</div>
        ) : localStatus === "starting" ? (
          <p className="settings-hint">{t("settings.local.starting")}</p>
        ) : (
          <>
            <LocalModels selectedModel={selectedModel} onSelectModel={onSelectModel} />
            <RunOnChoice selectedModel={selectedModel} />
          </>
        )}
      </div>

      <div className="settings-section">
        <h3>{t("settings.cloud.title")}</h3>
        <p className="settings-hint">{t("settings.cloud.hint")}</p>

        <div className="provider-rows">
          {rows.map((row) => {
            const isActive = row.saved !== null && row.id === activeId;
            const isOpen = expanded === row.id;
            return (
              <div key={row.id} className={`provider-row ${isOpen ? "open" : ""} ${isActive ? "active-provider" : ""}`}>
                <button className="provider-row-head" onClick={() => setExpanded(isOpen ? null : row.id)}>
                  <span className="provider-logo">
                    {row.logo ? <img src={row.logo} alt="" /> : row.name.charAt(0)}
                  </span>
                  <span className="provider-row-name">{row.name}</span>
                  <span className={`provider-row-status ${row.saved ? "connected" : ""}`}>
                    {isActive
                      ? t("settings.cloud.inUse")
                      : row.saved
                        ? t("settings.cloud.connected")
                        : t("settings.cloud.addKey")}
                  </span>
                  <span className="provider-row-chevron">{isOpen ? "▾" : "▸"}</span>
                </button>

                {isOpen && row.saved && (
                  <div className="provider-row-body">
                    <div className="provider-actions">
                      <span className="provider-key">
                        {row.saved.key_hint ? `••••${row.saved.key_hint}` : t("settings.cloud.keyMissing")}
                      </span>
                      {!isActive && row.preset && (
                        <button className="btn-sm primary" onClick={() => useProvider(row.id)}>
                          {t("settings.cloud.useThis")}
                        </button>
                      )}
                      <button
                        className="btn-sm"
                        onClick={() => testProvider(row.saved!)}
                        disabled={testing === row.id}
                      >
                        {testing === row.id ? t("settings.cloud.testing") : t("settings.cloud.test")}
                      </button>
                      <button className="btn-sm danger" onClick={() => removeProvider(row.id)}>
                        {t("settings.cloud.remove")}
                      </button>
                      {testResult?.id === row.id && (
                        <span className={`test-result ${testResult.ok ? "ok" : "err"}`}>
                          {testResult.msg}
                        </span>
                      )}
                    </div>
                    {row.preset ? (
                      <ModelPicker
                        state={modelLists[row.id]}
                        check={modelChecks[row.id]}
                        onChoose={(model) => chooseModel(row.id, model)}
                        onRetry={() => loadModelList(row.id)}
                      />
                    ) : (
                      <p className="provider-model-note">{t("settings.cloud.unsupported")}</p>
                    )}
                  </div>
                )}

                {isOpen && !row.saved && row.preset && (
                  <div className="provider-row-body provider-edit">
                    <input
                      type="password"
                      placeholder={t("settings.cloud.pasteKey")}
                      value={editing === row.id ? apiKey : ""}
                      onChange={(e) => { setEditing(row.id); setApiKey(e.target.value); }}
                      autoFocus
                    />
                    <div className="provider-edit-actions">
                      <button className="btn-sm primary" onClick={() => saveProvider(row.preset!)}>
                        {t("settings.cloud.save")}
                      </button>
                      <button className="btn-sm" onClick={() => { setExpanded(null); setEditing(null); setApiKey(""); }}>
                        {t("settings.cloud.cancel")}
                      </button>
                    </div>
                    {testResult?.id === row.id && !testResult.ok && (
                      <span className="test-result err">{testResult.msg}</span>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>

        <div className="key-guide">
          <button
            className="local-more-toggle key-guide-title"
            onClick={() => setGuideOpen((v) => !v)}
            aria-expanded={guideOpen}
          >
            <span className="provider-row-chevron">{guideOpen ? "▾" : "▸"}</span>
            {t("settings.cloud.guide.title")}
          </button>
          {guideOpen && (
          <>
          <ol>
            <li>{t("settings.cloud.guide.step1")}</li>
            <li>{t("settings.cloud.guide.step2")}</li>
            <li>{t("settings.cloud.guide.step3")}</li>
          </ol>
          <ul className="key-guide-links">
            {CLOUD_PRESETS.map((preset) => (
              <li key={preset.id}>
                {t("settings.cloud.guide.where", { name: preset.name })}{" "}
                <a
                  href={preset.key_url}
                  onClick={(e) => {
                    e.preventDefault();
                    invoke("open_key_page", { providerId: preset.id }).catch(() => {});
                  }}
                >
                  {preset.key_url.replace(/^https:\/\//, "")}
                </a>
              </li>
            ))}
          </ul>
          <p>{t("settings.cloud.guide.billing")}</p>
          <p className="key-guide-warning">{t("settings.cloud.guide.limit")}</p>
          <p>{t("settings.cloud.guide.secret")}</p>
          </>
          )}
        </div>

      </div>
      </>
      )}
        </div>
        </div>
      </div>
    </div>
  );
}

/** The drop-down value that opens the name field. */
const OTHER_MODEL = "__other__";

/**
 * Model dropdown for a saved cloud provider. The first option (just the
 * model name) keeps Efitra's
 * pick, which follows app updates; the others are Efitra's short list, minus
 * any the provider no longer offers, plus "Other model…" for a name typed
 * by the user (e.g. a model newer than this version of Efitra). A pick is
 * tried before it's saved.
 */
function ModelPicker({
  state,
  check,
  onChoose,
  onRetry,
}: {
  state: ModelListState | undefined;
  check: ModelCheck | undefined;
  onChoose: (model: string) => void;
  onRetry: () => void;
}) {
  const t = useT();
  const [typing, setTyping] = useState(false);
  const [name, setName] = useState("");
  if (!state) return null;
  if ("loading" in state) {
    return <div className="provider-model"><span className="provider-model-note">{t("settings.model.loading")}</span></div>;
  }
  if ("error" in state) {
    return (
      <div className="provider-model">
        <span className="provider-model-note err">{t("settings.model.loadFailed")}</span>
        <button className="btn-sm" onClick={onRetry}>{t("settings.model.retry")}</button>
      </div>
    );
  }
  const others = state.models.filter((m) => m !== state.default_model);
  // A model typed in earlier isn't on the short list; still show it.
  if (state.selected && !others.includes(state.selected)) others.push(state.selected);

  function submitTyped() {
    const model = name.trim();
    if (!model) return;
    onChoose(model);
    setTyping(false);
    setName("");
  }

  return (
    <div className="provider-model">
      <label className="provider-model-label">
        {t("settings.model.label")}
        <select
          value={typing ? OTHER_MODEL : state.selected ?? ""}
          disabled={!!check?.checking}
          onChange={(e) => {
            if (e.target.value === OTHER_MODEL) {
              setTyping(true);
              return;
            }
            setTyping(false);
            onChoose(e.target.value);
          }}
        >
          <option value="">{state.default_model}</option>
          {others.map((m) => (
            <option key={m} value={m}>{m}</option>
          ))}
          <option value={OTHER_MODEL}>{t("settings.model.other")}</option>
        </select>
      </label>
      {typing && (
        <div className="provider-model-other">
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") submitTyped();
              if (e.key === "Escape") setTyping(false);
            }}
            placeholder={t("settings.model.otherPlaceholder")}
            spellCheck={false}
            autoFocus
          />
          <button className="btn-sm primary" disabled={!name.trim()} onClick={submitTyped}>
            {t("settings.model.use")}
          </button>
          <button className="btn-sm" onClick={() => setTyping(false)}>
            {t("settings.cloud.cancel")}
          </button>
        </div>
      )}
      {check?.checking && (
        <span className="provider-model-note">{t("settings.model.checking", { model: check.checking })}</span>
      )}
      {check?.failed !== undefined && (
        <span className="provider-model-note err">
          {t("settings.model.failed", { model: check.failed, error: check.error ?? "" })}
        </span>
      )}
      {state.reset && (
        <span className="provider-model-note">{t("settings.model.reset")}</span>
      )}
    </div>
  );
}
