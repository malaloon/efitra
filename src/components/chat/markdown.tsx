import { invoke } from "@tauri-apps/api/core";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { restoredMarks, type Restore } from "../../lib/restoredMarks";
import { autolink } from "../../lib/autolink";

/** Links in replies open in the browser, never inside Efitra's window
    (which would replace the app with the web page). Only https links: the
    backend refuses anything else. */
const markdownComponents: Components = {
  a: ({ href, children }) => (
    <a
      href={href}
      title={href}
      onClick={(e) => {
        e.preventDefault();
        if (href && /^https:\/\//i.test(href)) invoke("open_link", { url: href }).catch((err) => console.error("Couldn't open link:", err));
      }}
    >
      {children}
    </a>
  ),
  // A wide table scrolls sideways inside the reply instead of widening it.
  table: ({ children }) => (
    <div className="md-table-wrap">
      <table>{children}</table>
    </div>
  ),
};

interface MdNode {
  type: string;
  url?: string;
  children?: MdNode[];
}

/** GitHub-style Markdown links a bare "www." address as http://, which the
    link handler refuses (https only): open those over https, like the
    addresses autolink handles. */
function httpsForWww() {
  const walk = (node: MdNode) => {
    if (node.type === "link" && node.url?.startsWith("http://www.")) node.url = "https://" + node.url.slice(7);
    node.children?.forEach(walk);
  };
  return (tree: MdNode) => walk(tree);
}

/** A reply as Markdown, GitHub style (tables, ~~struck~~ text, task lists). With `restore` (Private mode), the details Efitra
    put back are marked, with `restoredHint` as their tooltip. */
export function ReplyMarkdown({
  text,
  restore,
  restoredHint,
}: {
  text: string;
  restore?: Restore[] | null;
  restoredHint?: string;
}) {
  // singleTilde off: "~5 to ~10 minutes" is about, not struck through
  // (~~two~~ still strikes through).
  return restore ? (
    <ReactMarkdown components={markdownComponents} remarkPlugins={[[remarkGfm, { singleTilde: false }], httpsForWww, restoredMarks(restore, restoredHint ?? ""), autolink]}>
      {text}
    </ReactMarkdown>
  ) : (
    <ReactMarkdown components={markdownComponents} remarkPlugins={[[remarkGfm, { singleTilde: false }], httpsForWww, autolink]}>
      {text}
    </ReactMarkdown>
  );
}
