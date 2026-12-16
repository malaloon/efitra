// Private mode: the cloud's reply still holds stand-ins ([PERSON_1]…).
// This remark plugin swaps each one for its real value inside a
// <mark class="restored">, so the reader sees exactly what Efitra put back
// (and the cloud never saw). Working on the stand-ins, not on the final
// text, marks only the swapped places, not every repeat of a common word.

export interface Restore {
  placeholder: string;
  original: string;
}

interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
  data?: Record<string, unknown>;
}

const STAND_IN = /\[[A-Z_]+_\d+\]/g;

export function restoredMarks(restore: Restore[], title: string) {
  const values = new Map(restore.map((r) => [r.placeholder, r.original]));

  function split(text: string): MdNode[] {
    const out: MdNode[] = [];
    let last = 0;
    for (const m of text.matchAll(STAND_IN)) {
      const original = values.get(m[0]);
      if (original === undefined) continue;
      if (m.index! > last) out.push({ type: "text", value: text.slice(last, m.index) });
      out.push({
        type: "restoredValue",
        data: { hName: "mark", hProperties: { className: ["restored"], title } },
        children: [{ type: "text", value: original }],
      });
      last = m.index! + m[0].length;
    }
    if (last < text.length) out.push({ type: "text", value: text.slice(last) });
    return out;
  }

  function walk(node: MdNode) {
    if (!node.children) return;
    node.children = node.children.flatMap((child) => {
      if (child.type === "text" && child.value) return split(child.value);
      // Models often write a stand-in as code (`[PERSON_1]`). Alone, it is
      // marked like any other; inside longer code, swapped as plain text
      // (a mark can't go inside code).
      if ((child.type === "inlineCode" || child.type === "code") && child.value) {
        if (child.type === "inlineCode" && values.has(child.value.trim())) return split(child.value.trim());
        return [{ ...child, value: child.value.replace(STAND_IN, (s) => values.get(s) ?? s) }];
      }
      walk(child);
      return [child];
    });
  }

  return () => (tree: MdNode) => walk(tree);
}
