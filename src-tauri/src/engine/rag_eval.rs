//! Retrieval eval for document search, see eval/rag/README.md. Needs llama.cpp
//! with the embedding model, so it's ignored by default. From src-tauri:
//!
//!   cargo test --release --lib rag_eval -- --ignored --nocapture
//!
//! Imports every document in eval/rag/corpus (pages split on <<<PAGE>>>)
//! into an in-memory store, runs eval/rag/queries.json through the app's
//! own `VectorStore::search` (or RAG_EVAL_QUERIES, e.g.
//! queries_holdout.json), prints a summary and writes per-query results
//! to eval/rag/results/<RAG_EVAL_LABEL>.json.

use super::db::Database;
use super::vector::VectorStore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

// Same number of passages the search_documents tool asks for.
const K: usize = 5;
const PAGE_BREAK: &str = "<<<PAGE>>>";

#[derive(Deserialize)]
struct Query {
    id: String,
    lang: String,
    category: String,
    query: String,
    answers: Vec<Page>,
}

#[derive(Deserialize, Serialize, Clone, PartialEq)]
struct Page {
    doc: String,
    page: usize,
}

#[derive(Serialize)]
struct Hit {
    doc: String,
    page: Option<usize>,
    score: f32,
}

#[derive(Serialize)]
struct QueryResult {
    id: String,
    lang: String,
    category: String,
    query: String,
    /// 1-based position of the first correct passage, None if not in the top K.
    rank: Option<usize>,
    ms: u128,
    hits: Vec<Hit>,
}

#[derive(Serialize, Default)]
struct Score {
    n: usize,
    hit_at_1: f32,
    hit_at_3: f32,
    hit_at_5: f32,
    mrr: f32,
}

fn score(results: &[&QueryResult]) -> Score {
    let n = results.len();
    if n == 0 {
        return Score::default();
    }
    let within = |k: usize| results.iter().filter(|r| r.rank.map_or(false, |p| p <= k)).count() as f32 / n as f32;
    Score {
        n,
        hit_at_1: within(1),
        hit_at_3: within(3),
        hit_at_5: within(5),
        mrr: results.iter().map(|r| r.rank.map_or(0.0, |p| 1.0 / p as f32)).sum::<f32>() / n as f32,
    }
}

fn eval_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("eval").join("rag")
}

#[tokio::test]
#[ignore]
async fn rag_eval() {
    let dir = eval_dir();
    let label = std::env::var("RAG_EVAL_LABEL").unwrap_or_else(|_| "latest".to_string());
    // queries_holdout.json holds questions written after the search was
    // tuned on queries.json, to check the tuning didn't just fit them.
    let queries_file = std::env::var("RAG_EVAL_QUERIES").unwrap_or_else(|_| "queries.json".to_string());

    let store = VectorStore::new(Database::in_memory());
    store.init_tables().unwrap();

    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("corpus"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().map_or(false, |x| x == "md"))
        .collect();
    files.sort();
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        let pages: Vec<String> = text.split(PAGE_BREAK).map(|p| p.trim().to_string()).collect();
        let name = path.file_name().unwrap().to_string_lossy();
        store
            .add_document(&name, "", &pages.join("\n\n"), Some(pages.len()), Some(&pages), None)
            .unwrap();
    }
    let started = Instant::now();
    let embedded = store
        .fill_missing_embeddings()
        .await
        .expect("embedding failed: are the llama.cpp runtime and the embedding model installed?");
    println!("{} documents, {} chunks embedded in {:.1}s", files.len(), embedded, started.elapsed().as_secs_f32());

    let queries: Vec<Query> =
        serde_json::from_str(&std::fs::read_to_string(dir.join(&queries_file)).unwrap()).unwrap();
    let mut results = Vec::new();
    for q in queries {
        let started = Instant::now();
        let found = store.search(&q.query, K, None).await.unwrap();
        let ms = started.elapsed().as_millis();
        let hits: Vec<Hit> = found
            .into_iter()
            .map(|c| Hit { doc: c.filename, page: c.page_number, score: c.score })
            .collect();
        let rank = hits
            .iter()
            .position(|h| q.answers.iter().any(|a| a.doc == h.doc && Some(a.page) == h.page))
            .map(|i| i + 1);
        results.push(QueryResult { id: q.id, lang: q.lang, category: q.category, query: q.query, rank, ms, hits });
    }

    // Summary: overall, then per category and per query language.
    let mut groups: BTreeMap<String, Score> = BTreeMap::new();
    groups.insert("all".into(), score(&results.iter().collect::<Vec<_>>()));
    for key in ["category", "lang"] {
        let mut values: Vec<&str> =
            results.iter().map(|r| if key == "category" { r.category.as_str() } else { r.lang.as_str() }).collect();
        values.sort();
        values.dedup();
        for v in values {
            let subset: Vec<&QueryResult> = results
                .iter()
                .filter(|r| (if key == "category" { &r.category } else { &r.lang }) == v)
                .collect();
            groups.insert(format!("{}={}", key, v), score(&subset));
        }
    }
    let mut ms: Vec<u128> = results.iter().map(|r| r.ms).collect();
    ms.sort();
    let median_ms = ms[ms.len() / 2];

    println!("\n{:<20}{:>5}{:>8}{:>8}{:>8}{:>7}", "group", "n", "hit@1", "hit@3", "hit@5", "MRR");
    for (name, s) in &groups {
        println!(
            "{:<20}{:>5}{:>7.0}%{:>7.0}%{:>7.0}%{:>7.2}",
            name, s.n, s.hit_at_1 * 100.0, s.hit_at_3 * 100.0, s.hit_at_5 * 100.0, s.mrr
        );
    }
    println!("median search time: {} ms (includes embedding the query)", median_ms);

    println!("\nnot first:");
    for r in results.iter().filter(|r| r.rank != Some(1)) {
        let top = r.hits.first().map_or("nothing".to_string(), |h| format!("{} p{:?} ({:.2})", h.doc, h.page, h.score));
        println!("  {} rank {:?}: {} -> {}", r.id, r.rank, r.query, top);
    }

    let out = serde_json::json!({
        "label": label,
        "queries_file": queries_file,
        "k": K,
        "documents": files.len(),
        "chunks": embedded,
        "median_ms": median_ms,
        "summary": groups,
        "queries": results,
    });
    std::fs::create_dir_all(dir.join("results")).unwrap();
    let path = dir.join("results").join(format!("{}.json", label));
    std::fs::write(&path, serde_json::to_string_pretty(&out).unwrap()).unwrap();
    println!("\nwritten to {}", path.display());
}
