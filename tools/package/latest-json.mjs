// Writes latest.json, the file installed copies of Efitra read to learn
// about a new version (tauri.conf.json, plugins.updater.endpoints). It is
// uploaded to the GitHub release together with the update files.
//
//   node tools/package/latest-json.mjs --notes "What's new" \
//     [--windows <path to Efitra_x.y.z_x64-setup.exe>] \
//     [--mac <path to Efitra.app.tar.gz>] \
//     [--base-url <where the files will be downloaded from>] \
//     [--out <folder>]
//
// Each update file needs its signature next to it (<file>.sig), made by
// `tauri build` when TAURI_SIGNING_PRIVATE_KEY is set, or by
// `pnpm tauri signer sign` for a file built elsewhere (the Mac build).
// --base-url defaults to the release of this version on GitHub. Give only
// the platforms you have: a missing one keeps its entry from an existing
// latest.json in --out (so Windows and Mac can be added one at a time).

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..", "..");

function arg(name) {
  const i = process.argv.indexOf(`--${name}`);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

// --version: only when the build was given another version (a test build).
const version = arg("version") ?? JSON.parse(readFileSync(join(root, "src-tauri", "tauri.conf.json"), "utf8")).version;
const baseUrl = (arg("base-url") ?? `https://github.com/malaloon/efitra/releases/download/v${version}`).replace(/\/$/, "");
const outDir = arg("out") ?? ".";
const outPath = join(outDir, "latest.json");

const previous = existsSync(outPath) ? JSON.parse(readFileSync(outPath, "utf8")) : null;
const platforms = previous?.version === version ? { ...previous.platforms } : {};

function add(platform, file) {
  if (!file) return;
  const sigPath = `${file}.sig`;
  if (!existsSync(sigPath)) {
    console.error(`No signature next to ${file} (expected ${sigPath}).`);
    process.exit(1);
  }
  // GitHub replaces spaces in uploaded file names with dots.
  const name = basename(file).replace(/ /g, ".");
  platforms[platform] = {
    signature: readFileSync(sigPath, "utf8").trim(),
    url: `${baseUrl}/${encodeURIComponent(name)}`,
  };
}

add("windows-x86_64", arg("windows"));
add("darwin-aarch64", arg("mac"));

if (Object.keys(platforms).length === 0) {
  console.error("Give --windows and/or --mac.");
  process.exit(1);
}

const latest = {
  version,
  notes: arg("notes") ?? previous?.notes ?? "",
  pub_date: new Date().toISOString(),
  platforms,
};
writeFileSync(outPath, JSON.stringify(latest, null, 2) + "\n");
console.log(`Wrote ${outPath}: version ${version}, ${Object.keys(platforms).join(", ")}`);
