import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useT } from "../../i18n";

type RunOn = "auto" | "cpu";

/**
 * Settings > Models: where the local models run (chat and document
 * analysis). Hidden on a computer without a graphics card, where there is
 * nothing to choose.
 */
export function RunOnChoice({ selectedModel }: { selectedModel: string }) {
  const t = useT();
  const [mode, setMode] = useState<RunOn | null>(null);
  const [hasGpu, setHasGpu] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    invoke<{ mode: RunOn; has_gpu: boolean }>("get_run_on")
      .then((r) => {
        setMode(r.mode);
        setHasGpu(r.has_gpu);
      })
      .catch(() => {});
  }, []);

  async function choose(next: RunOn) {
    if (next === mode || preparing) return;
    setError(null);
    try {
      await invoke("set_run_on", { mode: next });
    } catch (err) {
      setError(`${err}`);
      return;
    }
    setMode(next);
    if (!selectedModel) return;
    // The first time on this choice, the model's context is measured again
    // (up to about a minute).
    setPreparing(true);
    try {
      await invoke<number>("prepare_model", { model: selectedModel });
    } catch (err) {
      setError(`${err}`);
    } finally {
      setPreparing(false);
    }
  }

  if (!mode || !hasGpu) return null;

  const options: Array<{ value: RunOn; label: string; sub: string }> = [
    { value: "auto", label: t("settings.runOn.auto"), sub: t("settings.runOn.autoSub") },
    { value: "cpu", label: t("settings.runOn.cpu"), sub: t("settings.runOn.cpuSub") },
  ];

  return (
    <>
      <p className="settings-label settings-divided">{t("settings.runOn.label")}</p>
      <div className="local-models">
        {options.map((o) => (
          <button
            key={o.value}
            className={`local-model-item selectable ${o.value === mode ? "active" : ""}`}
            onClick={() => choose(o.value)}
            disabled={preparing}
          >
            <span className="local-model-radio" />
            <span>
              <strong>{o.label}</strong>
              <span className="hw-sub">: {o.sub}</span>
            </span>
          </button>
        ))}
      </div>
      {preparing && <p className="settings-hint settings-hint-after">{t("settings.runOn.preparing")}</p>}
      {error && <span className="test-result err">{error}</span>}
    </>
  );
}
