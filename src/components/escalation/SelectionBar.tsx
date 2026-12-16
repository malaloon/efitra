import { useT } from "../../i18n";

export type PendingSelection = { start: number; end: number; text: string; top: number; left: number };

/** Room the floating "Hide it?" bar needs (one line of small buttons). */
export const BAR_HEIGHT = 48;

/** "Hide it?" for text the user selected, floating just under the
    selection so it's answered without scrolling. */
export function SelectionBar({
  selection,
  onHide,
  onCancel,
}: {
  selection: PendingSelection;
  onHide: () => void;
  onCancel: () => void;
}) {
  const t = useT();
  return (
    <div
      className="manual-redact-bar floating"
      style={{ top: selection.top, left: selection.left }}
      onMouseDown={(e) => e.preventDefault()}
    >
      <span>
        {t("redaction.redactSelection", {
          text: selection.text.length > 40 ? selection.text.slice(0, 40) + "…" : selection.text,
        })}
      </span>
      <button className="btn-sm primary" onClick={onHide}>{t("redaction.redact")}</button>
      <button className="btn-sm" onClick={onCancel}>{t("redaction.cancel")}</button>
    </div>
  );
}
