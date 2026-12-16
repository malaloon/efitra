import { useState } from "react";
import { LANGS, useI18n, type Lang } from "../../i18n";
import { loadThemePref, setThemePref, type ThemePref } from "../../lib/theme";
import { JOURNAL_LANGS, loadJournalLanguage, setJournalLanguage, type JournalLanguage } from "../../lib/journalLanguage";

const THEMES: ThemePref[] = ["system", "light", "dark"];

/** A tiny Efitra window in one theme: sidebar, a reply, the user's bubble, the chat bar. */
function Preview({ look }: { look: "light" | "dark" }) {
  return (
    <span className={`theme-preview ${look}`}>
      <span className="tp-sidebar" />
      <span className="tp-main">
        <span className="tp-line long" />
        <span className="tp-line" />
        <span className="tp-bubble" />
        <span className="tp-bar" />
      </span>
    </span>
  );
}

/** Each language under its own name, so it can be found whatever is showing now. */
const LANGUAGE_NAMES: Record<Lang, string> = {
  en: "English",
  fr: "Français",
  es: "Español",
};

export function AppearancePanel() {
  const { t, lang, setLang } = useI18n();
  const [theme, setTheme] = useState<ThemePref>(loadThemePref);
  const [journalLang, setJournalLang] = useState<JournalLanguage>(loadJournalLanguage);

  function chooseTheme(pref: ThemePref) {
    setTheme(pref);
    setThemePref(pref);
  }

  return (
    <div className="settings-section">
      <h3>{t("settings.appearance.title")}</h3>

      <p className="settings-label">{t("settings.appearance.theme")}</p>
      <div className="theme-tiles" role="radiogroup">
        {THEMES.map((pref) => (
          <button
            key={pref}
            role="radio"
            aria-checked={theme === pref}
            className={`theme-tile ${theme === pref ? "active" : ""}`}
            onClick={() => chooseTheme(pref)}
          >
            <span className="theme-tile-art">
              {pref === "system" ? (
                <>
                  <Preview look="light" />
                  <span className="theme-split">
                    <Preview look="dark" />
                  </span>
                </>
              ) : (
                <Preview look={pref} />
              )}
            </span>
            <span className="theme-tile-name">{t(`settings.appearance.${pref}`)}</span>
          </button>
        ))}
      </div>

      <label className="settings-label settings-divided" htmlFor="language-select">{t("settings.appearance.language")}</label>
      <select
        id="language-select"
        className="settings-select"
        value={lang}
        onChange={(e) => setLang(e.target.value as Lang)}
      >
        {LANGS.map((l) => (
          <option key={l} value={l}>
            {LANGUAGE_NAMES[l]}
          </option>
        ))}
      </select>

      <label className="settings-label settings-divided" htmlFor="journal-language-select">{t("settings.appearance.journalLanguage")}</label>
      <p className="settings-hint settings-hint-before">{t("settings.appearance.journalLanguageHint")}</p>
      <select
        id="journal-language-select"
        className="settings-select"
        value={journalLang}
        onChange={(e) => {
          const next = e.target.value as JournalLanguage;
          setJournalLang(next);
          setJournalLanguage(next);
        }}
      >
        <option value="chat">{t("settings.appearance.journalLanguageChat")}</option>
        {JOURNAL_LANGS.map((l) => (
          <option key={l.code} value={l.code}>
            {l.name}
          </option>
        ))}
      </select>
    </div>
  );
}
