<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="96" alt="">
</p>

<h1 align="center">Efitra</h1>

<p align="center">
  <strong>Your data stays yours. Forever.</strong><br>
  Efitra runs on your computer and hides your personal details before the cloud sees them.
</p>

<p align="center">
  <strong><a href="https://github.com/malaloon/efitra/releases/download/v0.1.0/Efitra_0.1.0_x64-setup.exe">Download for Windows</a></strong>
  &nbsp; · &nbsp;
  <strong><a href="https://github.com/malaloon/efitra/releases/download/v0.1.0/Efitra_0.1.0_aarch64.dmg">Download for Mac</a></strong>
  &nbsp; · &nbsp;
  <strong><a href="#install">Install guide</a></strong>
  &nbsp; · &nbsp;
  <strong><a href="https://github.com/malaloon/efitra/releases">All releases</a></strong>
</p>

<p align="center">
  <img src="docs/images/demo.gif" width="90%" alt="Private mode: Efitra finds the personal details on your computer, you review them, the cloud model only sees placeholders, and the answer comes back with the real details">
</p>

Efitra lets you chat with your private documents.

- **By default, everything stays on your computer.** A local model answers, and nothing is sent anywhere.
- **Need a stronger model?** Use **Claude**, **ChatGPT**, **Mistral** or **Ollama Cloud** with your own key. In Private mode, Efitra first swaps your names, numbers and addresses for stand-ins, and shows you exactly what will be sent.
- **The answer comes back with your real details,** put back on your computer. The cloud never sees them.

Free and open source, by [Malaloon Studio](https://github.com/malaloon). No account, no subscription.

## Install

Windows 10 and 11 (64-bit), and Macs with Apple Silicon (M1 or newer). Intel Macs and Linux aren't supported yet.

During setup, Efitra downloads its privacy checker (PII-Tracer) and its search model, about 1.3 GB together. You then pick a chat model that fits your computer. After that, Efitra works without the internet, unless you choose a cloud model.

<details>
<summary><strong>Windows: "Windows protected your PC"</strong></summary>

Efitra isn't signed with a paid Windows certificate yet, so Windows may warn you the first time. Click **More info**, then **Run anyway**, and follow the installer.
</details>

<details>
<summary><strong>Mac: "Efitra can't be opened"</strong></summary>

1. Open the `.dmg` and drag Efitra into Applications.
2. Open Efitra. It isn't notarized by Apple yet, so macOS blocks it the first time.
3. Go to **System Settings > Privacy & Security**, scroll down and click **Open Anyway**. macOS asks for your Mac password to confirm. After that, Efitra opens normally.
4. When you save a cloud API key, macOS may ask for your password so Efitra can use the Keychain. Click **Always Allow** so it doesn't ask each time.

Your password goes to macOS, never to Efitra.
</details>

<details>
<summary><strong>Updates and checksums</strong></summary>

Settings > About > Updates checks for a new version and installs it. You can also turn on a check at start. Every update file is signed, and Efitra refuses one whose signature doesn't match. Each release lists the SHA-256 checksum of every file in `SHA256SUMS.txt`.
</details>

## What you can do

- **Choose a privacy mode per message.** **Closed**: only the local model, nothing leaves the computer. **Private**: personal details are hidden before the cloud model sees the message, and you approve what is sent. **Open**: straight to the cloud model, and a document is shared only after you agree.
- **Ask about any document.** PDF, Word, spreadsheets, HTML, text, and scans or photos read with OCR. Small documents go in whole; big ones are searched, with page numbers in the answer.
- **Get exact numbers from spreadsheets.** For "total spent at Carrefour in March", the model decides what to compute and Efitra computes it over every row, so a small model never adds up numbers by itself.
- **Keep files for one chat only.** A chat-only file is hidden from other chats and erased with its chat.
- **Write a journal.** Several journals, entries you write or draft from a chat, and the local model can search them (read only).
- **Lock the app.** An optional password, and then your chats, documents and journals are encrypted. 12 recovery words get you back in if you forget it.

Efitra measures your computer and only suggests local models that run well on it (Qwen 3.5 and Ministral 3, or any GGUF model from Hugging Face). A graphics card makes answers faster but isn't required.

### How Private mode finds personal details

Two detectors whose finds are merged, so neither can leave part of a value exposed:

- [PII-Tracer](https://huggingface.co/perplexity-ai/PII-Tracer) (Perplexity, MIT), a small model trained only to tag personal data, in 13 languages, run in the app through ONNX Runtime.
- Rules for what a model misses or shouldn't decide: card and IBAN checksums, phone formats, amounts in many currencies, relatives ("my sister"), ages, passwords, order and policy numbers. Partly based on Microsoft Presidio's patterns (MIT).

Then the local model reviews the result and can suggest more to hide, and you see every detail before anything is sent. The regression suite in `src-tauri/src/engine/redaction/suite.rs` holds adversarial cases (real phrasing, obfuscated emails, "account ending in 8823"...): a failing case means personal data would reach the cloud.

**You have the last word.** Before anything is sent, Efitra shows you the text exactly as the cloud model will see it. Select any word in your message or in a document to hide it too, or drag over part of an image (a scan, a photo of a letter) to hide what's written there. Only the text read from an image is ever sent, never the image itself. Click a stand-in to let the cloud see that detail after all. Nothing goes out until you approve.

<details>
<summary><strong>Your data</strong></summary>

- Everything is in one SQLite file, `efitra.db`, in Efitra's data folder. The Windows installer puts that folder next to the app (`<install folder>\data`); otherwise it's `efitra` in the system data folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS). You can move it in Settings > Your data.
- Efitra keeps the text of your files, not the files themselves. Documents are read from memory, never through a temporary copy on disk.
- API keys are kept in the OS credential store (Windows Credential Manager, macOS Keychain), never in the database, and never sent to the interface. Each provider's address is fixed in the backend, so a stored key can't be sent anywhere else.
- With App lock on, the database is encrypted with SQLCipher and a random 256-bit key. The key is never saved as itself: `efitra.key` holds it locked twice, with the password and with 12 recovery words (Argon2id, then XChaCha20-Poly1305). Without either, nobody can read the data, not even you. While locked, the app's backend refuses every request except unlocking.
- Every bundled program and every model download is checked against a known SHA-256 hash before Efitra uses it.
</details>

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

Everything runs inside the app: no Python and no separate service to install. The two `llama-server` processes listen on a free local port and only answer requests carrying a key made at start, so other programs on the computer can't use them. They stop with the app, even after a crash.

How the search and the embedding model were chosen, with the test data, code and every run: [`eval/`](eval).

<details>
<summary><strong>Source map</strong></summary>

| Path | What it does |
|------|-------------|
| `src-tauri/src/lib.rs` | App start and shared state |
| `src-tauri/src/commands/` | What the interface can ask the backend, one file per area |
| `src-tauri/src/engine/chat.rs` | Chat engine: prompt, documents in the prompt, two-step tool calls |
| `src-tauri/src/engine/context.rs` | How much text the model can take on this machine, and how that room is shared |
| `src-tauri/src/engine/llama.rs` | Starts and places the llama.cpp servers (graphics card or processor) |
| `src-tauri/src/engine/models.rs` | Model list, downloads pinned to a commit and checked with SHA-256 |
| `src-tauri/src/engine/redaction.rs`, `redaction/rules.rs` | Private mode: finding, hiding and restoring personal details |
| `src-tauri/src/engine/pii_tracer.rs` | PII-Tracer through ONNX Runtime |
| `src-tauri/src/engine/parse.rs`, `pdf_text.rs`, `ocr.rs` | Reading documents, PDF text layout, OCR |
| `src-tauri/src/engine/vector.rs` | Passages, embeddings, hybrid search |
| `src-tauri/src/engine/rag_eval.rs` | Document search eval (see `eval/rag/`) |
| `src-tauri/src/engine/tables/` | Spreadsheets kept as tables, and the computations on them |
| `src-tauri/src/engine/integrity.rs` | Checks the bundled programs and the models against known hashes |
| `src-tauri/src/engine/app_lock.rs` | App lock: password check, and refusing every request while locked |
| `src-tauri/src/engine/remote.rs` | Cloud providers (streaming) |
| `src-tauri/src/engine/secrets.rs` | API keys in the OS credential store |
| `src-tauri/src/commands/updates.rs` | Checking for and installing signed updates |
| `src-tauri/src/modules/` | Documents and journal tools for the model |
| `src/` | React interface |
| `tools/package/` | Gathers the programs the installer carries, checks them, writes the third-party notices |
| `mac/` | Build settings and the update file for macOS |
</details>

## Build from source (for developers)

**To use Efitra, you need none of this.** The installer includes everything, and the models download during setup.

This section is for developers who want to look under the hood, change the code or build Efitra themselves. That takes a few tools and files on your computer, listed below.

<details>
<summary><strong>Prerequisites, run, tests and installers</strong></summary>

**Prerequisites**

- Rust (stable) and Node.js with pnpm
- A llama.cpp build with `llama-server` (the Vulkan build on Windows, so it works on NVIDIA, AMD and Intel graphics cards and on the processor alone; the Metal build on macOS)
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

**Run**

```bash
pnpm install
pnpm tauri dev
```

The first build compiles every Rust dependency and takes a few minutes.

**Tests**

```bash
cd src-tauri
cargo test --lib                                         # unit tests
EFITRA_MODELS_DIR=/path/to/models cargo test --release --lib redaction::suite -- --include-ignored
                                                         # the redaction suite, with PII-Tracer
cd ..
pnpm test:ui                                             # what Private and Open mode send (Node 22.18+)
```

**Installers**

`pnpm package:win` and `pnpm package:mac` gather llama.cpp, PDFium and the OCR models next to the app (`tools/package/stage.mjs`, from the folders named in `EFITRA_STAGE_LLAMA`, `EFITRA_STAGE_PDFIUM` and `EFITRA_STAGE_OCR`; on Windows also `EFITRA_STAGE_DIRECTML` and `EFITRA_STAGE_VCRT`), check every file against `tools/package/bundle-files.json`, then build the installer.

The Windows build also signs an update file, which needs Efitra's update key. To build without it:

```bash
pnpm stage
pnpm tauri build --bundles nsis --config '{"bundle":{"createUpdaterArtifacts":false}}'
```
</details>

## Contact

Made by Christophe at Malaloon Studio. Bug reports and ideas are welcome in [Issues](https://github.com/malaloon/efitra/issues); for anything else, reach me on [LinkedIn](https://www.linkedin.com/in/christophe-paulet/).

## License

Efitra is released under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).

Built with Tauri, React, llama.cpp, ONNX Runtime, PDFium, SQLite and SQLCipher, PaddleOCR models, PII-Tracer and patterns from Microsoft Presidio. Every installer carries `THIRD-PARTY-NOTICES.txt` with the full licence texts. The cloud providers are optional services under their own terms, used with your own key. Provider logos are trademarks of their owners.
