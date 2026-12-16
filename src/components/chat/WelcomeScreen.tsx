import { MODE_CONFIG, modeDescription, modeLabel, type LocalStatus } from "../../lib/modes";
import { useT } from "../../i18n";
import { ALL_MODES, missingFor } from "./chatModes";

/** An empty chat: the three modes, and what each still needs. */
export function WelcomeScreen({
  hasLocalModel,
  hasProvider,
  localStatus,
  onOpenSettings,
}: {
  hasLocalModel: boolean;
  hasProvider: boolean;
  localStatus: LocalStatus;
  onOpenSettings: () => void;
}) {
  const t = useT();
  return (
    <div className="welcome-screen">
      <h2>{t("chat.welcome.title")}</h2>
      <p>{t("chat.welcome.text")}</p>
      {/* All three modes; one that can't be used yet says what it
          needs, with a link to Settings. */}
      <div className="mode-hints">
        {ALL_MODES.map((m) => {
          const missing = missingFor(m, hasLocalModel, hasProvider, localStatus);
          return (
            <div key={m} className={`mode-hint ${missing ? "unavailable" : ""}`}>
              <span className="mode-dot" style={{ background: MODE_CONFIG[m].color }} />
              <span>
                <strong>{modeLabel(t, m)}</strong>: {modeDescription(t, m)}
                {missing && (
                  <>
                    {" "}
                    <button className="mode-hint-setup" onClick={onOpenSettings}>
                      {t(missing)}
                    </button>
                  </>
                )}
              </span>
            </div>
          );
        })}
      </div>
      {!hasProvider && !hasLocalModel && <p className="welcome-hint">{t("chat.welcome.noModel")}</p>}
    </div>
  );
}
