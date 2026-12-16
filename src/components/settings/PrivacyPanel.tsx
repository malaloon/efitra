import { useState } from "react";
import { MODE_CONFIG, loadDefaultMode, modeDescription, modeLabel, saveDefaultMode, type Mode } from "../../lib/modes";
import { useT } from "../../i18n";
import { AppLockSettings } from "./AppLockSettings";

const ORDER: Mode[] = ["closed", "private", "open"];

export function PrivacyPanel() {
  const t = useT();
  const [defaultMode, setDefaultMode] = useState<Mode>(() => loadDefaultMode() ?? "closed");
  function choose(mode: Mode) {
    setDefaultMode(mode);
    saveDefaultMode(mode);
  }

  return (
    <div className="settings-section">
      <h3>{t("settings.privacy.title")}</h3>

      <AppLockSettings />

      <p className="settings-label">{t("settings.privacy.newChatsStartIn")}</p>
      <div className="local-models">
        {ORDER.map((m) => (
          <button
            key={m}
            className={`local-model-item selectable ${m === defaultMode ? "active" : ""}`}
            onClick={() => choose(m)}
          >
            <span className="local-model-radio" />
            <span className="mode-dot" style={{ background: MODE_CONFIG[m].color }} />
            <span>
              <strong>{modeLabel(t, m)}</strong>
              <span className="hw-sub">: {modeDescription(t, m)}</span>
            </span>
          </button>
        ))}
      </div>
      <p className="settings-hint settings-hint-after">{t("settings.privacy.fallback")}</p>

      <p className="settings-label settings-divided">{t("settings.privacy.whatEfitraDoes")}</p>
      <ul className="privacy-list">
        {(["closed", "private", "open"] as const).map((m) => (
          <li key={m}>
            <strong>{t("settings.privacy.modeHeading", { mode: modeLabel(t, m) })}</strong>{" "}
            {t(`settings.privacy.${m}`)}
          </li>
        ))}
        <li>{t("settings.privacy.journal")}</li>
        <li>{t("settings.privacy.keys")}</li>
      </ul>
    </div>
  );
}
