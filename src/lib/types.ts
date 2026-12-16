// Shapes the backend sends, shared by the components that show them.

import type { Mode } from "./modes";

/** A chat message, as `send_message`, `switch_thread` and the others return it. */
export interface Message {
  role: string;
  content: string;
  tool_call?: string | null;
  model?: string | null;
  /** The mode that produced a reply. Absent on replies loaded from a saved
      chat: see ChatPanel's replyMode. */
  mode?: Mode;
  /** The backend couldn't save this reply (see ChatMessage::not_saved). */
  not_saved?: boolean;
}

/** A chat in the sidebar (`list_threads`). */
export interface Thread {
  id: string;
  title: string;
  created_at: string;
}

/** An imported document (`get_documents`). */
export interface DocumentInfo {
  id: string;
  filename: string;
  chunk_count: number;
  page_count: number | null;
  conversation_id: string | null;
  /** The chats the document is included in. */
  used_in: string[];
  created_at: string;
  tag: string | null;
  /** The user stopped its analysis; it waits for Resume. */
  paused: boolean;
  /** Chunks still without a search vector (0 = fully analysed). */
  chunks_left: number;
  /** Kept only for this chat (its id): erased with it. Null = kept. */
  chat_only: string | null;
  /** "wait" until the user picks Keep / Only for this chat, then "go"
   * (analysed) or "skip" (a chat-only file that fits the prompt whole). */
  analysis: string;
}
