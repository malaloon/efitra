import { useEffect, useState, type ReactNode } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { TopBar } from "../shell/WindowBar";
import { LockScreen } from "./LockScreen";
import { SetupWizard } from "./SetupWizard";
import { refreshAppLock, useAppLock } from "../../lib/appLock";
import { forgetReviews } from "../../lib/reviewCache";

/** Use is reported to the backend at most this often. */
const REPORT_EVERY_MS = 20_000;

/** Shows the app, or only the lock screen while Efitra is locked
 * (Settings > Privacy > App lock). Locked, the app isn't drawn at all:
 * unlocking opens it fresh, like starting Efitra. */
export function LockGate({ children }: { children: ReactNode }) {
  const lock = useAppLock();
  const [unreadable, setUnreadable] = useState(false);
  // A lock from before encryption: offer the set-up once per launch.
  const [legacyDismissed, setLegacyDismissed] = useState(false);

  useEffect(() => {
    refreshAppLock().catch(() => {
      // Can't read the lock: the backend refuses requests while locked
      // anyway, so show the app rather than an empty window.
      setUnreadable(true);
    });
  }, []);

  // Lock after the chosen time without mouse or keyboard use in Efitra:
  // the backend keeps the time and locks (a timer here would slow down
  // while the window is hidden); the window only says when it's used.
  const watching = !!lock && lock.enabled && !lock.locked && lock.after_minutes > 0;
  useEffect(() => {
    if (!watching) return;
    let reported = 0;
    const used = () => {
      if (Date.now() - reported < REPORT_EVERY_MS) return;
      reported = Date.now();
      invoke("app_lock_touch").catch(() => {});
    };
    used();
    const events = ["pointermove", "pointerdown", "keydown", "wheel"] as const;
    events.forEach((e) => window.addEventListener(e, used, { passive: true }));
    return () => events.forEach((e) => window.removeEventListener(e, used));
  }, [watching]);

  // Locked by the backend after the time without use.
  useEffect(() => {
    const locked = listen("app-locked", () => {
      forgetReviews();
      refreshAppLock().catch(() => {});
    });
    return () => {
      locked.then((f) => f());
    };
  }, []);

  // Until the lock is read, nothing but the top bar: the app mustn't
  // show, even for a moment, when Efitra starts locked.
  if (!lock && !unreadable) {
    return (
      <div className="app-frame">
        <TopBar />
      </div>
    );
  }
  if (lock?.locked) {
    return (
      <div className="app-frame">
        <TopBar />
        <LockScreen initialWait={lock.retry_in} problem={lock.problem} canRecover={lock.encrypted} />
      </div>
    );
  }
  return (
    <>
      {children}
      {lock?.legacy && !legacyDismissed && (
        <SetupWizard mode="legacy" onClose={() => setLegacyDismissed(true)} />
      )}
    </>
  );
}
