import { useState } from "react";
import { currentLang, useT } from "../../i18n";

/** A filter as the backend normalized it (engine::tables::Filter). */
interface Filter {
  column: string;
  op: string;
  value: unknown;
}

interface QueryResult {
  file: string;
  sheet: string;
  query: { operation: string; filters: Filter[] };
  rows_used: number;
  column?: string;
  unit?: string | null;
  result?: number | string | null;
  group_by?: string;
  group_part?: string;
  groups?: Array<{ group: unknown; value: unknown; rows: number }>;
  values?: Array<{ value: unknown; rows: number }>;
  columns: string[];
  rows: Array<Record<string, unknown>>;
}

/** The query_table result saved with a reply, if it computed something. */
function computedResult(toolCall: string | null | undefined): QueryResult | null {
  if (!toolCall) return null;
  try {
    const parsed = JSON.parse(toolCall);
    return parsed.tool === "query_table" && parsed.success ? (parsed.data as QueryResult) : null;
  } catch {
    return null;
  }
}

function formatValue(v: unknown): string {
  if (typeof v === "number") return v.toLocaleString(currentLang(), { maximumFractionDigits: 2 });
  if (v === null || v === undefined) return "";
  return String(v);
}

/** Under an answer from a table: what Efitra computed, on which rows, with
 *  the number taken from the computation itself (never from the model's
 *  text), and the rows used behind "Show rows". */
export function ComputedBox({ toolCall }: { toolCall: string | null | undefined }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const r = computedResult(toolCall);
  if (!r) return null;

  const code = (s: string) => <code>{s}</code>;
  const op = r.query.operation;
  const col = r.column ?? "";
  const what: React.ReactNode[] = [];
  const opText: Record<string, string> = {
    sum: t("chat.computed.sum", { col: "\u0000" }),
    average: t("chat.computed.average", { col: "\u0000" }),
    min: t("chat.computed.min", { col: "\u0000" }),
    max: t("chat.computed.max", { col: "\u0000" }),
    count: t("chat.computed.count"),
    list: t("chat.computed.list"),
    distinct: t("chat.computed.distinct", { col: "\u0000" }),
  };
  // The column name goes in as code where the translation puts {col}.
  const withCode = (text: string, name: string) => {
    const [before, after] = text.split("\u0000");
    return after === undefined ? [text] : [before, code(name), after];
  };
  what.push(...withCode(opText[op] ?? op, col));
  r.query.filters.forEach((f, i) => {
    what.push(i === 0 ? t("chat.computed.where") : t("chat.computed.and"));
    what.push(code(f.column), " ");
    const v = f.value;
    switch (f.op) {
      case "year":
      case "month":
        what.push(t("chat.computed.in"), " ", formatFilterValue(v));
        break;
      case "contains":
        what.push(t("chat.computed.contains"), " ", formatFilterValue(v));
        break;
      case "empty":
        what.push(t("chat.computed.empty"));
        break;
      case "not_empty":
        what.push(t("chat.computed.notEmpty"));
        break;
      case "between": {
        const [a, b] = Array.isArray(v) ? v : [v, v];
        what.push(t("chat.computed.between", { a: formatFilterValue(a), b: formatFilterValue(b) }));
        break;
      }
      case "in":
        what.push(t("chat.computed.oneOf", { list: (Array.isArray(v) ? v : [v]).map(formatFilterValue).join(", ") }));
        break;
      default:
        what.push(f.op === "!=" ? "≠" : f.op, " ", formatFilterValue(v));
    }
  });
  if (r.group_by) {
    const key =
      r.group_part === "month" ? "chat.computed.perMonth" : r.group_part === "year" ? "chat.computed.perYear" : "chat.computed.per";
    what.push(...withCode(t(key, { col: "\u0000" }), r.group_by));
  }

  const single = r.result !== undefined && r.result !== null && !r.groups && op !== "list";
  const unit = r.unit ? ` ${r.unit}` : "";
  const file = r.sheet ? `${r.file} · ${r.sheet}` : r.file;
  // A list shows its rows at once; anything else behind "Show rows".
  const rowsOpen = open || op === "list";

  return (
    <div className="computed-box">
      <div className="computed-head">
        <span className="computed-title">{t("chat.computed.title")}</span>
        <span className="computed-file">{file}</span>
      </div>
      <div className="computed-what">{what}</div>
      {single && (
        <div className="computed-value">
          {formatValue(r.result)}
          {unit}
        </div>
      )}
      {r.groups && (
        <div className="computed-scroll">
          <table className="computed-table">
            <thead>
              <tr>
                <th>{r.group_by}</th>
                <th className="n">{t("chat.computed.value")}</th>
                <th className="n">{t("chat.computed.rowsHeader")}</th>
              </tr>
            </thead>
            <tbody>
              {r.groups.map((g, i) => (
                <tr key={i}>
                  <td>{formatValue(g.group)}</td>
                  <td className="n">{formatValue(g.value)}</td>
                  <td className="n">{g.rows}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {r.values && (
        <div className="computed-scroll">
          <table className="computed-table">
            <tbody>
              {r.values.map((v, i) => (
                <tr key={i}>
                  <td>{formatValue(v.value)}</td>
                  <td className="n">{t("chat.computed.rows", { count: v.rows })}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <div className="computed-foot">
        <span>{t("chat.computed.rows", { count: r.rows_used })}</span>
        {op !== "list" && r.rows.length > 0 && (
          <button className="computed-toggle" onClick={() => setOpen((o) => !o)}>
            {open ? t("chat.computed.hideRows") : t("chat.computed.showRows")}
          </button>
        )}
      </div>
      {rowsOpen && r.rows.length > 0 && (
        <div className="computed-scroll">
          <table className="computed-table">
            <thead>
              <tr>
                {r.columns.map((c, i) => (
                  <th key={c} className={i === 0 ? "computed-rownum" : undefined}>
                    {i === 0 ? "#" : c}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {r.rows.map((row, i) => (
                <tr key={i}>
                  {r.columns.map((c, j) => (
                    <td key={c} className={j === 0 ? "computed-rownum" : typeof row[c] === "number" ? "n" : undefined}>
                      {formatValue(row[c])}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
          {r.rows_used > r.rows.length && (
            <div className="computed-more">{t("chat.computed.firstShown", { count: r.rows.length })}</div>
          )}
        </div>
      )}
    </div>
  );
}

function formatFilterValue(v: unknown): string {
  return typeof v === "number" ? String(v) : formatValue(v);
}
