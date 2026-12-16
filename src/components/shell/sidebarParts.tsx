import { useState } from "react";
import { useT } from "../../i18n";

/** Which rows of a list are open (a chat's files, a journal's entries). */
export function useOpenRows() {
  const [open, setOpen] = useState<Set<string>>(new Set());
  function toggle(id: string) {
    setOpen((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }
  return { open, toggle };
}

/** The search box above a sidebar list; Escape or ✕ clears it. */
export function SidebarSearch({
  value,
  placeholder,
  onChange,
}: {
  value: string;
  placeholder: string;
  onChange: (value: string) => void;
}) {
  const t = useT();
  return (
    <div className="sidebar-search-row search-field">
      <input
        className="sidebar-search"
        placeholder={placeholder}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => e.key === "Escape" && onChange("")}
      />
      {value && (
        <button className="search-clear" title={t("journal.list.clearSearch")} onClick={() => onChange("")}>
          ✕
        </button>
      )}
    </div>
  );
}

/** Renaming a row in place: Enter or leaving the box saves, Escape cancels. */
export function RenameInput({
  value,
  onChange,
  onCommit,
  onCancel,
}: {
  value: string;
  onChange: (value: string) => void;
  onCommit: () => void;
  onCancel: () => void;
}) {
  return (
    <input
      className="thread-item-rename-input"
      value={value}
      autoFocus
      onClick={(e) => e.stopPropagation()}
      onChange={(e) => onChange(e.target.value)}
      onBlur={onCommit}
      onKeyDown={(e) => {
        if (e.key === "Enter") onCommit();
        if (e.key === "Escape") onCancel();
      }}
    />
  );
}

/** The › before a row that can open, or the same room left empty. */
export function RowChevron({
  show,
  open,
  title,
  onToggle,
}: {
  show: boolean;
  open: boolean;
  title: string;
  onToggle: () => void;
}) {
  if (!show) return <span className="thread-item-chevron-spacer" />;
  return (
    <button
      className={`thread-item-chevron ${open ? "open" : ""}`}
      title={title}
      onClick={(e) => {
        e.stopPropagation();
        onToggle();
      }}
    >
      ›
    </button>
  );
}
