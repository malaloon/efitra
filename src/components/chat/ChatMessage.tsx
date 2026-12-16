import { useT } from "../../i18n";
import { modelName } from "../../lib/modelName";
import type { Message } from "../../lib/types";
import { ComputedBox } from "./ComputedBox";
import { privateAnswer } from "./chatHistory";
import { CheckIcon, CopyIcon, EyeIcon, RetryIcon } from "./icons";
import { ReplyMarkdown } from "./markdown";

/** One message in the chat, with Copy, Retry and the eye (review a
    Private question again) under a reply. */
export function ChatMessage({
  msg,
  copied,
  onCopy,
  onRetry,
  onReviewAgain,
}: {
  msg: Message;
  /** Copy was just clicked: shows a tick for a moment. */
  copied: boolean;
  onCopy: () => void;
  /** Offered only when the reply can be asked again. */
  onRetry: (() => void) | null;
  /** Offered only for a Private reply that can be reviewed again. */
  onReviewAgain: (() => void) | null;
}) {
  const t = useT();
  const answer = privateAnswer(msg.tool_call);
  return (
    <div className={`message ${msg.role} ${answer ? "private-reply" : ""}`}>
      {msg.role === "assistant" ? (
        <div className="markdown-body">
          {answer ? (
            <ReplyMarkdown text={answer.answer} restore={answer.restore} restoredHint={t("chat.restoredHint")} />
          ) : (
            <ReplyMarkdown text={msg.content} />
          )}
          <ComputedBox toolCall={msg.tool_call} />
          {msg.not_saved && <p className="message-not-saved">{t("chat.notSaved")}</p>}
        </div>
      ) : (
        msg.content
      )}
      {msg.role === "assistant" && (
        <div className="message-actions">
          <button className="message-action-btn" title={t("chat.copy")} onClick={onCopy}>
            {copied ? CheckIcon : CopyIcon}
          </button>
          {onRetry && (
            <button className="message-action-btn" title={t("chat.retry")} onClick={onRetry}>
              {RetryIcon}
            </button>
          )}
          {onReviewAgain && (
            <button className="message-action-btn" title={t("chat.reviewAgain")} onClick={onReviewAgain}>
              {EyeIcon}
            </button>
          )}
          {(msg.model || answer?.model) && (
            <span className="message-model-name">{modelName(msg.model || answer!.model!)}</span>
          )}
        </div>
      )}
    </div>
  );
}
