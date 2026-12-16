// Which privacy modes a chat can use, and why one can't be used yet.

import { loadDefaultMode, type LocalStatus, type Mode } from "../../lib/modes";

export const ALL_MODES: Mode[] = ["closed", "private", "open"];

export type MissingKey =
  | "chat.mode.needsBoth"
  | "chat.mode.needsLocal"
  | "chat.mode.needsKey"
  | "chat.mode.localStarting"
  | "chat.mode.localOff";

/** Why a mode can't be used yet (a translation key), or null if it can. */
export function missingFor(
  mode: Mode,
  hasLocalModel: boolean,
  hasProvider: boolean,
  localStatus: LocalStatus,
): MissingKey | null {
  const needsLocal = mode !== "open" && !hasLocalModel;
  const needsCloud = mode !== "closed" && !hasProvider;
  // A model may be installed but the service not answering yet: say so.
  if (needsLocal && localStatus === "starting") return "chat.mode.localStarting";
  if (needsLocal && localStatus === "off") return "chat.mode.localOff";
  if (needsLocal && needsCloud) return "chat.mode.needsBoth";
  if (needsLocal) return "chat.mode.needsLocal";
  if (needsCloud) return "chat.mode.needsKey";
  return null;
}

export function availableModes(hasLocalModel: boolean, hasProvider: boolean): Mode[] {
  const modes: Mode[] = [];
  if (hasLocalModel) modes.push("closed");
  if (hasLocalModel && hasProvider) modes.push("private");
  if (hasProvider) modes.push("open");
  return modes;
}

// The default mode from Settings if it can be used, else the most private
// one available (modes[0]).
export function pickMode(modes: Mode[]): Mode | null {
  const preferred = loadDefaultMode();
  return preferred && modes.includes(preferred) ? preferred : modes[0] ?? null;
}
