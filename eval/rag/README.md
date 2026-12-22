# Document search (RAG) eval

Measures how often Efitra's document search puts the page that answers a question at the top. It runs the app's own search code (`VectorStore::search` in `src-tauri/src/engine/vector.rs`), not a copy of it. A change to the search should only ship if it raises these numbers without making search noticeably slower.

## What's in here

- `corpus/`: 10 invented documents, 25 pages in total, in English, French and Spanish. All names, numbers and identifiers are made up. Pages are separated by a `<<<PAGE>>>` line, the way a PDF arrives in the app one page at a time.
- `queries.json`: 58 questions. Each one lists the page or pages that answer it.
- `queries_holdout.json`: 24 more questions, written after the search was tuned on `queries.json` and run only to check that tuning (see Results).
- `results/`: one JSON file per run, with the summary and every query's top 5 results.

The documents were picked to look alike, because that is where search goes wrong: three contracts for a home (an English lease, a Spanish lease, a home insurance policy), two bank statements, two medical letters and two pay documents. Every question searches all 10 documents at once, which is harder than in the app, where a chat only searches its selected documents.

## Question types

- `semantic` (30): asked in different words than the document uses. "Am I allowed to have a dog?" against a clause about pets.
- `exact` (22): the answer depends on an exact token: a clause number, a policy or check number, a form box code, a name. "What does clause 4.3 say?"
- `cross` (6): question in one language, document in another. "Which inhaler should she use during an asthma attack?" against a French letter.

When a question can fairly be answered by two documents ("how long does the landlord have to return my deposit" fits both leases), both pages count as correct.

## Metrics

- **hit@1**: the right page is the first result. This matters most: small local models lean heavily on the first passage.
- **hit@3, hit@5**: the right page is in the top 3 or top 5. The app gives the model 5 to 8 passages.
- **MRR**: mean reciprocal rank (1 for first place, 0.5 for second, and so on, 0 if missing from the top 5).
- **median search time**: per question, including turning the question into a vector.

## How to run

Needs the embedding model (`Qwen3-Embedding-0.6B-Q8_0.gguf`) in Efitra's models folder and llama.cpp, found the same way as in the app (see "Build from source" in the [main README](../../README.md)). Efitra starts the embedding server itself. A release test build doesn't read the development folders from `.cargo/config.toml`, so name them: `EFITRA_MODELS_DIR` (the folder holding the `.gguf` file) and `EFITRA_LLAMA_DIR` (the folder holding `llama-server`). From `src-tauri/`:

```
EFITRA_MODELS_DIR=/path/to/models EFITRA_LLAMA_DIR=/path/to/llama RAG_EVAL_LABEL=my-change cargo test --release --lib rag_eval -- --ignored --nocapture
```

It prints the table and writes `eval/rag/results/my-change.json`. Add `RAG_EVAL_QUERIES=queries_holdout.json` to run the held-out questions.

## Results

Measured on the development machine (desktop with a GTX 1070) in October 2026, when Efitra still ran its models through Ollama. Efitra now uses llama.cpp with the same embedding model; on a check of 2026-11-08 the vectors matched (cosine similarity at least 0.9995), so these results still hold. Every run is in `results/`, numbered in the order it was made.

| Run | Questions | hit@1 | hit@3 | hit@5 | MRR |
|---|---|---|---|---|---|
| 1. Vector only (before) | main, 58 | 74% | 90% | 93% | 0.81 |
| 2-4. Rank fusion (RRF), k = 60, 20, 5 | main | 72-74% | 98% | 100% | 0.84-0.85 |
| 5-8. RRF, specific terms and ordinary words weighted apart | main | 86-88% | 97-100% | 100% | 0.92-0.93 |
| **9. Meaning first, keyword seats (chosen)** | main | 74% | 93% | **100%** | 0.83 |
| 1. Vector only (before) | held-out, 24 | 83% | 92% | 96% | 0.88 |
| 2. RRF, specific 1 + words 0.5 (best of runs 5-8) | held-out | 67% | 92% | 100% | 0.80 |
| **3. Meaning first, keyword seats (chosen)** | held-out | **88%** | **96%** | **100%** | **0.92** |

Median search time stays around 100 ms per question, including turning the question into a vector.

**Rerun on the public code (2026-12-22),** llama.cpp b11803 (Vulkan), same machine: main questions 74% / 93% / 100%, MRR 0.83, the same as run 9. Held-out questions 92% / 96% / 100%, MRR 0.95, one question better than run 3: two near-tied pages swapped places ("Was a thyroid problem found?" now puts the English discharge summary first). Small differences between llama.cpp builds and graphics back ends can flip near ties like this one, so expect a point or two of noise on the held-out set. Results: `2026-12-22-main-public-repo.json`, `2026-12-22-holdout-public-repo.json`.

### What we learned

**1. Search by meaning alone misses exact tokens.** Before any change, semantic questions found the right page within the top 3 97% of the time, but questions hinging on an exact token were first only 59% of the time, and four of them ("What does clause 4.3 say?", "What is the employer's EIN?", "¿Quién paga el IBI?", "What did Marcus Lee send me?") were not in the top 5 at all. The model can't answer from a page it is never given. An embedding captures what a passage is about, not that it contains the string "4.3".

**2. Plain rank fusion fixes coverage but not order.** Adding a keyword ranking (BM25, SQLite FTS5) and merging both lists with reciprocal rank fusion put every answer in the top 5, but first place didn't move: a page ranked first by keywords alone loses to pages ranked fairly well by both lists. It also hurt cross-language questions: "monthly rent for the Valencia apartment" ranked the English lease first, because it shares "monthly rent apartment" with the question. Changing the fusion constant made no difference.

**3. A tuned fusion looked great and did not hold up.** Splitting the keyword side into specific terms (numbers, codes, acronyms, capitalized names) and ordinary words, with their own weights, reached 88% first place on the 58 questions. That design came from studying the misses on those same questions, so we wrote 24 new ones and ran them once. On those, it dropped to 67% first place, below plain vector search (83%). Keywords make poor judges of order: "after the 5th" matched "ATM, 5th & Main" on a bank statement, and a policy number pulled up the cover page where the number is printed instead of the page with the answer.

**4. What we chose: meaning sets the order, exact terms get a seat.** Results keep the order of the search by meaning. If a passage holding a specific term from the question was left out, it takes one of the last places (at most 2). When no passage clears the similarity floor, or the embedding model isn't available, keyword matches fill the list. That last part fixed "¿Cuántos días de vacaciones me quedan?", for which the old search returned nothing. On both question sets every answer is now in the top 5, and first place is equal or better than before.

Getting first place right more often would be a job for a reranker, a small model that reads the question and each candidate passage together. We decided against it: it would add a model and slow every search, for a gain the numbers above don't call for.

### Limits of this eval

- 25 pages is small. With 5 results out of 25, the top 5 covers a fifth of everything, so hit@5 is easy. A bigger corpus is needed to separate good from very good.
- The held-out set has now been used, so later changes need fresh questions to be checked the same way.
- One person wrote the documents and the questions. Real users phrase things differently.

### Changes to the question set

- 2026-10-29: q15 ("How much did my employer pay me in September?") now also accepts page 1 of the payslip, which shows the gross pay. The first label only accepted the net pay on page 2. Every run above uses the corrected label.

## Large library

The questions above search 25 pages, which says nothing about speed on a real library. Both outside code reviews (2026-11-25 and 2026-11-27) pointed out that every search read every passage of every document, text and vector, even when the chat had one small file selected, while the rest of the app waited.

Since 2026-11-30 the search reads only the documents in scope, takes their vectors first, and fetches the text of the passages it picks last. Keyword matches are capped at 200, and the whole search runs on a background thread. On the questions above the results are identical to before (run `group3-before` and `group3-after`: hit@1 74%, MRR 0.83).

`large_library_search_time` in `src-tauri/src/engine/vector.rs` builds a library of 40 documents and 20,000 passages of about 1,000 characters, with 1,024-number vectors like Qwen3-Embedding-0.6B's. The question's vector is given, so the time is the search alone. Best of 3, on the development machine, unencrypted database:

| Search | Time |
|---|---|
| Before: read and score every passage | 273 ms |
| Now: whole library (no document selected) | 184 ms |
| Now: one large selected document (513 passages) | 26 ms |
| Now: one small selected document (10 passages) | 49 ms |

The small document takes longer than the large one because the test question's word ("rent") is in every passage, so the keyword search still ranks all 20,000 before keeping the ones in scope. With the App lock on, every page read is also decrypted, so reading less saves even more there.

Run it with `cargo test --release --lib large_library_search_time -- --ignored --nocapture` from `src-tauri/`.
