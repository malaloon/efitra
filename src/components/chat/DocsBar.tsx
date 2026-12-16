import { useState } from "react";
import { useT } from "../../i18n";
import { loadNewFilesChatOnly } from "../../lib/files";
import { FileIcon } from "./icons";

export type SelectedDoc = { id: string; filename: string; chat_only: string | null; analysis: string };

// Up to this many documents are named above the message box; more are
// counted, and the count opens the Documents panel.
const DOCS_BAR_NAMED = 3;

/** Under the message box: the documents this chat can see, the "keep or
    only for this chat" choice for files just added, and the "Erase?"
    question for a chat-only file. */
export function DocsBar({
  selectedDocs,
  preparingDocs,
  awaitingChoice,
  onDeselectDocument,
  onOpenDocuments,
  onSetChatOnly,
  onEraseDocument,
}: {
  selectedDocs: SelectedDoc[];
  preparingDocs: Array<{ id: string; filename: string }>;
  /** Files just added that wait for Keep / Only for this chat. */
  awaitingChoice: SelectedDoc[];
  onDeselectDocument: (docId: string) => void;
  onOpenDocuments: () => void;
  onSetChatOnly: (docId: string, chatOnly: boolean) => void;
  onEraseDocument: (docId: string) => void;
}) {
  const t = useT();
  // The chat-only file whose "Keep in Efitra" menu is open.
  const [chipMenu, setChipMenu] = useState<string | null>(null);
  // The chat-only file waiting for "Erase?" to be confirmed.
  const [eraseTarget, setEraseTarget] = useState<{ id: string; filename: string } | null>(null);

  return (
    <>
      {selectedDocs.length > 0 && (
        <div className="docs-bar">
          <span className="docs-bar-label">
            {FileIcon}
            {t(selectedDocs.length === 1 ? "chat.docsBar.using" : "chat.docsBar.usingMany")}
          </span>
          {selectedDocs.length <= DOCS_BAR_NAMED ? (
            selectedDocs.map((d) => (
              <span
                key={d.id}
                className={"docs-bar-chip" + (preparingDocs.some((p) => p.id === d.id) ? " preparing" : "")}
              >
                <button
                  className="docs-bar-name"
                  // A chat-only file isn't in Documents: its name offers
                  // "Keep in Efitra" instead.
                  onClick={d.chat_only ? () => setChipMenu(chipMenu === d.id ? null : d.id) : onOpenDocuments}
                  title={
                    preparingDocs.some((p) => p.id === d.id)
                      ? t("chat.analysingFile", { name: d.filename })
                      : d.chat_only
                        ? t("chat.chatOnly.keepInEfitra")
                        : t("chat.docsBar.manage")
                  }
                >
                  {d.filename}
                </button>
                {d.chat_only && <span className="docs-bar-tag">{t("chat.chatOnly.tag")}</span>}
                <button
                  className="docs-bar-remove"
                  onClick={() =>
                    d.chat_only ? setEraseTarget({ id: d.id, filename: d.filename }) : onDeselectDocument(d.id)
                  }
                  title={d.chat_only ? t("chat.chatOnly.eraseTitle", { name: d.filename }) : t("chat.docsBar.remove", { name: d.filename })}
                  aria-label={d.chat_only ? t("chat.chatOnly.eraseTitle", { name: d.filename }) : t("chat.docsBar.remove", { name: d.filename })}
                >
                  ×
                </button>
                {chipMenu === d.id && (
                  <div className="docs-bar-menu">
                    <button
                      onClick={() => {
                        setChipMenu(null);
                        onSetChatOnly(d.id, false);
                      }}
                    >
                      {t("chat.chatOnly.keepInEfitra")}
                    </button>
                  </div>
                )}
              </span>
            ))
          ) : (
            <span className="docs-bar-chip">
              <button
                className="docs-bar-name"
                onClick={onOpenDocuments}
                title={selectedDocs.map((d) => d.filename).join(", ")}
              >
                {t("chat.docsBar.count", { count: selectedDocs.length })}
              </button>
            </span>
          )}
          {awaitingChoice.length > 0 && (
            // Right after adding files: keep them, or only for this chat.
            // Asking waits for the choice; the Settings default is the one
            // suggested.
            <div className="docs-bar-choice">
              <span>{t(awaitingChoice.length === 1 ? "chat.chatOnly.ask" : "chat.chatOnly.askMany")}</span>
              <button
                className={loadNewFilesChatOnly() ? "" : "on"}
                onClick={() => awaitingChoice.forEach((d) => onSetChatOnly(d.id, false))}
              >
                {t("chat.chatOnly.keep")}
              </button>
              <button
                className={loadNewFilesChatOnly() ? "on" : ""}
                onClick={() => awaitingChoice.forEach((d) => onSetChatOnly(d.id, true))}
              >
                {t("chat.chatOnly.only")}
              </button>
              <span className="docs-bar-choice-hint">{t("chat.chatOnly.chooseFirst")}</span>
            </div>
          )}
        </div>
      )}
      {eraseTarget && (
        <div className="dialog-backdrop" onClick={() => setEraseTarget(null)}>
          <div className="dialog" role="alertdialog" onClick={(e) => e.stopPropagation()}>
            <h3>{t("chat.chatOnly.eraseTitle", { name: eraseTarget.filename })}</h3>
            <p>{t("chat.chatOnly.eraseText")}</p>
            <div className="dialog-actions">
              <button className="btn-sm" onClick={() => setEraseTarget(null)}>
                {t("chat.chatOnly.cancel")}
              </button>
              <button
                className="btn-sm danger solid"
                onClick={() => {
                  onEraseDocument(eraseTarget.id);
                  setEraseTarget(null);
                }}
              >
                {t("chat.chatOnly.erase")}
              </button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
