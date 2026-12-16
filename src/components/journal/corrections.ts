import type { DiffOp } from "./highlights";

/** The diff folded into plain stretches and individual changes to review. */
export type Piece =
  | { kind: "same"; text: string }
  | { kind: "change"; id: number; del: string; ins: string };

export type Decision = "accept" | "reject";

/** Groups each run of deleted/inserted words into one change. */
export function groupChanges(diff: DiffOp[]): Piece[] {
  const pieces: Piece[] = [];
  let id = 0;
  for (const op of diff) {
    const last = pieces[pieces.length - 1];
    if (op.type === "same") {
      if (last?.kind === "same") last.text += op.text;
      else pieces.push({ kind: "same", text: op.text });
      continue;
    }
    let change: Piece;
    if (last?.kind === "change") {
      change = last;
    } else {
      change = { kind: "change", id: id++, del: "", ins: "" };
      pieces.push(change);
    }
    if (change.kind === "change") {
      if (op.type === "del") change.del += op.text;
      else change.ins += op.text;
    }
  }
  return pieces;
}

/** The text with only the accepted changes applied; the rest stays as written. */
export function applyDecisions(pieces: Piece[], decisions: Record<number, Decision>): string {
  return pieces
    .map((p) => (p.kind === "same" ? p.text : decisions[p.id] === "accept" ? p.ins : p.del))
    .join("");
}
