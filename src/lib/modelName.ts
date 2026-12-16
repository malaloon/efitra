/**
 * A model's name for people. Models added by name are known by their
 * Hugging Face tag ("hf.co/mistralai/Ministral-3-3B-Reasoning-2512-GGUF:Q4_K_M"):
 * show just the model, "Ministral 3 3B Reasoning 2512", with the file type
 * only when it isn't the usual Q4_K_M. Other names are shown as they are.
 */
export function modelName(tag: string): string {
  const m = tag.match(/^hf\.co\/[^/]+\/(.+?)(?::([^:]+))?$/);
  if (!m) return tag;
  const name = m[1].replace(/[-_.]gguf$/i, "").replace(/[-_]+/g, " ");
  return m[2] && m[2].toUpperCase() !== "Q4_K_M" ? `${name} (${m[2]})` : name;
}
