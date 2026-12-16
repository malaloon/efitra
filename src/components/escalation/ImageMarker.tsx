import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useT } from "../../i18n";

interface ImageBox {
  text: string;
  left: number;
  top: number;
  right: number;
  bottom: number;
}

interface ImageData {
  image: string;
  width: number;
  height: number;
  boxes: ImageBox[];
}

/** One word of a piece of OCR text and roughly where it is on the image. */
interface Word {
  piece: number;
  /** Where the word is in its piece's text. */
  start: number;
  end: number;
  left: number;
  top: number;
  right: number;
  bottom: number;
}

interface Rect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

// OCR gives one box per line of text; the words are placed in it by their
// position in the text, which is close enough for printed text.
function splitWords(boxes: ImageBox[]): Word[] {
  const words: Word[] = [];
  boxes.forEach((b, piece) => {
    const perChar = (b.right - b.left) / Math.max(b.text.length, 1);
    for (const m of b.text.matchAll(/\S+/g)) {
      const start = m.index ?? 0;
      const end = start + m[0].length;
      words.push({
        piece,
        start,
        end,
        left: b.left + start * perChar,
        right: b.left + end * perChar,
        top: b.top,
        bottom: b.bottom,
      });
    }
  });
  return words;
}

function overlaps(w: Word, r: Rect): boolean {
  return w.left < Math.max(r.x0, r.x1) && w.right > Math.min(r.x0, r.x1) && w.top < Math.max(r.y0, r.y1) && w.bottom > Math.min(r.y0, r.y1);
}

/** True if `word` is part of one of the hidden texts. */
function isHidden(word: string, hidden: string[]): boolean {
  return hidden.some((h) => h.split(/\s+/).includes(word));
}

/**
 * An image from the chat's documents, to hide parts of it by hand: drag a
 * box over what the cloud shouldn't see. Only the image's text is ever sent
 * (never the image), so the words under the box are what gets hidden.
 */
export function ImageMarker({
  documentId,
  filename,
  hidden,
  onHide,
  onClose,
}: {
  documentId: string;
  filename: string;
  /** Texts already hidden, shown blacked out on the image. */
  hidden: string[];
  /** Hides these texts (phrases from the image's text). */
  onHide: (texts: string[]) => void;
  onClose: () => void;
}) {
  const t = useT();
  const [data, setData] = useState<ImageData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [drag, setDrag] = useState<Rect | null>(null);
  const [marked, setMarked] = useState<Set<number>>(new Set());
  const imgRef = useRef<HTMLImageElement>(null);

  useEffect(() => {
    invoke<ImageData>("document_image", { documentId })
      .then(setData)
      .catch((err) => setError(String(err)));
  }, [documentId]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const words = data ? splitWords(data.boxes) : [];
  const wordText = (w: Word) => data!.boxes[w.piece].text.slice(w.start, w.end);

  // Mouse position in the image's own pixels.
  function point(e: React.MouseEvent): { x: number; y: number } {
    const img = imgRef.current!;
    const r = img.getBoundingClientRect();
    return { x: ((e.clientX - r.left) / r.width) * data!.width, y: ((e.clientY - r.top) / r.height) * data!.height };
  }

  function finishDrag() {
    if (!drag) return;
    const next = new Set(marked);
    words.forEach((w, i) => {
      if (overlaps(w, drag)) next.add(i);
    });
    setMarked(next);
    setDrag(null);
  }

  // Marked words, as phrases: next to each other in a piece, they're one.
  function markedPhrases(): string[] {
    const phrases: string[] = [];
    let run: Word[] = [];
    const flush = () => {
      if (run.length) phrases.push(data!.boxes[run[0].piece].text.slice(run[0].start, run[run.length - 1].end));
      run = [];
    };
    words.forEach((w, i) => {
      const prev = run[run.length - 1];
      if (!marked.has(i) || (prev && prev.piece !== w.piece)) flush();
      if (marked.has(i)) run.push(w);
    });
    flush();
    return phrases;
  }

  const pct = (v: number, total: number) => `${(v / total) * 100}%`;

  return (
    <div className="image-marker-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="image-marker" role="dialog" aria-label={filename}>
        <div className="image-marker-head">
          <strong>{filename}</strong>
          <span className="image-marker-hint">{t("redaction.image.hint")}</span>
        </div>

        {error ? (
          <div className="journal-error">{error}</div>
        ) : !data ? (
          <div className="image-marker-loading">
            <span className="spinner" /> {t("redaction.image.loading")}
          </div>
        ) : (
          <div
            className="image-marker-canvas"
            onMouseDown={(e) => {
              e.preventDefault();
              const p = point(e);
              setDrag({ x0: p.x, y0: p.y, x1: p.x, y1: p.y });
            }}
            onMouseMove={(e) => {
              if (!drag) return;
              const p = point(e);
              setDrag({ ...drag, x1: p.x, y1: p.y });
            }}
            onMouseUp={finishDrag}
            onMouseLeave={finishDrag}
          >
            <img ref={imgRef} src={data.image} alt={filename} draggable={false} />
            {words.map((w, i) => {
              const state = marked.has(i) ? "marked" : isHidden(wordText(w), hidden) ? "hidden" : null;
              if (!state) return null;
              return (
                <span
                  key={i}
                  className={`image-marker-word ${state}`}
                  style={{
                    left: pct(w.left, data.width),
                    top: pct(w.top, data.height),
                    width: pct(w.right - w.left, data.width),
                    height: pct(w.bottom - w.top, data.height),
                  }}
                />
              );
            })}
            {drag && (
              <span
                className="image-marker-drag"
                style={{
                  left: pct(Math.min(drag.x0, drag.x1), data.width),
                  top: pct(Math.min(drag.y0, drag.y1), data.height),
                  width: pct(Math.abs(drag.x1 - drag.x0), data.width),
                  height: pct(Math.abs(drag.y1 - drag.y0), data.height),
                }}
              />
            )}
          </div>
        )}

        <div className="image-marker-actions">
          {data && data.boxes.length === 0 && <span className="image-marker-hint">{t("redaction.image.noText")}</span>}
          <div className="composer-spacer" />
          <button className="btn-sm" onClick={() => setMarked(new Set())} disabled={marked.size === 0}>
            {t("redaction.image.clear")}
          </button>
          <button className="btn-sm" onClick={onClose}>
            {t("redaction.cancel")}
          </button>
          <button
            className="btn-sm primary"
            disabled={marked.size === 0}
            onClick={() => {
              onHide(markedPhrases());
              onClose();
            }}
          >
            {t("redaction.image.hide", { count: marked.size })}
          </button>
        </div>
      </div>
    </div>
  );
}
