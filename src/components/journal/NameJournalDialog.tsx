import { useState } from "react";
import { useT } from "../../i18n";

interface NameJournalDialogProps {
  onCreate: (name: string) => void;
  onCancel: () => void;
}

// "Save to journal" with no journal yet: name one, and the chat is saved to it.
export function NameJournalDialog({ onCreate, onCancel }: NameJournalDialogProps) {
  const t = useT();
  const [name, setName] = useState(() => t("journal.nameDialog.default"));
  const trimmed = name.trim();

  return (
    <div className="dialog-backdrop" onClick={onCancel}>
      <form
        className="dialog"
        role="dialog"
        onClick={(e) => e.stopPropagation()}
        onSubmit={(e) => {
          e.preventDefault();
          if (trimmed) onCreate(trimmed);
        }}
      >
        <h3>{t("journal.nameDialog.title")}</h3>
        <p>{t("journal.nameDialog.body")}</p>
        <input
          className="dialog-input"
          value={name}
          autoFocus
          onFocus={(e) => e.currentTarget.select()}
          placeholder={t("sidebar.journalName")}
          aria-label={t("sidebar.journalName")}
          onChange={(e) => setName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") onCancel();
          }}
        />
        <div className="dialog-actions">
          <button type="button" className="btn-sm" onClick={onCancel}>
            {t("journal.dialog.cancel")}
          </button>
          <button type="submit" className="btn-sm primary" disabled={!trimmed}>
            {t("journal.nameDialog.create")}
          </button>
        </div>
      </form>
    </div>
  );
}
