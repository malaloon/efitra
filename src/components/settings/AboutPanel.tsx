import { useEffect, useState } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { useT } from "../../i18n";
import { UpdatesSection, type UpdateInfo } from "./UpdatesSection";

const BUILT_WITH = [
  "settings.about.tauri",
  "settings.about.llamacpp",
  "settings.about.pii",
  "settings.about.pdf",
  "settings.about.ocr",
] as const;

export function AboutPanel({ foundUpdate }: { foundUpdate: UpdateInfo | null }) {
  const t = useT();
  const [version, setVersion] = useState("");

  useEffect(() => {
    getVersion().then(setVersion).catch(() => setVersion(""));
  }, []);

  return (
    <div className="settings-section">
      <h3>{t("settings.about.title")}</h3>
      <p className="about-name">
        Efitra {version && <span className="hw-sub">{t("settings.about.version", { version })}</span>}
      </p>
      <p className="settings-hint">{t("settings.about.by")}</p>
      <div className="about-pitch">
        <p className="about-pitch-title">{t("settings.about.ownTitle")}</p>
        <p className="settings-hint">{t("settings.about.ownText")}</p>
        <p className="about-pitch-title">{t("settings.about.structuredTitle")}</p>
        <p className="settings-hint">{t("settings.about.structuredText")}</p>
        <p className="settings-hint">
          <strong className="about-pitch-idea">{t("settings.about.ideaTitle")}</strong> {t("settings.about.ideaText")}
        </p>
      </div>
      <p className="settings-hint">{t("settings.about.files")}</p>
      <UpdatesSection found={foundUpdate} />
      <p className="settings-label settings-divided">{t("settings.about.builtWith")}</p>
      <ul className="privacy-list">
        {BUILT_WITH.map((key) => <li key={key}>{t(key)}</li>)}
      </ul>
      <p className="settings-hint">
        <a
          href="#"
          onClick={(e) => {
            e.preventDefault();
            invoke("open_notices").catch(() => {});
          }}
        >
          {t("settings.about.notices")}
        </a>
      </p>
    </div>
  );
}
