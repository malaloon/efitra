# Efitra

**A private AI assistant for your sensitive documents.**

Efitra is a desktop app for asking questions about your own files: contracts, bank statements, medical letters, payslips. It runs a language model on your computer, and when you want a stronger cloud model, it removes your personal details before anything leaves your machine.

By [Malaloon Studio](https://github.com/malaloon). Free and open source under the Apache-2.0 licence.

---

## Download

Get the latest version from the [Releases page](https://github.com/malaloon/efitra/releases/latest).

| System | File |
|---|---|
| Windows 10 and 11 (64-bit) | `Efitra_<version>_x64-setup.exe` |
| macOS on Apple Silicon (M1 or newer) | `Efitra_<version>_aarch64.dmg` |

Intel Macs and Linux aren't supported yet. Each release also lists the SHA-256 checksum of every file in `SHA256SUMS.txt`.

During setup, Efitra downloads its privacy checker (PII-Tracer) and its search model, about 1.3 GB together. You then pick a chat model that fits your computer. After that, Efitra works without the internet, unless you choose a cloud model.

### Install on Windows

1. Run `Efitra_<version>_x64-setup.exe`.
2. Efitra isn't signed with a paid Windows certificate yet, so Windows may show "Windows protected your PC". Click **More info**, then **Run anyway**.
3. Follow the installer. It shows the downloads with progress.

### Install on macOS

1. Open `Efitra_<version>_aarch64.dmg` and drag Efitra into Applications.
2. Open Efitra. Efitra isn't notarized by Apple yet, so macOS blocks it the first time.
3. Go to **System Settings > Privacy & Security**, scroll down and click **Open Anyway**. macOS asks for your Mac password to confirm. After that, Efitra opens normally.
4. When you save a cloud API key, macOS may ask for your password so Efitra can use the Keychain. Click **Always Allow** so it doesn't ask each time.

Your password goes to macOS, never to Efitra.

### Updates

Settings > About > Updates checks for a new version and installs it. You can also turn on a check at start. Every update file is signed, and Efitra refuses one whose signature doesn't match.

---

## Three privacy modes

You pick a mode per message, and the app only offers the modes you have set up.

| Mode | What happens | Needs |
|------|-------------|-------|
| **Closed** | Only the local model. Nothing leaves the computer. | A local model |
| **Private** | Personal details are swapped for stand-ins like `[PERSON_1]` on your computer. You review what will be sent, the cloud model answers, and the real details are put back locally. | A local model and a cloud key |
| **Open** | Straight to the cloud model. A selected document is shared only after you agree. | A cloud key |

### How Private mode works

1. You write a message, maybe with documents selected.
2. Efitra finds the personal details (names, addresses, amounts, IDs, health values...) with two detectors whose finds are merged, so neither can leave part of a value exposed:
   - [PII-Tracer](https://huggingface.co/perplexity-ai/PII-Tracer) (Perplexity, MIT), a small model trained only to tag personal data, in 13 languages, run in the app through ONNX Runtime.
   - Rules for what a model misses or shouldn't decide: card and IBAN checksums, phone formats, amounts in many currencies, relatives ("my sister"), ages, passwords, order and policy numbers. Partly based on Microsoft Presidio's patterns (MIT).
3. The local model reviews the result and can suggest more to hide.
4. You see every detail that will be hidden, and can change it.
5. Only the text with stand-ins goes to the cloud model.
6. The stand-ins in the answer are swapped back for the real details, on your computer.

Nothing is sent without your approval.

---

## Features

- **Documents:** PDF, Word (docx), spreadsheets (xlsx, xls, xlsm, ods, csv), HTML, text, Markdown, JSON, XML, and scans or photos (PNG, JPG, TIFF, BMP).
- **OCR for scans**, page by page: a PDF with one scanned page gets only that page read by OCR. Classical OCR (PaddleOCR models) on purpose: it can misread a character, but it can't invent a confident wrong number the way a generative model can.
- **Small documents go in whole, big ones are searched.** A document that fits in the model's room is put in the prompt in full, so nothing can be missed. A bigger one is split into passages, and the model reads it through search tools, with page numbers.
- **Exact numbers from spreadsheets:** spreadsheets and CSV files are also kept as real tables. For a question like "total spent at Carrefour in March", the model only decides what to compute; Efitra computes it over every row and shows the result in a "Computed by Efitra" box. Small models are bad at adding up dozens of numbers, so they never do it.
- **Files only for one chat:** when you add a file, keep it for every chat, or only for that chat. A chat-only file is hidden from other chats and erased with its chat, unrecoverably.
- **Hybrid search:** search by meaning sets the order, and passages with the exact terms of the question (a clause number, a policy number, a name) are sure to get a place.
- **Journal:** several journals, entries you write or draft from a chat, and the local model can search them (read only, it can never write).
- **Search** in your chats (titles and messages) and in your journals.
- **App lock:** an optional password, asked when Efitra opens and after a chosen time without use. Off by default.
- **Answers in the question's language**, English, French and Spanish interface, light and dark themes.
- **Sized for each computer:** Efitra measures how much text the model can take on your machine, uses the graphics card when it can, and shows which models suit your hardware.
- **Background analysis** with progress, pause, resume or remove.

---

## How it's built

```
┌───────────────────────── Efitra (Tauri app) ─────────────────────────┐
│                                                                      │
│  React UI  ◄──►  Rust backend                                        │
│                  ├─ chat engine and tools (documents, journal)       │
│                  ├─ redaction: PII-Tracer (ONNX Runtime) + rules     │
│                  ├─ document reading: PDFium, OCR (ONNX Runtime)     │
│                  ├─ SQLite: chats, documents, vectors, keyword index │
│                  └─ cloud client (only in Private and Open modes)    │
│                         │                                            │
│          llama.cpp servers, started by Efitra:                       │
│          one for chat, one for embeddings                            │
└──────────────────────────────────────────────────────────────────────┘
                          │ Private / Open only
                          ▼
              Claude · OpenAI · Mistral · Ollama Cloud
```

Everything runs inside the app: there is no Python and no separate service to install. The two `llama-server` processes listen on a free local port and only answer requests carrying a key made at start, so other programs on the computer can't use them. They stop with the app, even after a crash.

### Source map

| Path | What it does |
|------|-------------|
| `src-tauri/src/lib.rs` | App start and shared state |
| `src-tauri/src/commands/` | What the interface can ask the backend, one file per area (chat, documents, journal, models, data, App lock...) |
| `src-tauri/src/engine/chat.rs` | Chat engine: prompt, documents in the prompt, two-step tool calls (choose a tool, then answer from its result) |
| `src-tauri/src/engine/context.rs` | How much text the model can take on this machine, and how that room is shared |
| `src-tauri/src/engine/llama.rs` | Starts and places the llama.cpp servers (graphics card or processor) |
| `src-tauri/src/engine/models.rs` | Model list, downloads pinned to a commit and checked with SHA-256 |
| `src-tauri/src/engine/redaction.rs`, `redaction/rules.rs` | Private mode: finding, hiding and restoring personal details |
| `src-tauri/src/engine/pii_tracer.rs` | PII-Tracer through ONNX Runtime |
| `src-tauri/src/engine/parse.rs`, `pdf_text.rs`, `ocr.rs` | Reading documents, PDF text layout, OCR |
| `src-tauri/src/engine/vector.rs` | Passages, embeddings, hybrid search |
| `src-tauri/src/engine/tables/` | Spreadsheets kept as tables, and the computations on them |
| `src-tauri/src/engine/integrity.rs` | Checks the bundled programs and the models against known hashes before using them |
| `src-tauri/src/engine/app_lock.rs` | App lock: password check, and refusing every request while locked |
| `src-tauri/src/engine/remote.rs` | Cloud providers (streaming) |
| `src-tauri/src/engine/secrets.rs` | API keys in the OS credential store |
| `src-tauri/src/commands/updates.rs` | Checking for and installing signed updates |
| `src-tauri/src/modules/` | Documents and journal tools for the model |
| `src/` | React interface |
| `tools/package/` | Gathers the programs the installer carries, checks them against known hashes, and writes the third-party notices |
| `mac/` | Build settings and the update file for macOS |

### Local models

Efitra offers only Apache-2.0 models, so everything it ships is open source:

- **Chat:** Qwen 3.5 (0.8B to 27B) and Ministral 3 (3B, 8B, 14B), Q4_K_M GGUF files.
- **Search:** Qwen3 Embedding 0.6B.

You can add any other model from Hugging Face by name.

### Your data

- Everything is in one SQLite file, `efitra.db`, in Efitra's data folder. The Windows installer puts that folder next to the app (`<install folder>\data`); otherwise it's `efitra` in the system data folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS). You can move it in Settings > Your data.
- Efitra keeps the text of your files, not the files themselves.
- API keys are kept in the OS credential store (Windows Credential Manager, macOS Keychain), never in the database, and never sent to the interface. Each provider's address is fixed in the backend, so a stored key can't be sent anywhere else.
- Documents are read from memory, never through a temporary copy on disk.
- The database is encrypted when App lock is on (Settings > Privacy, also offered at first run). It's off by default, and then the database is a plain SQLite file.
- With the lock on, the database is encrypted with SQLCipher and a random 256-bit key. The key is never saved as itself: `efitra.key` holds it locked twice, with the password and with 12 recovery words (Argon2id, then XChaCha20-Poly1305). Without either, nobody can read the data, not even you.
- While locked, the app's backend refuses every request except unlocking.

The redaction engine has a regression suite of adversarial cases (real phrasing, obfuscated emails, "account ending in 8823"...) in `src-tauri/src/engine/redaction/suite.rs`. A failing case there means personal data would reach the cloud.

---

## Development

### Prerequisites

- Rust (stable) and Node.js with pnpm
- A llama.cpp build with `llama-server` (Efitra uses the Vulkan build on Windows, so it works on NVIDIA, AMD and Intel graphics cards, and on the processor alone; the Metal build on macOS)
- PDFium (`pdfium.dll` / `libpdfium.dylib`, from [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries))
- A models folder holding the GGUF files, `pii-tracer/` (`pii_tracer.onnx`, `pii_tracer.onnx.data` and `tokenizer.json`, from [malaloon/PII-Tracer-ONNX-Q8](https://huggingface.co/malaloon/PII-Tracer-ONNX-Q8)) and `ocr/` (the three PaddleOCR ONNX models and the recogniser's alphabet)
- On Windows, a full Perl (for example Strawberry Perl), because SQLCipher builds OpenSSL from source

Development builds find these through environment variables. On Windows, put them in `src-tauri/.cargo/config.toml` (not in git):

```toml
[env]
EFITRA_DEV_LLAMA_DIR = "C:/path/to/llama.cpp"
EFITRA_DEV_PDFIUM_DIR = "C:/path/to/pdfium"
EFITRA_DEV_MODELS_DIR = "C:/path/to/models"
OPENSSL_SRC_PERL = "C:/path/to/perl.exe"
```

On macOS, `source mac/env.sh` sets them from one build folder (`~/efitra-build` unless you set `EFITRA_BUILD`).

### Run

```bash
pnpm install
pnpm tauri dev
```

The first build compiles every Rust dependency and takes a few minutes.

### Tests

```bash
cd src-tauri
cargo test --lib                                         # unit tests
EFITRA_MODELS_DIR=/path/to/models cargo test --release --lib redaction::suite -- --include-ignored
                                                         # the redaction suite, with PII-Tracer
cd ..
pnpm test:ui                                             # interface logic: what Private and Open mode send (Node 22.18+)
```

### Installers

`pnpm package:win` and `pnpm package:mac` gather llama.cpp, PDFium and the OCR models next to the app (`tools/package/stage.mjs`, from the folders named in `EFITRA_STAGE_LLAMA`, `EFITRA_STAGE_PDFIUM` and `EFITRA_STAGE_OCR`; on Windows also `EFITRA_STAGE_DIRECTML` and `EFITRA_STAGE_VCRT`), check every file against `tools/package/bundle-files.json`, then build the installer.

The Windows build also signs an update file, which needs Efitra's update key. To build without it, turn that off:

```bash
pnpm stage
pnpm tauri build --bundles nsis --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

---

## Licence

Efitra is released under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).

What it is built with:

- **App:** Tauri, React, react-markdown, Vite (MIT / Apache-2.0)
- **Local AI:** llama.cpp (MIT), ONNX Runtime and the `ort` crate (MIT / Apache-2.0), Hugging Face tokenizers (Apache-2.0)
- **OCR:** PaddleOCR models (Apache-2.0), run with a Rust port of RapidOCR's pipeline (Apache-2.0)
- **Models:** Qwen 3.5, Ministral 3, Qwen3 Embedding (Apache-2.0), PII-Tracer (MIT)
- **Documents and storage:** PDFium (BSD-3 / Apache-2.0), calamine, zip, quick-xml, image, imageproc (MIT / Apache-2.0), scraper (ISC), SQLite (public domain), SQLCipher (BSD-3), OpenSSL (Apache-2.0)
- **Redaction rules:** partly ported from Microsoft Presidio (MIT)
- **App lock:** argon2 (MIT / Apache-2.0)

Every installer carries `THIRD-PARTY-NOTICES.txt` with the full licence texts. The cloud providers are optional services under their own terms, used with your own key. Provider logos are trademarks of their owners.

---

## Principles

1. Local first: nothing leaves the computer unless you send it.
2. Open source, so the privacy claims can be checked.
3. The cloud is opt-in: you see exactly what is shared and approve it.
4. A missed personal detail is a broken promise, not a minor bug.
5. Measure before choosing, and publish the measurements.
