// Display preferences were saved as "vault.*" while the app was called
// Vault, then "warai.*" while it was Waraï. Imported first in main.tsx, so
// they're renamed to "efitra.*" before anything reads them. The newer name
// wins when both are present.

try {
  for (const prefix of ["warai.", "vault."]) {
    for (const key of Object.keys(localStorage)) {
      if (!key.startsWith(prefix)) continue;
      const next = "efitra." + key.slice(prefix.length);
      const value = localStorage.getItem(key);
      if (value !== null && localStorage.getItem(next) === null) localStorage.setItem(next, value);
      localStorage.removeItem(key);
    }
  }
} catch {
  // Storage unavailable: nothing to rename.
}
