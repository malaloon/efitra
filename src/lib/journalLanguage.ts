// The language journal entries drafted from a chat are written in: the
// chat's own language, or one the user picked. Remembered in this browser profile.
// Languages a small local model writes well; the backend's language_name
// and draft_headings (modules/journal/mod.rs) list the same codes.

export const JOURNAL_LANGS = [
  { code: "en", name: "English" },
  { code: "fr", name: "Français" },
  { code: "es", name: "Español" },
  { code: "de", name: "Deutsch" },
  { code: "it", name: "Italiano" },
  { code: "pt", name: "Português" },
  { code: "nl", name: "Nederlands" },
  { code: "pl", name: "Polski" },
  { code: "tr", name: "Türkçe" },
  { code: "ru", name: "Русский" },
  { code: "zh", name: "中文" },
  { code: "ja", name: "日本語" },
  { code: "ko", name: "한국어" },
] as const;

export type JournalLanguage = "chat" | (typeof JOURNAL_LANGS)[number]["code"];

const JOURNAL_LANG_KEY = "efitra.journalLanguage";

export function loadJournalLanguage(): JournalLanguage {
  try {
    const v = localStorage.getItem(JOURNAL_LANG_KEY);
    return JOURNAL_LANGS.find((l) => l.code === v)?.code ?? "chat";
  } catch {
    return "chat";
  }
}

export function setJournalLanguage(lang: JournalLanguage) {
  try {
    localStorage.setItem(JOURNAL_LANG_KEY, lang);
  } catch {
    // Storage unavailable: the choice applies until the app restarts.
  }
}
