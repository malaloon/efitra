const NEW_FILES_KEY = "efitra.newFilesChatOnly";

/** Settings > Privacy: new files are kept only for the chat they're added
 * to (true), or kept in Efitra (false, the default). */
export function loadNewFilesChatOnly(): boolean {
  try {
    return localStorage.getItem(NEW_FILES_KEY) === "1";
  } catch {
    return false;
  }
}

export function saveNewFilesChatOnly(chatOnly: boolean) {
  try {
    localStorage.setItem(NEW_FILES_KEY, chatOnly ? "1" : "0");
  } catch {
    // Storage unavailable: files are kept, the default.
  }
}
