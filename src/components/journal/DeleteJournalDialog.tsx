import type { Journal } from "./useJournal";
import { useT } from "../../i18n";

interface DeleteJournalDialogProps {
  journal: Journal;
}

// Deleting a journal takes every entry with it, so the dialog nudges the
// user to keep a copy first.
export function DeleteJournalDialog({ journal }: DeleteJournalDialogProps) {
  const t = useT();
  const { deleteTarget: book, setDeleteTarget, exportBook, deleteBook, notice } = journal;
  if (!book) return null;

  const count = book.entry_count;

  return (
    <div className="dialog-backdrop" onClick={() => setDeleteTarget(null)}>
      <div className="dialog" role="alertdialog" onClick={(e) => e.stopPropagation()}>
        <h3>{t("journal.dialog.title", { name: book.name })}</h3>
        <p>
          {count === 0 ? t("journal.dialog.empty") : t("journal.dialog.entries", { count })}{" "}
          {t("journal.dialog.cantUndo")}
        </p>
        {count > 0 && (
          <p className="dialog-warning">
            {t("journal.dialog.recommendExport")}
          </p>
        )}
        {notice && <p className="journal-notice">{notice}</p>}
        <div className="dialog-actions">
          <button className="btn-sm" onClick={() => setDeleteTarget(null)}>
            {t("journal.dialog.cancel")}
          </button>
          {count > 0 && (
            <button className="btn-sm" onClick={() => exportBook(book)}>
              {t("journal.dialog.exportFirst")}
            </button>
          )}
          <button className="btn-sm danger solid" onClick={() => deleteBook(book)}>
            {t("journal.dialog.delete")}
          </button>
        </div>
      </div>
    </div>
  );
}
