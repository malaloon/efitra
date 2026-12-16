import { useEffect, useState } from "react";
import appIcon from "../../assets/app-icon.png";
import { useT } from "../../i18n";

/** Covers the window while the data is being encrypted or decrypted.
 * Shown only after a second, so a quick conversion doesn't flash. */
export function Working({ label }: { label: string }) {
  const t = useT();
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setShown(true), 1000);
    return () => clearTimeout(timer);
  }, []);
  if (!shown) return null;
  return (
    <div className="lock-working" role="status">
      <img className="lock-app-icon" src={appIcon} alt="" />
      <p className="lock-working-title">{label}</p>
      <div className="lock-progress">
        <span />
      </div>
      <p className="lock-working-hint">{t("lock.dontClose")}</p>
    </div>
  );
}
