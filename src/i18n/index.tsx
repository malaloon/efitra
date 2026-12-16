import { createContext, useCallback, useContext, useState, type ReactNode } from "react";
import { STRINGS, type Key } from "./strings";

export type Lang = "en" | "fr" | "es";
export const LANGS: Lang[] = ["en", "fr", "es"];

const LANG_KEY = "efitra.lang";

function initialLang(): Lang {
  try {
    const saved = localStorage.getItem(LANG_KEY);
    if (saved === "en" || saved === "fr" || saved === "es") return saved;
  } catch {
    // fall through to the system language
  }
  const sys = navigator.language.slice(0, 2).toLowerCase();
  return sys === "fr" || sys === "es" ? sys : "en";
}

// Also read outside React (date formatting in plain helper functions).
let current: Lang = initialLang();
document.documentElement.lang = current;

/** The UI language, for Intl date/number formatting. */
export function currentLang(): Lang {
  return current;
}

export type Vars = Record<string, string | number>;

/** A plural key's base name: "entries" for "entries_one" / "entries_other". */
type PluralBase = Key extends infer K ? (K extends `${infer B}_one` ? B : never) : never;

function translate(lang: Lang, key: Key | PluralBase, vars?: Vars): string {
  const dict = STRINGS[lang] as Record<string, string>;
  let k: string = key;
  if (vars && typeof vars.count === "number" && !(k in dict)) {
    k = `${key}_${new Intl.PluralRules(lang).select(vars.count) === "one" ? "one" : "other"}`;
  }
  const text = dict[k] ?? (STRINGS.en as Record<string, string>)[k] ?? k;
  return vars ? text.replace(/\{(\w+)\}/g, (m, name) => (name in vars ? String(vars[name]) : m)) : text;
}

export type T = (key: Key | PluralBase, vars?: Vars) => string;

const I18nContext = createContext<{ lang: Lang; setLang: (l: Lang) => void; t: T }>({
  lang: current,
  setLang: () => {},
  t: (key, vars) => translate(current, key, vars),
});

export function I18nProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(current);
  const setLang = useCallback((l: Lang) => {
    current = l;
    document.documentElement.lang = l;
    try {
      localStorage.setItem(LANG_KEY, l);
    } catch {
      // Storage unavailable — the language applies until the app restarts.
    }
    setLangState(l);
  }, []);
  const t = useCallback<T>((key, vars) => translate(lang, key, vars), [lang]);
  return <I18nContext.Provider value={{ lang, setLang, t }}>{children}</I18nContext.Provider>;
}

export function useI18n() {
  return useContext(I18nContext);
}

/** Shorthand for components that only need `t`. */
export function useT(): T {
  return useContext(I18nContext).t;
}
