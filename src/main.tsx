import "./lib/renameStorage";
import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { LockGate } from "./components/lock/LockGate";
import "./styles.css";
import { I18nProvider } from "./i18n";
import { initTheme } from "./lib/theme";

// Before the first render, so the app never flashes the wrong theme.
initTheme();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <I18nProvider>
      <LockGate>
        <App />
      </LockGate>
    </I18nProvider>
  </React.StrictMode>,
);
