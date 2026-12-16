import { area } from "../area";

export const modes = area({
  en: {
    "mode.closed.label": "Closed",
    "mode.closed.description": "Local only: nothing leaves this device",
    "mode.private.label": "Private",
    "mode.private.description": "Personal details are redacted, then sent to the cloud",
    "mode.open.label": "Open",
    "mode.open.description": "Direct to the cloud: fastest, not redacted",
  },
  fr: {
    "mode.closed.label": "Fermé",
    "mode.closed.description": "Local uniquement: rien ne quitte cet appareil",
    "mode.private.label": "Privé",
    "mode.private.description": "Les données personnelles sont masquées, puis envoyées au cloud",
    "mode.open.label": "Ouvert",
    "mode.open.description": "Directement vers le cloud: le plus rapide, sans masquage",
  },
  es: {
    "mode.closed.label": "Cerrado",
    "mode.closed.description": "Solo local: nada sale de este dispositivo",
    "mode.private.label": "Privado",
    "mode.private.description": "Los datos personales se ocultan y luego se envían a la nube",
    "mode.open.label": "Abierto",
    "mode.open.description": "Directo a la nube: lo más rápido, sin ocultar datos",
  },
});
