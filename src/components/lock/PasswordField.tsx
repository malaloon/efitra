import { useState } from "react";
import { useT } from "../../i18n";

/** A password box with a Show / Hide button. */
export function PasswordField({
  value,
  onChange,
  placeholder,
  autoFocus,
  disabled,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  autoFocus?: boolean;
  disabled?: boolean;
}) {
  const t = useT();
  const [shown, setShown] = useState(false);
  return (
    <div className="password-field">
      <input
        type={shown ? "text" : "password"}
        value={value}
        placeholder={placeholder}
        autoFocus={autoFocus}
        disabled={disabled}
        autoComplete="off"
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
      />
      <button type="button" className="password-show" tabIndex={-1} onClick={() => setShown((s) => !s)}>
        {t(shown ? "lock.hide" : "lock.show")}
      </button>
    </div>
  );
}
