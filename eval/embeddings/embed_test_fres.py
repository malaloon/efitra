"""Same test as embed_test.py but on the French/Spanish corpus (fr_es_corpus.py)."""
import time
import embed_test_core as core
from fr_es_corpus import DOCS, QUERIES

LANGS = ("fr", "es", "en")
for size, overlap in ((500, 50), (80, 10), (40, 5)):
    chunks = [(d, c) for d, t in DOCS.items() for c in core.words_chunks(t, size, overlap)]
    truth = [[i for i, (_, c) in enumerate(chunks) if ans.lower() in c.lower()] for _, ans, _ in QUERIES]
    usable = [i for i, t in enumerate(truth) if t]
    print(f"\n=== chunks of {size} words (overlap {overlap}): {len(chunks)} chunks, {len(usable)}/{len(QUERIES)} queries answerable")
    print(f"{'model':42}{'lang':>5}{'hit@1':>7}{'hit@3':>7}{'MRR':>7}")
    for name, model, qp, dp in core.VARIANTS:
        cv = core.embed(model, [dp + c for _, c in chunks])
        qv = core.embed(model, [qp + q for q, _, _ in QUERIES])
        res = {l: [0, 0, 0.0, 0] for l in LANGS + ("all",)}
        for qi in usable:
            order = sorted(range(len(chunks)), key=lambda j: -core.cos(qv[qi], cv[j]))
            rank = next(r for r, j in enumerate(order, 1) if j in truth[qi])
            for l in (QUERIES[qi][2], "all"):
                res[l][0] += rank <= 1
                res[l][1] += rank <= 3
                res[l][2] += 1 / rank
                res[l][3] += 1
        for l in LANGS + ("all",):
            a, b, m, n = res[l]
            print(f"{name:42}{l:>5}{a/n:>7.0%}{b/n:>7.0%}{m/n:>7.2f}")
