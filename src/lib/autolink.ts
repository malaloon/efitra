// Local models often write a bare address ("https://www.wikipedia.org" or
// "www.wikipedia.org") instead of a markdown link, which then shows as plain
// text. This remark plugin turns those into links. Text already inside a
// link or code is left alone. "www." addresses get https:// in front.

interface MdNode {
  type: string;
  value?: string;
  url?: string;
  children?: MdNode[];
}

const BARE_URL = /\b(?:https:\/\/|www\.)[^\s<>"'`]+/gi;
// Punctuation that usually ends the sentence, not the address.
const TRAILING = /[.,;:!?)\]}*_]+$/;

function split(text: string): MdNode[] {
  const out: MdNode[] = [];
  let last = 0;
  for (const m of text.matchAll(BARE_URL)) {
    let shown = m[0];
    const trail = shown.match(TRAILING);
    if (trail) {
      // Keep a closing ")" when the address itself has an opening "(",
      // as in en.wikipedia.org/wiki/Foo_(bar).
      let cut = trail[0];
      if (cut.startsWith(")") && shown.includes("(")) cut = cut.slice(1);
      shown = shown.slice(0, shown.length - cut.length);
    }
    if (!/\.[a-z]{2,}/i.test(shown)) continue;
    if (m.index! > last) out.push({ type: "text", value: text.slice(last, m.index) });
    const url = /^https:\/\//i.test(shown) ? shown : `https://${shown}`;
    out.push({ type: "link", url, children: [{ type: "text", value: shown }] });
    last = m.index! + shown.length;
  }
  if (last === 0) return [{ type: "text", value: text }];
  if (last < text.length) out.push({ type: "text", value: text.slice(last) });
  return out;
}

function walk(node: MdNode) {
  if (!node.children || node.type === "link" || node.type === "linkReference") return;
  node.children = node.children.flatMap((child) => {
    if (child.type === "text" && child.value) return split(child.value);
    walk(child);
    return [child];
  });
}

export function autolink() {
  return (tree: MdNode) => walk(tree);
}
