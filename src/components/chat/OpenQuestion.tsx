/** Open mode asking before something local goes to the cloud (selected
    documents, or the chat's Closed and Private exchanges). Not sharing
    comes first and highlighted: the private choice. */
export function OpenQuestion({
  question,
  detail,
  dontShare,
  share,
  onAnswer,
}: {
  question: string;
  detail: string;
  dontShare: string;
  share: string;
  onAnswer: (share: boolean) => void;
}) {
  return (
    <div className="open-doc-question" role="alertdialog">
      <div className="open-pii-text">{question}</div>
      <div className="open-doc-detail">{detail}</div>
      <div className="open-pii-actions">
        <button className="open-pii-btn primary" onClick={() => onAnswer(false)}>
          {dontShare}
        </button>
        <button className="open-pii-btn" onClick={() => onAnswer(true)}>
          {share}
        </button>
      </div>
    </div>
  );
}
