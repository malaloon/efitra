// Gathers the files the installer carries next to Efitra's executable into
// src-tauri/bundled/ (llama/, pdfium/, ocr/), and checks each one against
// bundle-files.json, so a build always ships exactly the files we tested.
//
//   node tools/package/stage.mjs           copy + check
//   node tools/package/stage.mjs --write   copy + rewrite bundle-files.json
//                                          (after upgrading one of them)
//
// Where the files come from, on this machine (set in the environment):
//   EFITRA_STAGE_LLAMA   llama.cpp release folder (Windows: the Vulkan build;
//                        macOS: the macos-arm64 build)
//   EFITRA_STAGE_PDFIUM  folder holding pdfium.dll / libpdfium.dylib
//   EFITRA_STAGE_OCR     folder holding the OCR models
//   Windows only:
//   EFITRA_STAGE_DIRECTML  folder holding the DirectML.dll ort downloaded
//   EFITRA_STAGE_VCRT      Visual Studio's Microsoft.VC143.CRT (x64) folder

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");
// Another platform's files are only listed, never staged for this build.
const out = process.argv.includes("--platform") ? join(tmpdir(), "efitra-stage-other") : join(root, "src-tauri", "bundled");
const manifestPath = join(here, "bundle-files.json");
const write = process.argv.includes("--write");
// `--platform macos` with --write records another platform's files (the
// Mac list, from the downloads on the PC); a build always stages its own.
const asked = process.argv.includes("--platform") ? process.argv[process.argv.indexOf("--platform") + 1] : null;
const platform = asked ?? (process.platform === "win32" ? "windows" : process.platform === "darwin" ? "macos" : "linux");
if (asked && !write) {
  console.error("--platform is only for --write");
  process.exit(1);
}

// Only what Efitra runs: llama-server and the libraries it loads, not the
// other llama.cpp tools.
const llamaWanted = (name) =>
  /^llama-server(\.exe)?$/.test(name) ||
  /^llama-server-impl\.(dll|dylib|so)$/.test(name) ||
  /^(lib)?(llama|llama-common|mtmd|ggml.*|omp)\.(dll|dylib|so)$/.test(name) ||
  /^LICENSE/.test(name);

// macOS (the macos-arm64 release, Metal built in): llama-server loads its
// libraries as @rpath/lib<name>.0.dylib, links to the real
// lib<name>.0.27.0.dylib. Links don't survive everywhere (a Windows
// unpack, Tauri's copy), so each real file is staged under the name that is
// loaded (`stagedName`) and the links are skipped. Only what llama-server
// loads, not the other tools' libraries.
const macLlamaWanted = (name) =>
  name === "llama-server" ||
  name === "libllama-server-impl.dylib" ||
  /^lib(llama|llama-common|mtmd|ggml|ggml-base|ggml-blas|ggml-cpu|ggml-metal|ggml-rpc)\.0\.dylib$/.test(name) ||
  /^LICENSE/.test(name);
const stagedName = (name) => (platform === "macos" ? name.replace(/^(lib[\w-]+)\.(\d+)\.\d+\.\d+\.dylib$/, "$1.$2.dylib") : name);

// Windows: Microsoft's C++ runtime, shipped next to each program that needs
// it (Efitra, llama-server) since a fresh Windows may not have it, and
// installing it system-wide would need admin rights. Microsoft allows this
// ("app-local" deployment of the Visual C++ redistributable files).
const vcrtWanted = (n) => /^(msvcp140|msvcp140_1|vcruntime140|vcruntime140_1)\.dll$/i.test(n);

const parts = [
  // ONNX Runtime (PII-Tracer, OCR) needs a newer DirectML than Windows 10 has.
  { dir: "root", env: "EFITRA_STAGE_DIRECTML", only: "windows", wanted: (n) => n === "DirectML.dll" },
  { dir: "root", env: "EFITRA_STAGE_VCRT", only: "windows", wanted: vcrtWanted },
  { dir: "llama", env: "EFITRA_STAGE_VCRT", only: "windows", wanted: vcrtWanted },
  { dir: "llama", env: "EFITRA_STAGE_LLAMA", wanted: platform === "macos" ? macLlamaWanted : llamaWanted },
  { dir: "pdfium", env: "EFITRA_STAGE_PDFIUM", wanted: (n) => /^(lib)?pdfium\.(dll|dylib|so)$/.test(n) },
  {
    dir: "ocr",
    env: "EFITRA_STAGE_OCR",
    wanted: (n) =>
      ["ch_PP-OCRv3_det_infer.onnx", "ch_ppocr_mobile_v2.0_cls_infer.onnx", "latin_PP-OCRv5_mobile_rec.onnx", "latin_PP-OCRv5_mobile_rec.txt"].includes(n),
  },
];

const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

const manifest = existsSync(manifestPath) ? JSON.parse(readFileSync(manifestPath, "utf8")) : {};
const expected = manifest[platform] ?? {};
const found = {};
let problems = 0;

rmSync(out, { recursive: true, force: true });
for (const part of parts) {
  if (part.only && part.only !== platform) continue;
  const src = process.env[part.env];
  if (!src || !existsSync(src)) {
    console.error(`${part.env} is not set to an existing folder`);
    process.exit(1);
  }
  mkdirSync(join(out, part.dir), { recursive: true });
  const real = readdirSync(src).filter((n) => !lstatSync(join(src, n)).isSymbolicLink());
  for (const file of real.filter((n) => part.wanted(stagedName(n))).sort()) {
    const name = stagedName(file);
    const key = `${part.dir}/${name}`;
    const hash = sha256(join(src, file));
    found[key] = hash;
    if (!write && expected[key] !== hash) {
      console.error(expected[key] ? `changed: ${key}` : `not in bundle-files.json: ${key}`);
      problems++;
    }
    copyFileSync(join(src, file), join(out, part.dir, name));
  }
}
for (const key of Object.keys(expected)) {
  if (!write && !(key in found)) {
    console.error(`missing: ${key}`);
    problems++;
  }
}

if (write) {
  manifest[platform] = found;
  writeFileSync(manifestPath, JSON.stringify(manifest, null, 2) + "\n");
  console.log(`bundle-files.json: ${Object.keys(found).length} files for ${platform}`);
} else if (problems) {
  console.error(`${problems} problem(s): not staged. Check the files, or rerun with --write after a deliberate upgrade.`);
  rmSync(out, { recursive: true, force: true });
  process.exit(1);
} else {
  console.log(`Staged ${Object.keys(found).length} files in src-tauri/bundled, all checked.`);
}

// The licences of everything above and of the code in efitra.exe.
mkdirSync(join(out, "root"), { recursive: true });
execFileSync(process.execPath, [join(here, "notices.mjs"), join(out, "root", "THIRD-PARTY-NOTICES.txt")], { stdio: "inherit" });
