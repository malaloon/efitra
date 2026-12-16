// Dark / light theme, or "system" to follow the computer's setting. The
// choice is remembered in this browser profile; anything else saved falls
// back to dark.

export type ThemePref = "system" | "dark" | "light";

const THEME_KEY = "efitra.theme";
const darkQuery = window.matchMedia("(prefers-color-scheme: dark)");

export function loadThemePref(): ThemePref {
  try {
    const v = localStorage.getItem(THEME_KEY);
    return v === "light" || v === "system" ? v : "dark";
  } catch {
    return "dark";
  }
}

function apply(pref: ThemePref) {
  const resolved = pref === "system" ? (darkQuery.matches ? "dark" : "light") : pref;
  document.documentElement.dataset.theme = resolved;
}

export function setThemePref(pref: ThemePref) {
  try {
    localStorage.setItem(THEME_KEY, pref);
  } catch {
    // Storage unavailable: the theme applies until the app restarts.
  }
  apply(pref);
}

/** Applies the saved theme before the first render, and follows the computer's changes on "system". */
export function initTheme() {
  apply(loadThemePref());
  darkQuery.addEventListener("change", () => {
    if (loadThemePref() === "system") apply("system");
  });
}
