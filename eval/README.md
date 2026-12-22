# Evals

How we test the parts of Efitra that have to be right, with the data and code to rerun every test. Each folder says what was measured, how, what came out and which choice it led to.

| Folder | What it measures | Led to |
|---|---|---|
| [`rag/`](rag) | Whether document search finds the page that answers a question (58 questions plus 24 held-out ones, 10 documents, EN/FR/ES) | Hybrid search: meaning sets the order, exact terms (numbers, codes, names) get a seat |
| [`embeddings/`](embeddings) | Which embedding model finds the right passage in French and Spanish | `Qwen3-Embedding-0.6B` instead of `nomic-embed-text` |

The PII-Tracer eval (does the 8-bit model Efitra ships hide the same personal details as the original, on 600 public texts) has its own repository: [malaloon/pii-tracer-q8](https://github.com/malaloon/pii-tracer-q8).

The redaction engine also has a regression suite of adversarial cases (street addresses, full dates, obfuscated emails, "account ending in 8823", ...) in [`src-tauri/src/engine/redaction/suite.rs`](../src-tauri/src/engine/redaction/suite.rs). It runs with the other Rust tests (`cargo test --lib` in `src-tauri/`). A failing case there means personal data would reach the cloud.

All documents and personal details in these folders are invented.
