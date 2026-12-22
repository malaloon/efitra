import json, math, os, re, sys, time, urllib.request

def words_chunks(text, size, overlap):
    w = text.split()
    if len(w) <= size:
        return [" ".join(w)]
    out, start = [], 0
    while True:
        end = min(start + size, len(w))
        out.append(" ".join(w[start:end]))
        if end == len(w):
            break
        start = end - overlap
    return out


def embed(model, texts):
    out = []
    for i in range(0, len(texts), 16):
        req = urllib.request.Request("http://localhost:11434/api/embed", json.dumps({"model": model, "input": texts[i:i + 16]}).encode(), {"Content-Type": "application/json"})
        out += json.load(urllib.request.urlopen(req, timeout=600))["embeddings"]
    return out


def cos(a, b):
    d = sum(x * y for x, y in zip(a, b))
    return d / (math.sqrt(sum(x * x for x in a)) * math.sqrt(sum(y * y for y in b)))


INSTR = "Instruct: Given a question, retrieve the passage that answers it\nQuery: "
VARIANTS = [
    ("nomic-embed-text (previous default, no prefix)", "nomic-embed-text", "", ""),
    ("nomic-embed-text (search_ prefixes)", "nomic-embed-text", "search_query: ", "search_document: "),
    ("qwen3-embedding:0.6b (no instruction)", "qwen3-embedding:0.6b", "", ""),
    ("qwen3-embedding:0.6b (query instruction)", "qwen3-embedding:0.6b", INSTR, ""),
]


