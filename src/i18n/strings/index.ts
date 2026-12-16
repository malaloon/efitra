import { app } from "./app";
import { chat } from "./chat";
import { docs } from "./docs";
import { journal } from "./journal";
import { lock } from "./lock";
import { modes } from "./modes";
import { redaction } from "./redaction";
import { settings } from "./settings";
import { sidebar } from "./sidebar";

// Every area's text, merged per language. Keys are prefixed by area
// ("chat.", "settings.", ...) so they can't collide.
export const STRINGS = {
  en: { ...app.en, ...chat.en, ...docs.en, ...journal.en, ...lock.en, ...modes.en, ...redaction.en, ...settings.en, ...sidebar.en },
  fr: { ...app.fr, ...chat.fr, ...docs.fr, ...journal.fr, ...lock.fr, ...modes.fr, ...redaction.fr, ...settings.fr, ...sidebar.fr },
  es: { ...app.es, ...chat.es, ...docs.es, ...journal.es, ...lock.es, ...modes.es, ...redaction.es, ...settings.es, ...sidebar.es },
};

export type Key = keyof typeof STRINGS.en;
