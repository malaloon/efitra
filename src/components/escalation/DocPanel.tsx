import { useEffect, type ReactNode, type RefObject } from "react";
import { useT } from "../../i18n";
import { CloseIcon, FileIcon } from "./icons";

/** The document passages being reviewed, in a panel beside the chat (long
    documents don't fit in the card). Escape closes it. */
export function DocPanel({
  files,
  textRef,
  onMouseUp,
  onClose,
  children,
}: {
  files: string[];
  /** The text box, for turning a selection into a position. */
  textRef: RefObject<HTMLDivElement | null>;
  onMouseUp: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const t = useT();
  useEffect(() => {
    const close = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", close);
    return () => window.removeEventListener("keydown", close);
  }, [onClose]);

  return (
    <aside className="doc-panel" aria-label={t("redaction.showDocs")}>
      <div className="doc-panel-header">
        <span className="doc-panel-title" title={files.join(", ")}>
          {FileIcon}
          <span>{files.join(", ")}</span>
        </span>
        <button
          className="doc-panel-close"
          onClick={onClose}
          title={t("redaction.closeDocs")}
          aria-label={t("redaction.closeDocs")}
        >
          {CloseIcon}
        </button>
      </div>
      <p className="redaction-card-hint">{t("redaction.docsHint")}</p>
      <div className="redacted-text redaction-source doc-panel-text" ref={textRef} onMouseUp={onMouseUp}>
        {children}
      </div>
    </aside>
  );
}
