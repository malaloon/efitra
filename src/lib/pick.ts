import { invoke } from "@tauri-apps/api/core";

// File dialogs open in the backend, which remembers what was picked:
// commands that read or write a chosen path (import, export, the recovery
// words, moving the data folder) accept only those paths.

/** Files to open. Empty if the dialog was closed. */
export function pickFiles(opts: { title?: string; filterName?: string; extensions?: string[] } = {}): Promise<string[]> {
  return invoke<string[]>("pick_paths", { kind: "files", ...opts }).catch(() => []);
}

/** A folder, or null if the dialog was closed. */
export async function pickFolder(title?: string): Promise<string | null> {
  const paths = await invoke<string[]>("pick_paths", { kind: "folder", title }).catch(() => []);
  return paths[0] ?? null;
}

/** Where to save a file, or null if the dialog was closed. */
export async function pickSaveFile(opts: {
  defaultName: string;
  filterName?: string;
  extensions?: string[];
}): Promise<string | null> {
  const paths = await invoke<string[]>("pick_paths", { kind: "save", ...opts }).catch(() => []);
  return paths[0] ?? null;
}
