// What a chat's messages say about themselves: their mode, what a Private
// reply sent to the cloud, and what of the chat Open mode may send. Plain
// functions, no React, so they can be tested on their own.

import type { LocalRedaction } from "../escalation/redactionSpans";
import type { Mode } from "../../lib/modes";
import type { Restore } from "../../lib/restoredMarks";
import type { Message } from "../../lib/types";
import type { T } from "../../i18n";

export function isPrivacyProxy(toolCall: string | null | undefined): boolean {
  if (!toolCall) return false;
  try {
    return JSON.parse(toolCall).tool === "privacy_proxy";
  } catch {
    return false;
  }
}

/** What a Private reply's question looked like to the cloud model. */
export function sentToCloud(toolCall: string | null | undefined): string | null {
  if (!toolCall) return null;
  try {
    const parsed = JSON.parse(toolCall);
    return parsed.tool === "privacy_proxy" && typeof parsed.data?.sent === "string" ? parsed.data.sent : null;
  } catch {
    return null;
  }
}

/** Hides a stand-in still being written at the end of a streaming reply. */
export function hidePartialStandIn(text: string): string {
  return text.replace(/\[[A-Z_]*\d*$/, "");
}

/** Swaps stand-ins for the real values, and hides a stand-in still being written at the end. */
export function restoreStandIns(text: string, restore: LocalRedaction[]): string {
  let out = text;
  for (const r of restore) out = out.split(r.placeholder).join(r.original);
  return hidePartialStandIn(out);
}

/** A Private reply as the cloud wrote it, with what each stand-in stands for (replies from before this was kept have none). */
export function privateAnswer(
  toolCall: string | null | undefined,
): { answer: string; restore: Restore[]; model?: string } | null {
  if (!toolCall) return null;
  try {
    const data = JSON.parse(toolCall).data;
    return typeof data?.answer === "string" && Array.isArray(data?.restore)
      ? { answer: data.answer, restore: data.restore, model: typeof data.model === "string" ? data.model : undefined }
      : null;
  } catch {
    return null;
  }
}

// Saved replies come back with their mode; older Private ones carry only
// the privacy-proxy marker, and anything else without a mode was local.
export function replyMode(msg: Message): Mode {
  return msg.mode ?? (isPrivacyProxy(msg.tool_call) ? "private" : "closed");
}

/**
 * The mode of each message's exchange: a question takes its reply's mode.
 * A question with no reply (stopped before any text, failed) counts as
 * Closed, so it never goes to the cloud by mistake.
 */
export function exchangeModes(history: Message[]): Mode[] {
  const modes: Mode[] = new Array(history.length);
  let reply: Mode | null = null;
  for (let i = history.length - 1; i >= 0; i--) {
    if (history[i].role === "assistant") {
      reply = replyMode(history[i]);
      modes[i] = reply;
    } else {
      modes[i] = reply ?? "closed";
      reply = null;
    }
  }
  return modes;
}

/**
 * What of the chat so far Open mode sends with a message. Closed and
 * Private exchanges stayed on this computer (Private ones show the real
 * details, not the stand-ins the cloud saw), so they go only when the
 * user agreed for this chat.
 */
export function openHistory(history: Message[], shareLocal: boolean): Message[] {
  const modes = exchangeModes(history);
  return history.filter((_, i) => shareLocal || modes[i] === "open");
}

export function hasLocalExchanges(history: Message[]): boolean {
  return exchangeModes(history).some((m) => m !== "open");
}

// The backend reports progress in English ("chat-status" events); show it
// in the UI language. Anything unknown is shown as sent.
const STATUS_KEYS = {
  Thinking: "chat.status.thinking",
  "Writing a response": "chat.status.writing",
  "Searching your documents": "chat.status.searchingDocs",
  "Reading the document": "chat.status.readingDoc",
  "Checking your documents": "chat.status.checkingDocs",
  "Searching your journal": "chat.status.searchingJournal",
  "Reading your journal": "chat.status.readingJournal",
  "Checking your journal": "chat.status.checkingJournal",
  "Using a tool": "chat.status.usingTool",
  "Reading the table": "chat.status.readingTable",
  Computing: "chat.status.computing",
  "Sending to the cloud model": "chat.status.sendingCloud",
} as const;

export function statusText(t: T, status: string): string {
  const key = STATUS_KEYS[status as keyof typeof STATUS_KEYS];
  return key ? t(key) : status;
}
