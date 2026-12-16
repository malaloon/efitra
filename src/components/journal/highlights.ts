export interface Highlight {
  start: number;
  end: number;
  color: string;
}

// Stored by name, not value, so the palette can change with the theme.
export const HIGHLIGHT_COLORS: Record<string, string> = {
  yellow: "rgba(250, 204, 21, 0.35)",
  green: "rgba(74, 222, 128, 0.3)",
  purple: "rgba(167, 139, 250, 0.4)",
  pink: "rgba(248, 113, 113, 0.35)",
  blue: "rgba(96, 165, 250, 0.35)",
};

/** Colors `color` over [start, end), replacing whatever was there. */
export function applyHighlight(hl: Highlight[], start: number, end: number, color: string): Highlight[] {
  return [...clearRange(hl, start, end), { start, end, color }].sort((a, b) => a.start - b.start);
}

/** Removes highlighting from [start, end), trimming ranges that stick out. */
export function clearRange(hl: Highlight[], start: number, end: number): Highlight[] {
  const out: Highlight[] = [];
  for (const h of hl) {
    if (h.end <= start || h.start >= end) {
      out.push(h);
      continue;
    }
    if (h.start < start) out.push({ ...h, end: start });
    if (h.end > end) out.push({ ...h, start: end });
  }
  return out;
}

export type DiffOp = { type: "same" | "del" | "ins"; text: string };

function tokenize(s: string): string[] {
  return s.match(/\s+|[\p{L}\p{N}']+|[^\s\p{L}\p{N}']/gu) ?? [];
}

/** Word-level diff (LCS). Falls back to "all replaced" for huge inputs. */
export function diffWords(a: string, b: string): DiffOp[] {
  const x = tokenize(a);
  const y = tokenize(b);
  let pre = 0;
  while (pre < x.length && pre < y.length && x[pre] === y[pre]) pre++;
  let suf = 0;
  while (suf < x.length - pre && suf < y.length - pre && x[x.length - 1 - suf] === y[y.length - 1 - suf]) suf++;
  const xm = x.slice(pre, x.length - suf);
  const ym = y.slice(pre, y.length - suf);

  const ops: DiffOp[] = x.slice(0, pre).map((text) => ({ type: "same", text }));
  if (xm.length * ym.length > 4_000_000) {
    ops.push(...xm.map((text) => ({ type: "del" as const, text })));
    ops.push(...ym.map((text) => ({ type: "ins" as const, text })));
  } else {
    const n = xm.length;
    const m = ym.length;
    const dp: Uint32Array[] = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1));
    for (let i = n - 1; i >= 0; i--)
      for (let j = m - 1; j >= 0; j--)
        dp[i][j] = xm[i] === ym[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    let i = 0;
    let j = 0;
    while (i < n || j < m) {
      if (i < n && j < m && xm[i] === ym[j]) {
        ops.push({ type: "same", text: xm[i++] });
        j++;
      } else if (j < m && (i === n || dp[i][j + 1] > dp[i + 1][j])) {
        ops.push({ type: "ins", text: ym[j++] });
      } else {
        ops.push({ type: "del", text: xm[i++] });
      }
    }
  }
  ops.push(...x.slice(x.length - suf).map((text) => ({ type: "same" as const, text })));
  return ops;
}

// "change" = a run of deleted and/or inserted words, treated as one replacement.
type Seg = { type: "same" | "change"; o0: number; o1: number; n0: number; n1: number };

/**
 * Moves highlights so they stay on the same words after the text changes —
 * whether from typing or from an accepted correction. Highlights whose text
 * was deleted disappear.
 */
export function remapHighlights(oldText: string, newText: string, hl: Highlight[]): Highlight[] {
  if (hl.length === 0 || oldText === newText) return hl;

  // Exact common prefix/suffix first (typing only touches the middle), then
  // a word diff for whatever changed in between.
  let pre = 0;
  const max = Math.min(oldText.length, newText.length);
  while (pre < max && oldText[pre] === newText[pre]) pre++;
  let suf = 0;
  while (suf < max - pre && oldText[oldText.length - 1 - suf] === newText[newText.length - 1 - suf]) suf++;

  const segs: Seg[] = [{ type: "same", o0: 0, o1: pre, n0: 0, n1: pre }];
  let o = pre;
  let n = pre;
  for (const op of diffWords(oldText.slice(pre, oldText.length - suf), newText.slice(pre, newText.length - suf))) {
    const len = op.text.length;
    const oLen = op.type === "ins" ? 0 : len;
    const nLen = op.type === "del" ? 0 : len;
    const last = segs[segs.length - 1];
    if (op.type !== "same" && last.type === "change") {
      last.o1 += oLen;
      last.n1 += nLen;
    } else {
      segs.push({ type: op.type === "same" ? "same" : "change", o0: o, o1: o + oLen, n0: n, n1: n + nLen });
    }
    o += oLen;
    n += nLen;
  }
  segs.push({ type: "same", o0: o, o1: o + suf, n0: n, n1: n + suf });

  // Pure insertions: a start sitting right there moves after the new text
  // and an end stays before it, so typing next to a highlight doesn't
  // extend it. Replacements: a highlight touching the replaced words keeps
  // covering their replacement.
  function map(p: number, bias: "start" | "end"): number {
    let result = -1;
    for (const s of segs) {
      if (p < s.o0 || p > s.o1) continue;
      let v: number;
      if (s.type === "same") v = s.n0 + (p - s.o0);
      else if (s.o0 === s.o1) v = bias === "start" ? s.n1 : s.n0;
      else if (bias === "start") v = p === s.o1 ? s.n1 : s.n0;
      else v = p === s.o0 ? s.n0 : s.n1;
      if (bias === "end") return v;
      result = v;
    }
    return result < 0 ? Math.min(p, newText.length) : result;
  }

  return hl
    .map((h) => ({ ...h, start: map(h.start, "start"), end: map(h.end, "end") }))
    .filter((h) => h.end > h.start);
}
