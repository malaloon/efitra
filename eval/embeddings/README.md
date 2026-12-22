# Embedding model test (French and Spanish)

Why Efitra uses `qwen3-embedding:0.6b` instead of `nomic-embed-text` to turn text into vectors for search.

- `fr_es_corpus.py`: 10 short invented documents (lease, medical letter, tax notice, insurance, school letter, in French and Spanish) and the questions asked about them.
- `embed_test_core.py`: chunking (same as the app), Ollama embedding calls, cosine similarity.
- `embed_test_fres.py`: runs both models with and without query prefixes, at three chunk sizes, and prints hit@1, hit@3 and MRR per language.

This test ran in October 2026, when Efitra used Ollama for its models, so the scripts call Ollama's API. To rerun it, start Ollama and pull both models:

```
python embed_test_fres.py
```

## Result (2026-10-06)

The two models were equal on English. On French and Spanish, qwen3-embedding put the right chunk first in 93 to 100% of questions, against 39 to 68% for nomic-embed-text. Efitra's target users write in many languages, so qwen3-embedding became the default. It's Apache-2.0 and 639 MB.

The full document search is measured separately in [`../rag`](../rag).
