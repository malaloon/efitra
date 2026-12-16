import { useSyncExternalStore } from "react";
import { invoke } from "@tauri-apps/api/core";
import { forgetReviews } from "./reviewCache";

/** Settings > Privacy > App lock, as the backend sees it. */
export interface LockStatus {
  enabled: boolean;
  locked: boolean;
  /** The data is encrypted (lock on with recovery words). */
  encrypted: boolean;
  /** A lock from before encryption: words and encryption still to set up. */
  legacy: boolean;
  /** Minutes without use before locking; 0 = never (still locks when Efitra opens). */
  after_minutes: number;
  /** Seconds before the next password can be tried (0 = now). */
  retry_in: number;
  /** "missing_key", or another reason the database couldn't be opened. */
  problem: string | null;
}

export interface UnlockResult {
  ok: boolean;
  retry_in: number;
  /** Recovery words only: "count", "unknown:<n>", "checksum" or "wrong". */
  error: string | null;
}

export const LOCK_AFTER_CHOICES = [5, 15, 30, 60, 0] as const;
export const MIN_PASSWORD_CHARS = 8;
export const WORD_COUNT = 12;
/** The words asked back when they're first shown (1-based). */
export const CHECK_POSITIONS = [3, 7, 11] as const;

// One shared copy, so the lock screen, the top bar's padlock and Settings
// all follow the same state.
let status: LockStatus | null = null;
const listeners = new Set<() => void>();

function publish(next: LockStatus) {
  status = next;
  listeners.forEach((f) => f());
}

function subscribe(f: () => void) {
  listeners.add(f);
  return () => listeners.delete(f);
}

/** The lock's state; null until first read. */
export function useAppLock(): LockStatus | null {
  return useSyncExternalStore(subscribe, () => status);
}

export async function refreshAppLock(): Promise<LockStatus> {
  const next = await invoke<LockStatus>("app_lock_status");
  publish(next);
  return next;
}

export async function lockNow() {
  forgetReviews();
  await invoke("app_lock_lock");
  await refreshAppLock();
}

export async function unlock(password: string): Promise<UnlockResult> {
  const result = await invoke<UnlockResult>("app_lock_unlock", { password });
  if (result.ok) await refreshAppLock();
  return result;
}

export async function recover(words: string[], newPassword: string): Promise<UnlockResult> {
  const result = await invoke<UnlockResult>("app_lock_recover", { words, newPassword });
  if (result.ok) await refreshAppLock();
  return result;
}

/** New words to show; kept by the backend until enableLock / replaceWords. */
export function newWords(lang: string): Promise<string[]> {
  return invoke<string[]>("app_lock_new_words", { lang });
}

export function saveWords(path: string, heading: string, note: string): Promise<void> {
  return invoke("app_lock_save_words", { path, heading, note });
}

export async function enableLock(password: string) {
  await invoke("app_lock_enable", { password });
  await refreshAppLock();
}

export async function replaceWords(password: string) {
  await invoke("app_lock_replace_words", { password });
}

export async function disableLock(password: string) {
  await invoke("app_lock_disable", { password });
  await refreshAppLock();
}

export async function changePassword(current: string, next: string) {
  await invoke("app_lock_change", { current, new: next });
}

export async function setLockAfter(minutes: number) {
  await invoke("app_lock_set_after", { minutes });
  await refreshAppLock();
}

/** Lowercase, accents removed: how typed words are compared. */
export function normalizeWord(word: string): string {
  return word.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase().trim();
}

/** Same rule as the backend: the exact word, or the first 4 letters. */
export function sameWord(typed: string, word: string): boolean {
  const a = normalizeWord(typed);
  const b = normalizeWord(word);
  return a === b || (a.length >= 4 && b.startsWith(a.slice(0, 4)) && a.startsWith(b.slice(0, 4)));
}

let wordSet: Promise<string[]> | null = null;

/** Every word of the three lists (accents removed), for marking unknown
 * words as they're typed on the recovery screen. */
export function knownWords(): Promise<string[]> {
  if (!wordSet) wordSet = invoke<string[]>("app_lock_word_list").catch(() => (wordSet = null) ?? []);
  return wordSet;
}

/** False when the word can't be one of the recovery words. Empty is fine
 * (not typed yet). */
export function isKnownWord(typed: string, list: string[]): boolean {
  const t = normalizeWord(typed);
  if (!t || list.length === 0) return true;
  if (list.includes(t)) return true;
  if (t.length < 4) return list.some((w) => w.startsWith(t));
  const prefix = t.slice(0, 4);
  return list.some((w) => w.startsWith(prefix));
}
