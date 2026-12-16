// The three privacy modes, shared by the chat composer and Settings > Privacy.

import type { T } from "../i18n";

export type Mode = "open" | "closed" | "private";

/** Each mode's dot color. Labels and descriptions are translated: see modeLabel. */
export const MODE_CONFIG: Record<Mode, { color: string }> = {
  closed: { color: "var(--success)" },
  private: { color: "var(--accent)" },
  open: { color: "var(--warning)" },
};

export function modeLabel(t: T, mode: Mode): string {
  return t(`mode.${mode}.label`);
}

export function modeDescription(t: T, mode: Mode): string {
  return t(`mode.${mode}.description`);
}

const DEFAULT_MODE_KEY = "efitra.defaultChatMode";

/** The mode new chats start in, if the user picked one in Settings. */
export function loadDefaultMode(): Mode | null {
  try {
    const v = localStorage.getItem(DEFAULT_MODE_KEY);
    return v === "closed" || v === "private" || v === "open" ? v : null;
  } catch {
    return null;
  }
}

export function saveDefaultMode(mode: Mode) {
  try {
    localStorage.setItem(DEFAULT_MODE_KEY, mode);
  } catch {
    // Storage unavailable — new chats fall back to the safest mode.
  }
}


/** Whether the local model engine (llama.cpp) is there. */
export type LocalStatus = "starting" | "connected" | "off";
