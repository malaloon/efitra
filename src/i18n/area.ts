/**
 * One area of the app's text in every supported language. English is the
 * source; French and Spanish must have exactly the same keys, so a missing
 * translation is a type error instead of English showing through.
 *
 * Text may contain {placeholders}. A key used with a `count` needs the
 * variants `key_one` and `key_other`.
 */
export function area<T extends Record<string, string>>(strings: {
  en: T;
  fr: Record<keyof T, string>;
  es: Record<keyof T, string>;
}) {
  return strings;
}
