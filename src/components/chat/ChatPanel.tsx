import { Fragment, useState, useRef, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { RedactionPreview, type LocalRedaction } from "../escalation/RedactionPreview";
import type { LocalStatus, Mode } from "../../lib/modes";
import { useT } from "../../i18n";
import { JournalModeIcon } from "../shell/icons";
import type { Message } from "../../lib/types";
import { WorkingDots } from "./WorkingDots";
import { FileActivity } from "./FileActivity";
import { ModePicker } from "./ModePicker";
import { OpenQuestion } from "./OpenQuestion";
import { DocsBar, type SelectedDoc } from "./DocsBar";
import { WelcomeScreen } from "./WelcomeScreen";
import { ChatMessage } from "./ChatMessage";
import { ReplyMarkdown } from "./markdown";
import { Spinner } from "./icons";
import { useChatEvents } from "./useChatEvents";
import { availableModes, pickMode } from "./chatModes";
import {
  hasLocalExchanges,
  hidePartialStandIn,
  openHistory,
  privateAnswer,
  replyMode,
  restoreStandIns,
  sentToCloud,
  statusText,
} from "./chatHistory";

interface EscalateResult {
  redacted_text: string;
  remote_answer: string;
  final_answer: string;
  mapping_id: string;
  model: string;
  not_saved?: boolean;
}

interface ChatPanelProps {
  /** The chat shown: every message and review is for it. */
  conversationId: string | null;
  disabled: boolean;
  selectedModel: string;
  hasLocalModel: boolean;
  hasProvider: boolean;
  localStatus: LocalStatus;
  onAttach: () => void;
  initialMessages: Message[];
  onActivity?: () => void;
  importingFiles: string[];
  /** Scanned pages read so far, by file name, while a PDF is imported. */
  importPages: Record<string, { page: number; pages: number }>;
  /** Imported documents still being prepared for questions. */
  preparingDocs: Array<{ id: string; filename: string }>;
  /** How far that preparation is, 0 to 1, or null when unknown. */
  preparingProgress: number | null;
  /** Minutes still to go, once the speed is known and it's a minute or more. */
  preparingMinutesLeft: number | null;
  /** Asks whether to pause the analysis or remove the files being analysed. */
  onStopPreparing: () => void;
  /** This chat's documents whose analysis the user paused, and how far it got. */
  pausedDocs: Array<{ id: string; filename: string }>;
  pausedProgress: number | null;
  onResumePaused: () => void;
  /** Drafts a journal entry from this chat (local model only) for review. */
  onSaveToJournal: (messages: Message[]) => void;
  draftingJournal: boolean;
  /** Opens Settings (from a mode that needs a model or an API key). */
  onOpenSettings: () => void;
  /** The documents this chat can see, shown above the message box. */
  selectedDocs: SelectedDoc[];
  onDeselectDocument: (docId: string) => void;
  /** Opens the Documents panel beside the chat. */
  onOpenDocuments: () => void;
  onSetChatOnly: (docId: string, chatOnly: boolean) => void;
  /** Erases a chat-only file (it isn't kept anywhere else). */
  onEraseDocument: (docId: string) => void;
}

export function ChatPanel({
  conversationId,
  disabled,
  selectedModel,
  hasLocalModel,
  hasProvider,
  localStatus,
  onAttach,
  initialMessages,
  onActivity,
  importingFiles,
  importPages,
  preparingDocs,
  preparingProgress,
  preparingMinutesLeft,
  onStopPreparing,
  pausedDocs,
  pausedProgress,
  onResumePaused,
  onSaveToJournal,
  draftingJournal,
  onOpenSettings,
  selectedDocs,
  onDeselectDocument,
  onOpenDocuments,
  onSetChatOnly,
  onEraseDocument,
}: ChatPanelProps) {
  const t = useT();
  const [messages, setMessages] = useState<Message[]>(initialMessages);
  const [input, setInput] = useState("");
  const [loading, setLoading] = useState(false);
  const { status, setStatus, streamedText, setStreamedText, acceptTokensRef } = useChatEvents();
  // Picked on the first render, so switching chats never shows a frame
  // with no mode.
  const [mode, setMode] = useState<Mode | null>(() =>
    pickMode(availableModes(hasLocalModel, hasProvider)),
  );
  const [showRedaction, setShowRedaction] = useState(false);
  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);
  // Open mode and the chat's selected documents: the user's answer per
  // document (asked again each time the chat switches to Open), and the
  // question while it's open.
  const [docConsent, setDocConsent] = useState<Record<string, "shared" | "declined">>({});
  const [docQuestion, setDocQuestion] = useState<{
    docs: Array<{ id: string; filename: string }>;
    model: string;
  } | null>(null);
  // Open mode and this chat's Closed or Private exchanges: whether the user
  // agreed to send them too (asked again each time the chat switches to
  // Open), and the question while it's open (with the cloud model's name).
  const [historyConsent, setHistoryConsent] = useState<"shared" | "declined" | null>(null);
  const [historyQuestion, setHistoryQuestion] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const abortRef = useRef<AbortController | null>(null);
  // Set while a send is being prepared, so a second Enter can't start
  // another one alongside it.
  const sendingRef = useRef(false);
  // The cloud model's label ("Provider (model)") as last reported, so a
  // reply cut short by Stop is labelled like a finished one.
  const openModelRef = useRef<string | null>(null);
  // Private mode: stand-in -> real value, for showing the cloud's reply as
  // it streams in (it still holds the stand-ins). Null in other modes.
  const restoreRef = useRef<LocalRedaction[] | null>(null);
  // The reply cut short by Stop, as shown at once: replaced by the one the
  // backend saved (in Private, with what was put back, for the colours,
  // Retry and the eye) when it comes back.
  const stoppedRef = useRef<Message | null>(null);
  // Set while the review screen is open for an earlier question (the eye
  // button): what was in the message box before, and whether the new answer
  // replaces the last exchange.
  const retryRef = useRef<{ draft: string; replaceLast: boolean } | null>(null);
  // That earlier question's choices, to start the review from.
  const [reviewPrevious, setReviewPrevious] = useState<{ sent: string; restore: LocalRedaction[] } | null>(null);
  // The reply whose eye was clicked: the review card opens right under it.
  const [reviewAt, setReviewAt] = useState<number | null>(null);

  useEffect(() => {
    // Reviewing an earlier reply again: its card opens under it, so the
    // chat stays where the eye was clicked.
    if (scrollRef.current && reviewAt === null) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages, streamedText, showRedaction]);

  const modes = availableModes(hasLocalModel, hasProvider);
  useEffect(() => {
    if (mode && modes.includes(mode)) return;
    setMode(pickMode(modes));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasLocalModel, hasProvider]);

  const canSend = !disabled && mode !== null;
  // Files just added wait for Keep / Only for this chat: no question before.
  const awaitingChoice = selectedDocs.filter((d) => d.analysis === "wait");

  function pickModeFromMenu(m: Mode) {
    // Coming into Open: ask again about documents and earlier messages,
    // whatever was answered before.
    if (m === "open" && mode !== "open") {
      setDocConsent({});
      setHistoryConsent(null);
    }
    setMode(m);
  }

  function handleStop() {
    if (abortRef.current) {
      abortRef.current.abort();
      abortRef.current = null;
    }
    acceptTokensRef.current = false;
    // The backend stops writing too, and saves what was written so far.
    invoke("stop_generation", { task: "chat" }).catch(() => {});
    setLoading(false);
    setStatus("");
    // What was already written stays in the chat, with real details back in.
    const partial = restoreRef.current ? restoreStandIns(streamedText, restoreRef.current) : streamedText;
    restoreRef.current = null;
    // Cloud replies are labelled with the cloud model, Closed ones with the local model.
    const model = mode === "closed" ? selectedModel || null : openModelRef.current;
    setStreamedText("");
    const stoppedReply: Message | null = partial.trim()
      ? { role: "assistant", content: partial, model, mode: mode ?? undefined }
      : null;
    stoppedRef.current = stoppedReply;
    setMessages((prev) => {
      const last = prev[prev.length - 1];
      const kept = last && last.role === "assistant" && last.content === "..." ? prev.slice(0, -1) : prev;
      return stoppedReply ? [...kept, stoppedReply] : kept;
    });
  }

  // The saved version of a reply cut short by Stop takes its place.
  function replaceStopped(saved: Message) {
    const shown = stoppedRef.current;
    stoppedRef.current = null;
    if (!shown) return;
    setMessages((prev) => prev.map((m) => (m === shown ? saved : m)));
  }

  async function sendAndReceive(
    userMessage: string,
    consent: Record<string, "shared" | "declined"> = docConsent,
    history: Message[] = messages,
    shareLocal: boolean = historyConsent === "shared",
  ) {
    setLoading(true);
    const sentMode = mode ?? undefined;
    setStatus(mode === "open" ? "Sending to the cloud model" : "Thinking");
    setStreamedText("");
    acceptTokensRef.current = true;

    const controller = new AbortController();
    abortRef.current = controller;

    try {
      const response = await invoke<Message>("send_message", {
        message: userMessage,
        mode,
        model: selectedModel,
        // Open mode only: what the user agreed to share, and the chat so
        // far as the window shows it, its Closed and Private exchanges
        // only if the user agreed (so the window picks what goes out).
        conversationId,
        sharedDocIds: Object.keys(consent).filter((id) => consent[id] === "shared"),
        history:
          mode === "open"
            ? openHistory(history, shareLocal).map((m) => ({ role: m.role, content: m.content }))
            : [],
      });
      if (!controller.signal.aborted) {
        setMessages((prev) => [...prev, { ...response, mode: sentMode }]);
      } else {
        replaceStopped({ ...response, mode: sentMode });
      }
    } catch (err) {
      if (!controller.signal.aborted) {
        setMessages((prev) => [
          ...prev,
          { role: "assistant", content: t("chat.error", { error: String(err) }), mode: sentMode },
        ]);
      }
    } finally {
      if (!controller.signal.aborted) {
        setLoading(false);
        setStatus("");
        setStreamedText("");
        restoreRef.current = null;
      }
      abortRef.current = null;
      // Stopped too: what was written so far is saved, and the chat is listed.
      onActivity?.();
    }
  }

  async function handleSend() {
    if (!input.trim() || loading || !canSend || !mode || awaitingChoice.length > 0 || docQuestion || historyQuestion !== null || sendingRef.current) return;

    if (mode === "private") {
      setShowRedaction(true);
      return;
    }

    sendingRef.current = true;
    try {
      await sendNow();
    } finally {
      sendingRef.current = false;
    }
  }

  async function sendNow(
    consent: Record<string, "shared" | "declined"> = docConsent,
    shareChoice: "shared" | "declined" | null = historyConsent,
  ) {
    const userMessage = input.trim();
    if (!userMessage) return;

    // Open mode: a document selected in this chat goes to the cloud model
    // only once the user says so, asked per document each time the chat
    // switches to Open, on the first send that would include it. Nothing
    // is scanned: the answer is the user's decision.
    if (mode === "open") {
      try {
        const { documents, model } = await invoke<{
          documents: Array<{ id: string; filename: string }>;
          model: string;
        }>("open_mode_documents", { conversationId });
        openModelRef.current = model;
        const undecided = documents.filter((d) => !consent[d.id]);
        if (undecided.length > 0) {
          setDocQuestion({ docs: undecided, model });
          return;
        }
      } catch {
        // Couldn't list them: send without documents.
      }
      // The chat's Closed or Private exchanges: asked each time the chat
      // switches to Open, on the first Open send that follows them. Until
      // then they're left out.
      if (shareChoice === null && hasLocalExchanges(messages)) {
        setHistoryQuestion(openModelRef.current ?? "");
        return;
      }
    }

    const history = messages;
    setInput("");
    setMessages((prev) => [...prev, { role: "user", content: userMessage }]);
    await sendAndReceive(userMessage, consent, history, shareChoice === "shared");
  }

  async function answerHistoryQuestion(share: boolean) {
    const choice = share ? "shared" : "declined";
    setHistoryConsent(choice);
    setHistoryQuestion(null);
    await sendNow(docConsent, choice);
  }

  async function answerDocQuestion(share: boolean) {
    if (!docQuestion) return;
    const next = { ...docConsent };
    for (const d of docQuestion.docs) next[d.id] = share ? "shared" : "declined";
    setDocConsent(next);
    setDocQuestion(null);
    await sendNow(next);
  }

  // Retry repeats exactly what the user did: only for a reply made in the
  // chat's current mode, otherwise switching mode could send a Private or
  // Closed message to the cloud as-is. In Private it reopens the review
  // with the same choices, since everything sent to the cloud goes through it.
  function canRetry(msg: Message): boolean {
    if (loading || !canSend || !mode || replyMode(msg) !== mode) return false;
    return mode !== "private" || (sentToCloud(msg.tool_call) !== null && !!privateAnswer(msg.tool_call));
  }

  // Forgets the last question and its reply, saved ones included, then
  // asks again (only offered on the last exchange).
  async function handleRetry() {
    const last = messages[messages.length - 1];
    if (!last || last.role !== "assistant" || !canRetry(last)) return;
    if (mode === "private") {
      handleReviewAgain(messages.length - 1);
      return;
    }
    const lastUserIndex = messages.map((m) => m.role).lastIndexOf("user");
    if (lastUserIndex < 0) return;
    const lastUser = messages[lastUserIndex];
    await invoke("drop_last_exchange").catch(() => {});
    setMessages((prev) => prev.slice(0, lastUserIndex + 1));
    // History is what came before the question, so it isn't sent twice.
    await sendAndReceive(lastUser.content, docConsent, messages.slice(0, lastUserIndex));
  }

  // The eye on a Private reply: the review screen again for its question,
  // with what was hidden then, to hide more and ask again. For the last
  // reply the new answer replaces it; for an earlier one it's asked anew.
  // Nothing is dropped until the reviewed message is sent.
  function handleReviewAgain(index: number) {
    const answer = privateAnswer(messages[index].tool_call);
    const sent = sentToCloud(messages[index].tool_call);
    const userIndex = messages.slice(0, index).map((m) => m.role).lastIndexOf("user");
    if (!answer || sent === null || userIndex < 0 || loading || !canSend) return;
    retryRef.current = { draft: input, replaceLast: index === messages.length - 1 };
    setReviewPrevious({ sent, restore: answer.restore });
    setReviewAt(index);
    setInput(messages[userIndex].content);
    setShowRedaction(true);
  }

  async function handleEscalateSend(
    redactedText: string,
    mappingId: string,
    released: string[],
    localRedactions: LocalRedaction[],
    // What was reviewed: the message, plus any document passages after it.
    originalText: string,
    restore: LocalRedaction[]
  ) {
    const question = input.trim();
    const replaceLast = retryRef.current?.replaceLast ?? false;
    retryRef.current = null;
    setReviewPrevious(null);
    setReviewAt(null);
    if (replaceLast) {
      // The new answer replaces the last question and its reply.
      await invoke("drop_last_exchange").catch(() => {});
      setMessages((prev) => prev.slice(0, prev.map((m) => m.role).lastIndexOf("user")));
    }
    setMessages((prev) => [...prev, { role: "user", content: question }]);
    setShowRedaction(false);
    setInput("");
    setLoading(true);
    setStatus("Sending to the cloud model");
    setStreamedText("");
    acceptTokensRef.current = true;
    restoreRef.current = restore;
    // Not known until the reply comes back: a reply cut short by Stop has no label.
    openModelRef.current = null;
    const controller = new AbortController();
    abortRef.current = controller;

    try {
      // The backend sends to the provider chosen in Settings (and errors
      // with a "go to Settings" message if none is configured).
      const result = await invoke<EscalateResult>("escalate", {
        originalText,
        redactedText,
        mappingId,
        released,
        localRedactions,
        question,
        restore,
        conversationId,
      });
      const reply: Message = {
        role: "assistant",
        content: result.final_answer,
        model: result.model,
        mode: "private",
        not_saved: result.not_saved,
        tool_call: JSON.stringify({
          tool: "privacy_proxy",
          success: true,
          // The reply as the cloud wrote it, with its stand-ins, and their
          // real values: shown with what Efitra put back marked.
          data: { sent: result.redacted_text, answer: result.remote_answer, restore },
        }),
      };
      if (controller.signal.aborted) replaceStopped(reply);
      else setMessages((prev) => [...prev, reply]);
    } catch (err) {
      if (controller.signal.aborted) return;
      setMessages((prev) => [
        ...prev,
        { role: "assistant", content: t("chat.error", { error: String(err) }), mode: "private" },
      ]);
    } finally {
      if (!controller.signal.aborted) {
        setLoading(false);
        setStatus("");
        setStreamedText("");
      }
      abortRef.current = null;
      onActivity?.();
    }
  }

  function handleEscalateCopy(redactedText: string) {
    navigator.clipboard.writeText(redactedText);
    closeReview();
  }

  // Leaving the review without sending: reviewing an earlier question gives
  // back what was being typed.
  function closeReview() {
    if (retryRef.current) {
      setInput(retryRef.current.draft);
      retryRef.current = null;
    }
    setReviewPrevious(null);
    setReviewAt(null);
    setShowRedaction(false);
  }

  function handleKeyDown(e: React.KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      handleSend();
    }
  }

  const placeholder =
    disabled || !mode ? t("chat.placeholder.noModel") : t(`chat.placeholder.${mode}`);

  const inputArea = (
    <div className="chat-input-area">
      {mode === "open" && docQuestion && (
        <OpenQuestion
          question={t("chat.openDocs.question", {
            files: docQuestion.docs.map((d) => d.filename).join(", "),
            model: docQuestion.model,
          })}
          detail={t("chat.openDocs.asIs")}
          dontShare={t("chat.openDocs.dontShare")}
          share={t("chat.openDocs.share")}
          onAnswer={answerDocQuestion}
        />
      )}
      {mode === "open" && historyQuestion !== null && (
        <OpenQuestion
          question={t("chat.openHistory.question", { model: historyQuestion || t("chat.openHistory.cloudModel") })}
          detail={t("chat.openHistory.asIs")}
          dontShare={t("chat.openHistory.dontShare")}
          share={t("chat.openHistory.share")}
          onAnswer={answerHistoryQuestion}
        />
      )}
      <div className="composer-card">
        <textarea
          className="chat-input"
          placeholder={placeholder}
          value={input}
          onChange={(e) => {
            setInput(e.target.value);
            setDocQuestion(null);
            setHistoryQuestion(null);
          }}
          onKeyDown={handleKeyDown}
          disabled={!canSend}
          rows={1}
        />
        <div className="composer-toolbar">
          <button className="attach-button" onClick={onAttach} title={t("chat.attach")}>
            +
          </button>
          <FileActivity
            importingFiles={importingFiles}
            importPages={importPages}
            preparingDocs={preparingDocs}
            preparingProgress={preparingProgress}
            preparingMinutesLeft={preparingMinutesLeft}
            onStopPreparing={onStopPreparing}
            pausedDocs={pausedDocs}
            pausedProgress={pausedProgress}
            onResumePaused={onResumePaused}
          />
          <ModePicker
            mode={mode}
            hasLocalModel={hasLocalModel}
            hasProvider={hasProvider}
            localStatus={localStatus}
            onPick={pickModeFromMenu}
            onOpenSettings={onOpenSettings}
          />
          {messages.length > 0 && (
            <button
              className="attach-button journal-save-chat"
              onClick={() => onSaveToJournal(messages)}
              disabled={loading || draftingJournal || !hasLocalModel}
              title={hasLocalModel ? t("chat.saveToJournalHint") : t("chat.saveToJournalNoModel")}
              aria-label={t("chat.saveToJournal")}
            >
              {draftingJournal ? <Spinner /> : JournalModeIcon}
            </button>
          )}
          <div className="composer-spacer" />
          {loading ? (
            <button
              className="send-button round stop-button"
              onClick={handleStop}
              title={t("chat.stop")}
              aria-label={t("chat.stop")}
            >
              <span className="stop-square" />
            </button>
          ) : (
            <button
              className="send-button round"
              onClick={handleSend}
              disabled={!canSend || awaitingChoice.length > 0 || !input.trim() || !!docQuestion || historyQuestion !== null}
              title={t("chat.send")}
            >
              ↑
            </button>
          )}
        </div>
      </div>
      <DocsBar
        selectedDocs={selectedDocs}
        preparingDocs={preparingDocs}
        awaitingChoice={awaitingChoice}
        onDeselectDocument={onDeselectDocument}
        onOpenDocuments={onOpenDocuments}
        onSetChatOnly={onSetChatOnly}
        onEraseDocument={onEraseDocument}
      />
      {mode === "open" && (
        <div className="open-mode-notice">
          {t("chat.openNotice")}
        </div>
      )}
    </div>
  );

  const reviewCard = (
    <RedactionPreview
      message={input.trim()}
      conversationId={conversationId}
      onSend={handleEscalateSend}
      onCopy={handleEscalateCopy}
      onCancel={closeReview}
      previous={reviewPrevious ?? undefined}
    />
  );

  if (messages.length === 0 && !loading && !showRedaction) {
    return (
      <>
        <WelcomeScreen
          hasLocalModel={hasLocalModel}
          hasProvider={hasProvider}
          localStatus={localStatus}
          onOpenSettings={onOpenSettings}
        />
        {inputArea}
      </>
    );
  }

  return (
    <>
      <div className="chat-container" ref={scrollRef}>
        {messages.map((msg, i) => (
          <Fragment key={i}>
            <ChatMessage
              msg={msg}
              copied={copiedIndex === i}
              onCopy={() => {
                navigator.clipboard.writeText(msg.content);
                setCopiedIndex(i);
                setTimeout(() => setCopiedIndex((c) => (c === i ? null : c)), 1500);
              }}
              onRetry={i === messages.length - 1 && canRetry(msg) ? handleRetry : null}
              onReviewAgain={
                sentToCloud(msg.tool_call) !== null && privateAnswer(msg.tool_call) && !loading && canSend
                  ? () => handleReviewAgain(i)
                  : null
              }
            />
            {showRedaction && reviewAt === i && reviewCard}
          </Fragment>
        ))}
        {loading && streamedText && (
          <div className={`message assistant ${restoreRef.current ? "private-reply" : ""}`}>
            <div className="markdown-body">
              {restoreRef.current ? (
                <ReplyMarkdown
                  text={hidePartialStandIn(streamedText)}
                  restore={restoreRef.current}
                  restoredHint={t("chat.restoredHint")}
                />
              ) : (
                <ReplyMarkdown text={streamedText} />
              )}
            </div>
          </div>
        )}
        {loading && !streamedText && (
          <div className="message assistant status-message" style={{ opacity: 0.7 }}>
            <span className="shimmer-text">{statusText(t, status || "Thinking")}</span>
            <WorkingDots />
          </div>
        )}
        {/* Private mode: the question and its review, as bubbles in the
            chat (reviewing an earlier question again: a card under its
            reply, above). The message box comes back once it's sent or
            cancelled. */}
        {showRedaction && reviewAt === null && reviewCard}
      </div>
      {!showRedaction && inputArea}
    </>
  );
}
