import { useT } from "../../i18n";
import { Spinner } from "./icons";

export interface FileActivityProps {
  importingFiles: string[];
  importPages: Record<string, { page: number; pages: number }>;
  preparingDocs: Array<{ id: string; filename: string }>;
  preparingProgress: number | null;
  preparingMinutesLeft: number | null;
  onStopPreparing: () => void;
  pausedDocs: Array<{ id: string; filename: string }>;
  pausedProgress: number | null;
  onResumePaused: () => void;
}

/** Beside the + button: what's being done with the user's files, from the
 *  import (reading, page by page for scans) to getting them ready for
 *  questions, with a progress bar. Nothing when no file is busy. */
export function FileActivity({
  importingFiles,
  importPages,
  preparingDocs,
  preparingProgress,
  preparingMinutesLeft,
  onStopPreparing,
  pausedDocs,
  pausedProgress,
  onResumePaused,
}: FileActivityProps) {
  const t = useT();
  // One word and a percentage: a file name doesn't fit beside the + button
  // (it was cut to "Getting Pen… ready fo…"), so it goes in the tooltip.
  let text: string;
  let title: string;
  let progress: number | null = null;
  let left: string | null = null;
  // Pause while analysing, Resume while paused (in the middle of the
  // ring); nothing while reading.
  let action: { label: string; onClick: () => void } | null = null;
  if (importingFiles.length > 0) {
    text = t("chat.reading");
    title = importingFiles.join(", ");
    const pages = importingFiles.length === 1 ? importPages[importingFiles[0]] : undefined;
    if (pages) progress = (pages.page - 1) / pages.pages;
  } else if (preparingDocs.length > 0) {
    text = t("chat.analysing");
    title = preparingDocs.map((d) => t("chat.analysingFile", { name: d.filename })).join("\n");
    progress = preparingProgress;
    if (preparingMinutesLeft !== null) left = t("chat.minutesLeft", { count: preparingMinutesLeft });
    action = { label: t("chat.pause"), onClick: onStopPreparing };
  } else if (pausedDocs.length > 0) {
    text = t("chat.paused");
    title = pausedDocs.map((d) => t("chat.pausedFile", { name: d.filename })).join("\n");
    progress = pausedProgress;
    action = { label: t("chat.resume"), onClick: onResumePaused };
  } else {
    return null;
  }
  const paused = importingFiles.length === 0 && preparingDocs.length === 0;
  return (
    <div className={"composer-importing" + (paused ? " paused" : "")} title={title} role="status">
      {action ? (
        <button
          className={"activity-ring" + (paused ? " paused" : "")}
          onClick={action.onClick}
          title={action.label}
          aria-label={action.label}
        >
          {paused ? (
            <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden>
              <path d="M2 1l5 3-5 3z" fill="currentColor" />
            </svg>
          ) : (
            <svg width="8" height="8" viewBox="0 0 8 8" aria-hidden>
              <rect x="1.5" y="1" width="1.8" height="6" rx="0.5" fill="currentColor" />
              <rect x="4.7" y="1" width="1.8" height="6" rx="0.5" fill="currentColor" />
            </svg>
          )}
        </button>
      ) : (
        !paused && <Spinner />
      )}
      <span className={paused ? "" : "shimmer-text"}>{text}</span>
      {progress !== null && <span className="activity-percent">{Math.round(progress * 100)}%</span>}
      {left && <span className="activity-left">· {left}</span>}
      <span className={"activity-bar" + (progress === null && !paused ? " indeterminate" : "")}>
        <span style={progress === null ? undefined : { width: `${Math.max(4, progress * 100)}%` }} />
      </span>
    </div>
  );
}
