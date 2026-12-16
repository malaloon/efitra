// What of a chat Open mode sends to the cloud. Run with `pnpm test:ui`.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  exchangeModes,
  hasLocalExchanges,
  hidePartialStandIn,
  openHistory,
  restoreStandIns,
} from "../../src/components/chat/chatHistory.ts";
import type { Message } from "../../src/lib/types.ts";

const privateProxy = JSON.stringify({ tool: "privacy_proxy", data: { sent: "x" } });

const chat: Message[] = [
  { role: "user", content: "closed question" },
  { role: "assistant", content: "closed answer", mode: "closed" },
  { role: "user", content: "open question" },
  { role: "assistant", content: "open answer", mode: "open" },
  { role: "user", content: "old private question" },
  // Saved before replies kept their mode: only the privacy marker.
  { role: "assistant", content: "Paul's answer", tool_call: privateProxy },
  { role: "user", content: "stopped before any reply" },
];

test("a question takes its reply's mode, a question with no reply counts as Closed", () => {
  assert.deepEqual(exchangeModes(chat), ["closed", "closed", "open", "open", "private", "private", "closed"]);
});

test("without the user's agreement, Open sends only Open exchanges", () => {
  assert.deepEqual(
    openHistory(chat, false).map((m) => m.content),
    ["open question", "open answer"],
  );
});

test("with the user's agreement, Open sends the whole chat", () => {
  assert.equal(openHistory(chat, true).length, chat.length);
});

test("the question is asked only when there is something local", () => {
  assert.ok(hasLocalExchanges(chat));
  assert.ok(!hasLocalExchanges(chat.slice(2, 4)));
});

test("stand-ins are put back, and one still being written is hidden", () => {
  const restore = [{ placeholder: "[PERSON_1]", original: "Paul" }];
  assert.equal(restoreStandIns("Hello [PERSON_1], and [PERSON_1] again [PER", restore), "Hello Paul, and Paul again ");
  assert.equal(hidePartialStandIn("Done [CUSTOM_"), "Done ");
  assert.equal(hidePartialStandIn("Done [CUSTOM_1]"), "Done [CUSTOM_1]");
});
