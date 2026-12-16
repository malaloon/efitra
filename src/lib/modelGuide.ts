/**
 * Which local model sizes this much memory runs comfortably. Shared by
 * Settings > Hardware (the guide line) and Settings > Models (which models
 * to offer). Kept on the safe side: Efitra's own privacy engine takes about
 * 3 GB, and long chats and documents need room on top of the model.
 * Rounded to whole GB so a "16 GB" machine (15.9 GB usable) lands in the
 * 16 GB bracket.
 */
export type MemoryBracket = "tiny" | "small" | "medium" | "large";

const GB = 1024 ** 3;

export function memoryBracket(totalBytes: number): MemoryBracket {
  const total = Math.round(totalBytes / GB);
  if (total < 8) return "tiny";
  if (total < 16) return "small";
  if (total < 32) return "medium";
  return "large";
}

/** Largest model (billions of parameters) each bracket runs comfortably. */
export const COMFORTABLE_PARAMS: Record<MemoryBracket, number> = {
  tiny: 3,
  small: 3,
  medium: 4,
  large: 8,
};
