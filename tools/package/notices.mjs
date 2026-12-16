// Writes THIRD-PARTY-NOTICES.txt: the licences of everything Efitra ships,
// which open-source licences (MIT, Apache-2.0, BSD...) ask to go with the
// program. Run by stage.mjs; the installer puts the file next to efitra.exe
// and Settings > About opens it.
//
// Three parts:
//   1. Programs and models in the installer (or downloaded by it), with the
//      licence files kept in tools/package/notices/ (taken from each
//      project's own release, see notices/README.md).
//   2. Rust crates compiled into efitra.exe (from `cargo metadata`).
//   3. JavaScript packages in the app's interface (from `pnpm licenses`).
//
//   node tools/package/notices.mjs <output file>

import { execFileSync, execSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
const notices = join(here, "notices");
const out = process.argv[2];
if (!out) {
  console.error("usage: node tools/package/notices.mjs <output file>");
  process.exit(1);
}

const LINE = "=".repeat(78);
const parts = [];
const add = (s) => parts.push(s.replace(/\r\n/g, "\n").trimEnd());
const file = (name) => readFileSync(join(notices, name), "utf8");

add(`Efitra: third-party notices

Efitra is built on the open-source projects below. Each one's licence and
copyright notice is reproduced here, as those licences ask. Efitra's own
code is by Malaloon Studio.
`);

// ── 1. Programs and models ──

const bundled = [
  {
    title: "llama.cpp (runs local models: llama\\ folder)",
    source: "https://github.com/ggml-org/llama.cpp, release b11803",
    files: [
      "llama.cpp-LICENSE",
      "llama.cpp-LICENSE-httplib",
      "llama.cpp-LICENSE-jsonhpp",
      "llama.cpp-LICENSE-xxhash",
      "llama.cpp-LICENSE-LLVM-OpenMP",
    ],
    note:
      "llama.cpp also includes stb_image (public domain or MIT), miniaudio (public domain or MIT-0),\n" +
      "subprocess.h (public domain, Unlicense), and SHA-1 / SHA-256 code (public domain).",
  },
  {
    title: "PDFium (reads PDFs: pdfium\\ folder)",
    source: "https://github.com/bblanchon/pdfium-binaries, chromium/7999",
    files: readdirSync(join(notices, "pdfium"))
      .sort((a, b) => (a === "pdfium.txt" ? -1 : b === "pdfium.txt" ? 1 : a.localeCompare(b)))
      .map((f) => join("pdfium", f)),
  },
  {
    title: "ONNX Runtime 1.31.0 (runs PII-Tracer and OCR: inside efitra.exe)",
    source: "https://onnxruntime.ai, Microsoft",
    files: ["onnxruntime-LICENSE", "onnxruntime-ThirdPartyNotices.txt"],
  },
  {
    title: "DirectML 1.15.4 (graphics acceleration for ONNX Runtime: DirectML.dll)",
    source: "https://www.nuget.org/packages/Microsoft.AI.DirectML/1.15.4, Microsoft",
    files: ["DirectML-LICENSE.txt", "DirectML-ThirdPartyNotices.txt"],
  },
  {
    title: "SQLCipher and OpenSSL (encrypt the database when App lock is on: inside efitra.exe)",
    source:
      "SQLCipher by Zetetic LLC, as bundled by the libsqlite3-sys 0.32.0 crate (SQLite itself is public domain);\n" +
      "OpenSSL 3.6.3 (https://www.openssl.org), built from source by the openssl-src crate.",
    files: ["SQLCipher-LICENSE", "OpenSSL-LICENSE.txt"],
  },
  {
    title: "Microsoft Visual C++ runtime (msvcp140*.dll, vcruntime140*.dll)",
    source: "Microsoft Visual C++ 2022 Redistributable, shipped next to the programs that need it as Microsoft allows",
    files: [],
  },
  {
    title: "PaddleOCR models (read scanned documents: ocr\\ folder)",
    source:
      "Text detector ch_PP-OCRv3_det and angle classifier ch_ppocr_mobile_v2.0_cls (as packaged by RapidOCR 1.2.3),\n" +
      "Latin text recognizer latin_PP-OCRv5_mobile_rec (https://huggingface.co/PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx).\n" +
      "Efitra's OCR code follows RapidOCR's pipeline.",
    files: ["PaddleOCR-LICENSE", "RapidOCR-LICENSE"],
  },
  {
    title: "PII-Tracer (finds personal details in Private mode: pii-tracer\\ folder, downloaded by the installer)",
    source:
      "By Perplexity AI. Converted to 8-bit ONNX by Malaloon Studio: https://huggingface.co/malaloon/PII-Tracer-ONNX-Q8.\n" +
      "Built on Qwen3 (Apache License 2.0, text at the end of this file).",
    files: ["PII-Tracer-LICENSE"],
  },
  {
    title: "Qwen3 Embedding 0.6B (document search: search\\ folder, downloaded by the installer)",
    source:
      "By the Qwen team, Alibaba Cloud: https://huggingface.co/Qwen/Qwen3-Embedding-0.6B-GGUF (file Qwen3-Embedding-0.6B-Q8_0.gguf).\n" +
      "Apache License 2.0, text at the end of this file.",
    files: [],
  },
  {
    title: "Microsoft Presidio (patterns for personal details, ported into efitra.exe)",
    source: "https://github.com/microsoft/presidio, presidio-analyzer 2.2.364",
    files: ["presidio-LICENSE"],
  },
  {
    title: "BIP39 word lists (App lock recovery words)",
    source: "https://github.com/bitcoin/bips/tree/master/bip-0039 (MIT licence, text at the end of this file)",
    files: [],
  },
  {
    title: "Inter font",
    source: "https://rsms.me/inter",
    files: ["Inter-LICENSE.txt"],
  },
];

add(`${LINE}\nPART 1: PROGRAMS AND MODELS\n${LINE}`);
for (const b of bundled) {
  add(`\n${LINE}\n${b.title}\n${b.source}${b.note ? "\n" + b.note : ""}\n${LINE}`);
  for (const f of b.files) add(`\n--- ${f.replace(/^.*[\\/]/, "")} ---\n\n${file(f)}`);
}

// Same licence text in many packages (the Apache-2.0 text, mostly): given
// in full the first time, then pointed to.
const seen = new Map();
function licenceText(text, where) {
  const norm = text.replace(/\r\n/g, "\n").trim();
  const key = norm.replace(/\s+/g, " ");
  if (seen.has(key)) return `(Same text as in ${seen.get(key)} above.)`;
  seen.set(key, where);
  return norm;
}

// Standard licence texts (from SPDX and apache.org), given once at the end.
const STANDARD = [
  ["MIT", "standard-MIT.txt"],
  ["Apache-2.0", "standard-Apache-2.0.txt"],
  ["BSD-3-Clause", "standard-BSD-3-Clause.txt"],
  ["MPL-2.0", "standard-MPL-2.0.txt"],
];

const LICENCE_FILE = /^(licen[cs]e|copying|notice|copyright|unlicense)([-._].*)?$/i;
function licenceFiles(dir) {
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((n) => LICENCE_FILE.test(n) && statSync(join(dir, n)).isFile())
    .sort();
}

function section(name, version, licence, dir, extra) {
  const head = `\n${"-".repeat(78)}\n${name} ${version}: ${licence || "licence not declared"}${extra ? "\n" + extra : ""}\n${"-".repeat(78)}`;
  const files = licenceFiles(dir);
  if (!files.length) {
    const named = STANDARD.filter(([id]) => licence?.includes(id)).map(([id]) => id);
    if (!named.length) throw new Error(`${name} ${version}: no licence file and no standard text for "${licence}"`);
    return `${head}\n\nNo licence file in the package: the standard ${named.join(" / ")} text is at the end of this file.`;
  }
  return [head, ...files.map((f) => `\n[${f}]\n\n${licenceText(readFileSync(join(dir, f), "utf8"), `${name} ${version}`)}`)].join("\n");
}

// ── 2. Rust crates ──

const meta = JSON.parse(
  execFileSync(
    "cargo",
    ["metadata", "--format-version", "1", "--locked", "--filter-platform", "x86_64-pc-windows-msvc", "--manifest-path", join(root, "src-tauri", "Cargo.toml")],
    { maxBuffer: 1 << 28, encoding: "utf8" },
  ),
);
const pkgs = new Map(meta.packages.map((p) => [p.id, p]));
const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
// What ends up in efitra.exe: normal dependencies from the app down, not
// build scripts, tests or proc macros (they run while compiling).
const keep = new Set();
const todo = [meta.resolve.root];
while (todo.length) {
  const id = todo.pop();
  for (const d of nodes.get(id)?.deps ?? []) {
    if (!d.dep_kinds.some((k) => k.kind === null)) continue;
    if (keep.has(d.pkg)) continue;
    const p = pkgs.get(d.pkg);
    if (p.targets.every((t) => t.kind.includes("proc-macro"))) continue;
    keep.add(d.pkg);
    todo.push(d.pkg);
  }
}
const crates = [...keep].map((id) => pkgs.get(id)).sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));

add(`\n\n${LINE}\nPART 2: RUST CRATES COMPILED INTO EFITRA (${crates.length})\n${LINE}`);
for (const c of crates) {
  add(section(c.name, c.version, c.license ?? (c.license_file ? "see licence file" : ""), dirname(c.manifest_path), c.authors?.length ? `Authors: ${c.authors.join(", ")}` : ""));
}

// ── 3. JavaScript packages ──

const npm = JSON.parse(execSync("pnpm licenses list --prod --json", { cwd: root, encoding: "utf8", maxBuffer: 1 << 26 }));
const js = Object.values(npm)
  .flat()
  .flatMap((p) => p.versions.map((v, i) => ({ ...p, version: v, path: p.paths[i] ?? p.paths[0] })))
  .sort((a, b) => a.name.localeCompare(b.name));

add(`\n\n${LINE}\nPART 3: JAVASCRIPT PACKAGES IN EFITRA'S INTERFACE (${js.length})\n${LINE}`);
for (const p of js) add(section(p.name, p.version, p.license, p.path, p.author ? `Author: ${p.author}` : ""));

// ── Standard texts, for packages that declare a licence without a file ──

add(`\n\n${LINE}\nSTANDARD LICENCE TEXTS\n${LINE}`);
const mpl = [...new Set(crates.filter((c) => c.license?.includes("MPL")).map((c) => c.name))];
if (mpl.length)
  add(
    `\nMPL-2.0 crates (${mpl.join(", ")}) are used unchanged; their source code is available\n` +
      `from crates.io: ${mpl.map((n) => `https://crates.io/crates/${n}`).join(" ")}`,
  );
for (const [id, f] of STANDARD) add(`\n--- ${id} ---\n\n${file(f)}`);

writeFileSync(out, parts.join("\n") + "\n", "utf8");
console.log(`notices: ${crates.length} Rust crates, ${js.length} JavaScript packages -> ${out}`);
