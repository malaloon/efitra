use super::db::Database;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

pub const CHUNK_SIZE: usize = 500;
/// A printed A4 page of text, for files without pages (Word, text...):
/// about 500 words of about 6 characters with the space. (Not for books,
/// whose small pages hold about half that: PDFs are counted, not estimated.)
const CHARS_PER_PAGE: usize = 3000;

/// Pages for a text of `chars` characters, at least 1.
pub fn estimate_pages(chars: usize) -> usize {
    ((chars + CHARS_PER_PAGE / 2) / CHARS_PER_PAGE).max(1)
}
const CHUNK_OVERLAP: usize = 50;
// Switched from nomic-embed-text on 2026-10-06: equal on English notes, far
// better on French/Spanish documents (right chunk first 93-100% vs 39-68%).
pub(crate) const EMBEDDING_MODEL: &str = super::models::EMBEDDING.tag;
// Which model produced the vectors in the database, stored under
// EMBEDDING_MODEL_KEY. When it differs from EMBEDDING_INDEX the old vectors
// can't be compared with new ones, so `migrate_embeddings` clears and
// rebuilds them. Changed when llama.cpp replaced Ollama (2026-11-03): the
// same model, but another file and runtime, so its vectors differ a little.
const EMBEDDING_MODEL_KEY: &str = "embedding_model";
const EMBEDDING_INDEX: &str = "Qwen3-Embedding-0.6B-Q8_0 (llama.cpp)";
// Context of the embedding server. A chunk is about 700 tokens; a journal
// entry is embedded whole, so longer text is cut to fit (at 2 characters a
// token, the safe side for numbers and IDs): its start carries its meaning.
pub(crate) const EMBED_CTX: u32 = 8192;
const EMBED_MAX_CHARS: usize = 16_000;
// AnythingLLM's default cosine-similarity floor — drops weak matches
// instead of always returning `limit` results regardless of relevance.
// Checked against qwen3-embedding on 2026-10-06: real matches scored
// 0.20-0.67 (10th percentile 0.35), so 0.25 still keeps nearly all of them.
const SIMILARITY_THRESHOLD: f32 = 0.25;
// Chunks embedded per request while rebuilding the index.
const REEMBED_BATCH: usize = 16;

/// A document chunk still waiting for its vector, its document not paused
/// and cleared for analysis (not waiting for Keep / Only for this chat).
const MISSING_VECTOR: &str = "(embedding IS NULL OR length(embedding) = 0) \
     AND document_id NOT IN (SELECT id FROM documents WHERE paused = 1 OR analysis != 'go')";
// Hybrid search: at most this many of the returned passages are taken
// from the keyword ranking of specific terms (numbers, codes, acronyms,
// names) when the ranking by meaning left them out. Tested in our search eval:
// letting keywords reorder results (rank fusion) won on the questions it
// was tuned on and lost on fresh ones, so meaning keeps the order.
const KEYWORD_SEATS: usize = 2;
// Question words that would make the keyword ranking favor any passage
// using them. Words of 1-2 letters are dropped anyway.
const STOPWORDS: &[&str] = &[
    // English
    "the", "and", "what", "does", "did", "how", "much", "many", "was", "were", "are", "for", "with",
    "that", "this", "from", "have", "has", "had", "can", "should", "which", "when", "why", "who",
    "about", "any", "after", "before", "say", "says", "your", "his", "her", "she", "him", "they",
    "them", "there", "will", "would", "could", "been", "its", "not", "but", "all", "you", "tell",
    // French
    "les", "des", "une", "est", "que", "qui", "quoi", "quel", "quelle", "quels", "quelles", "pour",
    "dans", "par", "sur", "avec", "son", "ses", "mon", "mes", "combien", "comment", "pourquoi",
    "elle", "ils", "aux", "cette", "ces", "pas", "plus", "été", "dois", "faut", "ont", "sont",
    // Spanish
    "los", "las", "del", "una", "por", "para", "con", "qué", "cuál", "cuánto", "cuánta", "cuántos",
    "cuántas", "quién", "cómo", "este", "esta", "mis", "sus", "hay", "son", "puedo", "tengo",
];

/// The searchable words of a question. `specific` holds the ones that pin
/// down a passage on their own: anything with a digit ("4.3", "HP-2291-0457"),
/// acronyms ("DD", "EIN", "IBI") and capitalized names past the first word
/// ("Marcus", "Valencia"). `words` holds every term that isn't a stopword,
/// specific ones included.
#[derive(Debug, PartialEq)]
struct QueryTerms {
    specific: Vec<String>,
    words: Vec<String>,
}

fn query_terms(query: &str) -> QueryTerms {
    let tokens: Vec<String> = query
        // Elisions: "l'article", "d'essai".
        .split(|c: char| c.is_whitespace() || c == '\'' || c == '’')
        // Identifiers keep their hyphens, other words split on them
        // ("a-t-elle", "non-compete").
        .flat_map(|w| {
            if w.chars().any(|c| c.is_ascii_digit()) {
                vec![w]
            } else {
                w.split('-').collect()
            }
        })
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).replace('"', ""))
        .filter(|w| !w.is_empty())
        .collect();

    let mut terms = QueryTerms { specific: Vec::new(), words: Vec::new() };
    for (i, w) in tokens.into_iter().enumerate() {
        let len = w.chars().count();
        let has_digit = w.chars().any(|c| c.is_ascii_digit());
        let acronym = len >= 2 && w.chars().all(|c| c.is_uppercase());
        // The first word is capitalized because it starts the question.
        let name = i > 0 && len >= 2 && w.chars().next().map_or(false, |c| c.is_uppercase());
        if has_digit || acronym || name {
            terms.specific.push(w.clone());
        }
        if has_digit || acronym || (len > 2 && !STOPWORDS.contains(&w.to_lowercase().as_str())) {
            terms.words.push(w);
        }
    }
    terms
}

/// An FTS5 query matching any of `terms`, each as a quoted phrase: that
/// makes "4.3" or "HP-2291-0457" match as written (FTS5 splits them into
/// adjacent tokens on both sides) and keeps punctuation from being read as
/// query syntax. BM25 then ranks passages by how many rare terms they share.
fn fts_query(terms: &[String]) -> Option<String> {
    (!terms.is_empty()).then(|| terms.iter().map(|t| format!("\"{}\"", t)).collect::<Vec<_>>().join(" OR "))
}

#[derive(Serialize)]
struct EmbedRequest {
    input: Vec<String>,
}

/// llama-server's OpenAI-style answer: one item per input, with its index.
#[derive(Deserialize)]
struct EmbedResponse {
    data: Vec<EmbedItem>,
}

#[derive(Deserialize)]
struct EmbedItem {
    index: usize,
    embedding: Vec<f32>,
}

/// Documents still being prepared for search (sent to the app as the
/// "documents-preparing" event). `done` of `total` counts all the chunks of
/// those documents, so the percentage carries on after a restart.
#[derive(Serialize, Clone, Debug)]
pub struct Preparing {
    pub document_ids: Vec<String>,
    pub done: usize,
    pub total: usize,
    /// Estimated from this run's speed; None until it's known.
    pub seconds_left: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DocumentChunk {
    pub id: String,
    pub document_id: String,
    pub filename: String,
    pub chunk_index: usize,
    pub content: String,
    pub created_at: String,
    pub score: f32,
    /// Which page this chunk came from, 1-indexed. None for non-PDF
    /// documents and for anything imported before page-aware chunking.
    pub page_number: Option<usize>,
}

pub(crate) fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a * norm_b)
}

pub(crate) fn bytes_to_embedding(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

#[derive(Clone)]
pub struct VectorStore {
    db: Database,
    client: Client,
    /// Tests: as if the embedding model weren't there.
    offline: bool,
}

impl VectorStore {
    pub fn new(db: Database) -> Self {
        Self { db, client: super::http::client(super::http::EMBEDDING), offline: false }
    }

    #[cfg(test)]
    pub fn offline(db: Database) -> Self {
        Self { db, client: super::http::client(super::http::EMBEDDING), offline: true }
    }

    pub fn init_tables(&self) -> Result<(), String> {
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS documents (
                id TEXT PRIMARY KEY,
                filename TEXT NOT NULL,
                file_path TEXT,
                content_type TEXT,
                chunk_count INTEGER DEFAULT 0,
                page_count INTEGER,
                conversation_id TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            )",
            &[],
        )?;
        // Existing DBs from before these columns existed won't get them
        // from CREATE TABLE IF NOT EXISTS — add them, ignoring the
        // "duplicate column" error on every run after the first.
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN page_count INTEGER", &[]);
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN conversation_id TEXT", &[]);
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN tag TEXT", &[]);
        // 1 when the user stopped its analysis: no vectors are made for it
        // until they resume it, even after a restart.
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN paused INTEGER NOT NULL DEFAULT 0", &[]);
        // A file kept only for one chat: that chat's id. Erased with the
        // chat, never shown or searched in other chats. NULL = kept.
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN chat_only TEXT", &[]);
        // Whether vectors are made: 'go', 'wait' (just added, until the user
        // picks Keep or Only for this chat) or 'skip' (a chat-only file that
        // goes into the prompt whole: no search, so no vectors).
        let _ = self.db.execute("ALTER TABLE documents ADD COLUMN analysis TEXT NOT NULL DEFAULT 'go'", &[]);

        // Which documents are "selected" (in the model's context) for a
        // given conversation — separate from `documents.conversation_id`
        // (which just records where a document was originally imported).
        // A document can be selected into any number of conversations.
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS conversation_documents (
                conversation_id TEXT NOT NULL,
                document_id TEXT NOT NULL,
                PRIMARY KEY (conversation_id, document_id)
            )",
            &[],
        )?;

        // The documents a chat has used: selected when a message was sent
        // (or shared with the cloud in Open mode). Unlike the selection,
        // never removed by unticking, so the sidebar lists them all. On
        // first creation it starts from today's selection, the closest
        // record older chats have.
        let had_used = self.db.with_conn(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'conversation_documents_used'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())
        })? > 0;
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS conversation_documents_used (
                conversation_id TEXT NOT NULL,
                document_id TEXT NOT NULL,
                PRIMARY KEY (conversation_id, document_id)
            )",
            &[],
        )?;
        if !had_used {
            self.db.execute(
                "INSERT OR IGNORE INTO conversation_documents_used (conversation_id, document_id) \
                 SELECT conversation_id, document_id FROM conversation_documents",
                &[],
            )?;
        }

        self.db.execute(
            "CREATE TABLE IF NOT EXISTS document_chunks (
                id TEXT PRIMARY KEY,
                document_id TEXT NOT NULL,
                filename TEXT NOT NULL,
                chunk_index INTEGER NOT NULL,
                content TEXT NOT NULL,
                embedding BLOB,
                page_number INTEGER,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (document_id) REFERENCES documents(id)
            )",
            &[],
        )?;
        let _ = self.db.execute("ALTER TABLE document_chunks ADD COLUMN page_number INTEGER", &[]);

        self.db.execute(
            "CREATE INDEX IF NOT EXISTS idx_chunks_doc ON document_chunks(document_id)",
            &[],
        )?;

        // Keyword index (BM25) next to the vectors: embeddings capture what a
        // passage is about but not that it contains "4.3" or "HP-2291-0457",
        // which is what questions about contracts and statements hinge on.
        // Keyed by chunk id, not rowid: VACUUM can renumber rowids.
        // Triggers keep it in sync with every insert and delete path.
        self.db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE VIRTUAL TABLE IF NOT EXISTS document_chunks_fts USING fts5(
                     chunk_id UNINDEXED, content, tokenize = 'unicode61 remove_diacritics 2'
                 );
                 CREATE TRIGGER IF NOT EXISTS document_chunks_fts_insert AFTER INSERT ON document_chunks BEGIN
                     INSERT INTO document_chunks_fts (chunk_id, content) VALUES (new.id, new.content);
                 END;
                 CREATE TRIGGER IF NOT EXISTS document_chunks_fts_delete AFTER DELETE ON document_chunks BEGIN
                     DELETE FROM document_chunks_fts WHERE chunk_id = old.id;
                 END;",
            )
            .map_err(|e| e.to_string())?;
            // A deleted passage's words are removed from the index at once,
            // not left in its segments until a merge (saved in the index).
            conn.execute(
                "INSERT INTO document_chunks_fts (document_chunks_fts, rank) VALUES ('secure-delete', 1)",
                [],
            )
            .map_err(|e| e.to_string())?;
            // Chunks from before the index existed.
            let (chunks, indexed): (i64, i64) = conn
                .query_row(
                    "SELECT (SELECT COUNT(*) FROM document_chunks), (SELECT COUNT(*) FROM document_chunks_fts)",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .map_err(|e| e.to_string())?;
            if chunks != indexed {
                conn.execute_batch(
                    "DELETE FROM document_chunks_fts;
                     INSERT INTO document_chunks_fts (chunk_id, content) SELECT id, content FROM document_chunks;",
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        })?;

        // Spreadsheets also kept as tables, for questions about numbers.
        super::tables::init(&self.db)?;

        Ok(())
    }

    /// The database, for the table tools (engine::tables).
    pub fn db(&self) -> &Database {
        &self.db
    }

    /// Saves a spreadsheet's tables (none is fine: it's then marked as
    /// looked at, and answered from its text).
    pub fn save_tables(&self, doc_id: &str, tables: &[super::tables::Table]) -> Result<(), String> {
        super::tables::save(&self.db, doc_id, tables)
    }

    /// Spreadsheets imported before tables existed (or not looked at yet),
    /// with the path they were imported from.
    pub fn spreadsheets_without_tables(&self) -> Result<Vec<(String, String)>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, filename, file_path FROM documents WHERE tables_checked = 0")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .filter(|(_, filename, _)| super::tables::is_spreadsheet(filename))
                .map(|(id, _, path)| (id, path.unwrap_or_default()))
                .collect();
            Ok(rows)
        })
    }

    pub async fn embed_text(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, Box<dyn std::error::Error>> {
        if self.offline {
            return Err("The embedding model isn't available".into());
        }
        let ep = super::llama::ensure(super::llama::Role::Embedding, EMBEDDING_MODEL, EMBED_CTX).await?;
        let request = EmbedRequest {
            input: texts
                .iter()
                .map(|t| match t.char_indices().nth(EMBED_MAX_CHARS) {
                    Some((cut, _)) => t[..cut].to_string(),
                    None => t.clone(),
                })
                .collect(),
        };

        let resp = self
            .client
            .post(format!("{}/v1/embeddings", ep.base_url))
            .bearer_auth(&ep.key)
            .json(&request)
            .send()
            .await?;

        if !resp.status().is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(format!("Embedding error: {}", body).into());
        }

        let mut result: EmbedResponse = resp.json().await?;
        result.data.sort_by_key(|d| d.index);
        Ok(result.data.into_iter().map(|d| d.embedding).collect())
    }

    /// Called at startup. If the stored vectors came from another embedding
    /// model, clears them (documents and journal) so they get rebuilt with
    /// the current one. Nothing is cleared unless the new model answers
    /// first, and the text itself is never touched, so no re-import is
    /// needed. Until the rebuild finishes, chunks without a vector are
    /// still found by keyword search.
    pub async fn migrate_embeddings(&self) -> Result<(), String> {
        let stored = self
            .db
            .query_rows("SELECT value FROM settings WHERE key = ?1", &[&EMBEDDING_MODEL_KEY as &dyn rusqlite::types::ToSql])?
            .first()
            .and_then(|r| r["value"].as_str().map(str::to_string));
        if stored.as_deref() == Some(EMBEDDING_INDEX) {
            return Ok(());
        }

        // No stored name: either a fresh install (nothing to convert) or an
        // index from before this was tracked (all nomic-embed-text).
        // query_rows reads every column as text, so counts are cast to TEXT.
        let has_vectors = |sql: &str| -> bool {
            self.db
                .query_rows(sql, &[])
                .ok()
                .and_then(|r| r.first().and_then(|r| r["n"].as_str().and_then(|n| n.parse::<i64>().ok())))
                .unwrap_or(0)
                > 0
        };
        let any_vectors = has_vectors("SELECT CAST(COUNT(*) AS TEXT) AS n FROM document_chunks WHERE embedding IS NOT NULL AND length(embedding) > 0")
            || has_vectors("SELECT CAST(COUNT(*) AS TEXT) AS n FROM journal_entries WHERE embedding IS NOT NULL AND length(embedding) > 0");

        if any_vectors {
            // Leave the old vectors alone if the new model isn't available yet.
            self.embed_text(&["probe".to_string()]).await.map_err(|e| e.to_string())?;
            self.db.execute("UPDATE document_chunks SET embedding = NULL", &[])?;
            let _ = self.db.execute("UPDATE journal_entries SET embedding = NULL", &[]);
        }
        self.db.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            &[&EMBEDDING_MODEL_KEY as &dyn rusqlite::types::ToSql, &EMBEDDING_INDEX],
        )?;
        Ok(())
    }

    /// Embeds every chunk that has no vector yet (after a model change, or
    /// imported while the model was unavailable). Safe to run on every
    /// launch: it stops at the first failure and picks up again next time.
    pub async fn fill_missing_embeddings(&self) -> Result<usize, String> {
        self.fill_missing_embeddings_with(|_| {}).await
    }

    /// Same, telling `progress` before each batch and once at the end
    /// (with no documents left), so the app can show which documents are
    /// still being prepared for search. One run at a time: an import while
    /// another is being prepared waits, and its chunks are picked up by the
    /// running loop, which looks for missing vectors again every batch.
    pub async fn fill_missing_embeddings_with(&self, progress: impl Fn(&Preparing)) -> Result<usize, String> {
        static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = RUNNING.lock().await;
        let mut done = 0;
        let result = self.fill_batches(&mut done, &progress).await;
        progress(&Preparing { document_ids: Vec::new(), done: 0, total: 0, seconds_left: None });
        result
    }

    /// Documents with chunks still missing a vector, how many chunks are
    /// missing one, and how many chunks those documents have in all.
    /// Paused documents are left out.
    fn waiting_for_vectors(&self) -> Result<(Vec<String>, usize, usize), String> {
        self.db.with_conn(|conn| {
            let missing = MISSING_VECTOR;
            let waiting = format!("SELECT DISTINCT document_id FROM document_chunks WHERE {missing}");
            let count = |sql: String| -> Result<usize, String> {
                conn.query_row(&sql, [], |r| r.get::<_, i64>(0)).map(|n| n as usize).map_err(|e| e.to_string())
            };
            let left = count(format!("SELECT COUNT(*) FROM document_chunks WHERE {missing}"))?;
            let of = count(format!("SELECT COUNT(*) FROM document_chunks WHERE document_id IN ({waiting})"))?;
            let mut stmt = conn.prepare(&waiting).map_err(|e| e.to_string())?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok((ids, left, of))
        })
    }

    async fn fill_batches(&self, done: &mut usize, progress: &impl Fn(&Preparing)) -> Result<usize, String> {
        let started = std::time::Instant::now();
        loop {
            let (document_ids, left, of) = self.waiting_for_vectors()?;
            if left > 0 {
                // From the speed of this run, once there are 20 seconds of it.
                let elapsed = started.elapsed().as_secs_f64();
                let seconds_left =
                    (*done > 0 && elapsed >= 20.0).then(|| (left as f64 * elapsed / *done as f64).round() as u64);
                progress(&Preparing { document_ids, done: of - left, total: of, seconds_left });
            }
            // Looked up again every batch: a document paused meanwhile stops
            // here, after the batch that was running.
            let batch: Vec<(String, String)> = self.db.with_conn(|conn| {
                let mut stmt = conn
                    .prepare(&format!("SELECT id, content FROM document_chunks WHERE {MISSING_VECTOR} LIMIT ?1"))
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([REEMBED_BATCH as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                    .map_err(|e| e.to_string())?
                    .filter_map(|r| r.ok())
                    .collect();
                Ok(rows)
            })?;
            if batch.is_empty() {
                return Ok(*done);
            }
            let texts: Vec<String> = batch.iter().map(|(_, t)| t.clone()).collect();
            let embeddings = self.embed_text(&texts).await.map_err(|e| e.to_string())?;
            if embeddings.len() != batch.len() || embeddings.iter().any(|e| e.is_empty()) {
                return Err("embedding model returned an unexpected answer".to_string());
            }
            for ((id, _), emb) in batch.iter().zip(embeddings) {
                let bytes: Vec<u8> = emb.iter().flat_map(|f| f.to_le_bytes()).collect();
                self.db.execute(
                    "UPDATE document_chunks SET embedding = ?1 WHERE id = ?2",
                    &[&bytes as &dyn rusqlite::types::ToSql, id],
                )?;
            }
            *done += batch.len();
        }
    }

    pub fn chunk_text(text: &str) -> Vec<String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.len() <= CHUNK_SIZE {
            return vec![text.to_string()];
        }

        // Break on `end` reaching the tail, not on a recomputed `start` —
        // once `end` saturates at words.len(), `start = end - CHUNK_OVERLAP`
        // stops advancing and would otherwise never satisfy `start >=
        // words.len()`, looping forever on the final chunk.
        let mut chunks = Vec::new();
        let mut start = 0;
        loop {
            let end = (start + CHUNK_SIZE).min(words.len());
            chunks.push(words[start..end].join(" "));
            if end == words.len() {
                break;
            }
            start = end - CHUNK_OVERLAP;
        }
        chunks
    }

    /// Chunks within page boundaries when `pages` is given (each chunk is
    /// tagged with the single page it came from — a long page can still
    /// produce multiple chunks, but a chunk never spans two pages), or
    /// falls back to flat whole-document chunking when it isn't.
    fn chunk_with_pages(content: &str, pages: Option<&[String]>) -> Vec<(Option<usize>, String)> {
        match pages {
            Some(pages) => pages
                .iter()
                .enumerate()
                .filter(|(_, page_text)| !page_text.trim().is_empty())
                .flat_map(|(i, page_text)| {
                    let page_number = i + 1;
                    Self::chunk_text(page_text)
                        .into_iter()
                        .map(move |chunk| (Some(page_number), chunk))
                })
                .collect(),
            None => Self::chunk_text(content)
                .into_iter()
                .map(|chunk| (None, chunk))
                .collect(),
        }
    }

    /// Saves a document and its text chunks, without vectors. Quick, so the
    /// import command can do it before returning: the document is then in
    /// the sidebar, selected in its conversation and readable at once. The
    /// vectors come after, from `fill_missing_embeddings`; until then the
    /// chunks are found by keyword search.
    pub fn add_document(
        &self,
        filename: &str,
        file_path: &str,
        content: &str,
        page_count: Option<usize>,
        pages: Option<&[String]>,
        conversation_id: Option<&str>,
    ) -> Result<String, String> {
        let chunks = Self::chunk_with_pages(content, pages);
        self.insert_document(filename, file_path, chunks, page_count, conversation_id)
    }

    /// Same, with passages already cut (a spreadsheet's, between rows: see
    /// tables::text_chunks).
    pub fn add_document_chunks(
        &self,
        filename: &str,
        file_path: &str,
        chunks: Vec<String>,
        conversation_id: Option<&str>,
    ) -> Result<String, String> {
        let chunks = chunks.into_iter().map(|c| (None, c)).collect();
        self.insert_document(filename, file_path, chunks, None, conversation_id)
    }

    fn insert_document(
        &self,
        filename: &str,
        file_path: &str,
        chunks: Vec<(Option<usize>, String)>,
        page_count: Option<usize>,
        conversation_id: Option<&str>,
    ) -> Result<String, String> {
        let doc_id = uuid::Uuid::new_v4().to_string();
        let err = |e: rusqlite::Error| e.to_string();
        // One transaction: thousands of chunks write in one go instead of
        // one disk sync each, and a document is never left half saved if
        // Efitra closes midway.
        self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction().map_err(err)?;
            tx.execute(
                "INSERT INTO documents (id, filename, file_path, content_type, chunk_count, page_count, conversation_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![doc_id, filename, file_path, "text", chunks.len() as i32, page_count.map(|p| p as i64), conversation_id],
            )
            .map_err(err)?;
            if let Some(cid) = conversation_id {
                tx.execute(
                    "INSERT OR IGNORE INTO conversation_documents (conversation_id, document_id) VALUES (?1, ?2)",
                    rusqlite::params![cid, doc_id],
                )
                .map_err(err)?;
            }
            {
                let mut insert = tx
                    .prepare(
                        "INSERT INTO document_chunks (id, document_id, filename, chunk_index, content, embedding, page_number) VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
                    )
                    .map_err(err)?;
                for (i, (page_number, chunk)) in chunks.iter().enumerate() {
                    let chunk_id = uuid::Uuid::new_v4().to_string();
                    insert
                        .execute(rusqlite::params![chunk_id, doc_id, filename, i as i32, chunk, page_number.map(|p| p as i64)])
                        .map_err(err)?;
                }
            }
            tx.commit().map_err(err)
        })?;

        Ok(doc_id)
    }

    /// Passages most relevant to `query`. With `only` given, searches just
    /// those documents (the ones selected in a conversation).
    ///
    /// Hybrid: ranked by meaning (embeddings), with keyword matches (BM25)
    /// for exact terms the embedding misses. Without the embedding model,
    /// or for chunks not embedded yet, the keyword ranking works alone.
    ///
    /// Only the documents in scope are read, their vectors first and the
    /// text of the passages picked last, on a blocking thread: a large
    /// library doesn't slow a search in one small file, and the rest of the
    /// app isn't held up meanwhile.
    pub async fn search(
        &self,
        query: &str,
        limit: usize,
        only: Option<&[String]>,
    ) -> Result<Vec<DocumentChunk>, Box<dyn std::error::Error>> {
        let query_vec = match self.embed_text(&[query.to_string()]).await {
            Ok(v) => v.into_iter().next().unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        self.search_with_vector(query, query_vec, limit, only).await
    }

    /// `search` with the question's vector already made (empty: keywords only).
    async fn search_with_vector(
        &self,
        query: &str,
        query_vec: Vec<f32>,
        limit: usize,
        only: Option<&[String]>,
    ) -> Result<Vec<DocumentChunk>, Box<dyn std::error::Error>> {
        let terms = query_terms(query);
        // The scope as a JSON array, for `json_each` in SQL.
        let scope = only.map(|ids| serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string()));
        let db = self.db.clone();
        let chunks = tokio::task::spawn_blocking(move || {
            db.with_conn(|conn| search_in(conn, &query_vec, &terms, limit, scope.as_deref()))
        })
        .await
        .map_err(|e| e.to_string())??;
        Ok(chunks)
    }

    pub fn list_documents(&self) -> Result<Vec<serde_json::Value>, String> {
        // Not query_rows: it coerces every column to String, which
        // silently nulls out INTEGER columns like chunk_count/page_count
        // instead of erroring (rusqlite's String FromSql only accepts
        // TEXT storage) — same class of bug the embedding BLOB hit.
        self.db.with_conn(|conn| {
            // The chats each document was used in, for the sidebar: a
            // document picked into a new chat is listed under it too, and
            // stays listed after it is unticked.
            let mut used: HashMap<String, Vec<String>> = HashMap::new();
            let mut stmt = conn
                .prepare("SELECT document_id, conversation_id FROM conversation_documents_used")
                .map_err(|e| e.to_string())?;
            let pairs = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            for (doc, conversation) in pairs.filter_map(|r| r.ok()) {
                used.entry(doc).or_default().push(conversation);
            }
            let tables = super::tables::summaries(conn)?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, filename, file_path, chunk_count, page_count, conversation_id, created_at, tag, paused, \
                     (SELECT COUNT(*) FROM document_chunks c WHERE c.document_id = documents.id \
                      AND (c.embedding IS NULL OR length(c.embedding) = 0)), tables_checked, chat_only, analysis \
                     FROM documents ORDER BY created_at DESC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    let id = r.get::<_, String>(0)?;
                    // Spreadsheets: their tables once looked at, null before.
                    let table = match (r.get::<_, i64>(10)? != 0, tables.get(&id)) {
                        (_, Some((sheets, rows, totals))) => {
                            serde_json::json!({ "sheets": sheets, "rows": rows, "total_rows": totals })
                        }
                        (true, None) => serde_json::json!({ "sheets": 0, "rows": 0, "total_rows": 0 }),
                        (false, None) => serde_json::Value::Null,
                    };
                    Ok(serde_json::json!({
                        "table": table,
                        "used_in": used.get(&id).cloned().unwrap_or_default(),
                        "id": id,
                        "filename": r.get::<_, String>(1)?,
                        "file_path": r.get::<_, String>(2)?,
                        "chunk_count": r.get::<_, i64>(3)?,
                        "page_count": r.get::<_, Option<i64>>(4)?,
                        "conversation_id": r.get::<_, Option<String>>(5)?,
                        "created_at": r.get::<_, String>(6)?,
                        "tag": r.get::<_, Option<String>>(7)?,
                        "paused": r.get::<_, i64>(8)? != 0,
                        // Chunks still without a vector (0 = fully analysed).
                        "chunks_left": r.get::<_, i64>(9)?,
                        // The chat it's kept for only, or null (kept).
                        "chat_only": r.get::<_, Option<String>>(11)?,
                        "analysis": r.get::<_, String>(12)?,
                    }))
                })
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    /// Stops (true) or allows (false) making vectors for these documents.
    /// The vectors already made are kept either way.
    pub fn set_paused(&self, document_ids: &[String], paused: bool) -> Result<(), String> {
        for id in document_ids {
            self.db.execute(
                "UPDATE documents SET paused = ?1 WHERE id = ?2",
                &[&(paused as i64) as &dyn rusqlite::types::ToSql, id],
            )?;
        }
        Ok(())
    }

    /// Keeps a document only for this chat (Some), or in Efitra (None).
    pub fn set_chat_only(&self, document_id: &str, conversation_id: Option<&str>) -> Result<(), String> {
        self.db.execute(
            "UPDATE documents SET chat_only = ?1 WHERE id = ?2",
            &[&conversation_id as &dyn rusqlite::types::ToSql, &document_id],
        )?;
        Ok(())
    }

    /// 'go', 'wait' or 'skip': see the analysis column.
    pub fn set_analysis(&self, document_id: &str, analysis: &str) -> Result<(), String> {
        self.db.execute(
            "UPDATE documents SET analysis = ?1 WHERE id = ?2",
            &[&analysis as &dyn rusqlite::types::ToSql, &document_id],
        )?;
        Ok(())
    }

    /// The files kept only for this chat, erased with it.
    pub fn chat_only_documents(&self, conversation_id: &str) -> Result<Vec<String>, String> {
        self.ids_where("chat_only = ?1", conversation_id)
    }

    /// Other chats' chat-only files: never listed, searched or read here.
    pub fn hidden_documents(&self, conversation_id: &str) -> Result<Vec<String>, String> {
        self.ids_where("chat_only IS NOT NULL AND chat_only != ?1", conversation_id)
    }

    fn ids_where(&self, condition: &str, conversation_id: &str) -> Result<Vec<String>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(&format!("SELECT id FROM documents WHERE {condition}"))
                .map_err(|e| e.to_string())?;
            let ids = stmt
                .query_map([conversation_id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(ids)
        })
    }

    pub fn set_tag(&self, document_id: &str, tag: Option<&str>) -> Result<(), String> {
        self.db.execute(
            "UPDATE documents SET tag = ?1 WHERE id = ?2",
            &[&tag as &dyn rusqlite::types::ToSql, &document_id],
        )?;
        Ok(())
    }

    /// Document ids selected into a conversation's context — what the
    /// model actually sees, independent of which conversation a document
    /// was originally imported into.
    pub fn selected_document_ids(&self, conversation_id: &str) -> Result<Vec<String>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT document_id FROM conversation_documents WHERE conversation_id = ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([conversation_id], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    /// (document_id, filename) pairs for a conversation's selected
    /// documents — used to rebuild the chat's in-context document list
    /// (prompt-stuffed or indexed-hint) after a thread switch or a
    /// selection change.
    pub fn selected_documents(&self, conversation_id: &str) -> Result<Vec<(String, String)>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT d.id, d.filename FROM documents d \
                     JOIN conversation_documents cd ON cd.document_id = d.id \
                     WHERE cd.conversation_id = ?1 ORDER BY d.created_at ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([conversation_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })
    }

    /// A document's page count, always a number: a PDF's real one, else
    /// one worked out from its text (estimate_pages). Asked "how many
    /// pages", a count that may be a little off beats no answer (user,
    /// 2026-11-08). A PDF imported before page counts were saved is
    /// counted from its original file, once, and saved: an estimate from
    /// the text is far off for books (283 for 531 pages). 0 for an unknown id.
    pub fn page_count(&self, document_id: &str) -> usize {
        let row = self.db.with_conn(|conn| {
            conn.query_row(
                "SELECT d.page_count, d.file_path, \
                 (SELECT SUM(LENGTH(content)) FROM document_chunks WHERE document_id = d.id) \
                 FROM documents d WHERE d.id = ?1",
                [document_id],
                |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?)),
            )
            .map_err(|e| e.to_string())
        });
        let Ok((pages, path, chars)) = row else { return 0 };
        if let Some(n) = pages {
            return n as usize;
        }
        let pdf_pages = path
            .filter(|p| p.to_lowercase().ends_with(".pdf"))
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|data| super::pdf_text::page_count(&data).ok());
        if let Some(n) = pdf_pages {
            let _ = self.db.execute(
                "UPDATE documents SET page_count = ?1 WHERE id = ?2",
                &[&(n as i64) as &dyn rusqlite::types::ToSql, &document_id],
            );
            return n;
        }
        // Chunks overlap by CHUNK_OVERLAP of CHUNK_SIZE words.
        estimate_pages(chars.unwrap_or(0) as usize * (CHUNK_SIZE - CHUNK_OVERLAP) / CHUNK_SIZE)
    }

    /// Where an imported document was imported from, if it's still known.
    pub fn document_file_path(&self, document_id: &str) -> Result<Option<String>, String> {
        self.db.with_conn(|conn| {
            conn.query_row("SELECT file_path FROM documents WHERE id = ?1", [document_id], |r| {
                r.get::<_, Option<String>>(0)
            })
            .map_err(|e| e.to_string())
        })
    }

    pub fn select_document(&self, conversation_id: &str, document_id: &str) -> Result<(), String> {
        self.db.execute(
            "INSERT OR IGNORE INTO conversation_documents (conversation_id, document_id) VALUES (?1, ?2)",
            &[&conversation_id as &dyn rusqlite::types::ToSql, &document_id],
        )?;
        Ok(())
    }

    /// Records that a message in this chat used these documents.
    pub fn mark_used(&self, conversation_id: &str, document_ids: &[String]) -> Result<(), String> {
        for id in document_ids {
            self.db.execute(
                "INSERT OR IGNORE INTO conversation_documents_used (conversation_id, document_id) VALUES (?1, ?2)",
                &[&conversation_id as &dyn rusqlite::types::ToSql, id],
            )?;
        }
        Ok(())
    }

    pub fn deselect_document(&self, conversation_id: &str, document_id: &str) -> Result<(), String> {
        self.db.execute(
            "DELETE FROM conversation_documents WHERE conversation_id = ?1 AND document_id = ?2",
            &[&conversation_id as &dyn rusqlite::types::ToSql, &document_id],
        )?;
        Ok(())
    }

    /// Full text of a document, in chunk order, for tools that want the
    /// whole thing rather than a semantic slice. By id only: file names
    /// aren't unique, and two files called the same must never be mixed.
    pub fn get_document_content_by_id(&self, document_id: &str, char_cap: usize) -> Result<(String, bool), String> {
        let rows: Vec<(String, Option<i64>)> = self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT content, page_number FROM document_chunks \
                     WHERE document_id = ?1 ORDER BY chunk_index",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([document_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(|r| r.ok())
                .collect();
            Ok(rows)
        })?;

        if rows.is_empty() {
            return Err(format!("No chunks found for document id '{}'", document_id));
        }

        let mut content = String::new();
        let mut last_page: Option<i64> = None;
        for (text, page_number) in &rows {
            if *page_number != last_page {
                if let Some(p) = page_number {
                    if !content.is_empty() {
                        content.push('\n');
                    }
                    content.push_str(&format!("[Page {}]\n", p));
                }
                last_page = *page_number;
            } else if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(text);
        }

        let truncated = content.chars().count() > char_cap;
        if truncated {
            content = content.chars().take(char_cap).collect();
        }

        Ok((content, truncated))
    }

    /// Removes a document and all its chunks. By id, not filename — two
    /// documents can share a filename (re-importing doesn't dedup), and
    /// deleting by name would risk taking out the wrong one.
    /// After an erase: copies of the deleted pages in the write-ahead log
    /// are dropped too (secure_delete already zeroes them in the database
    /// file). Skipped quietly if a read is running; the next one does it.
    pub fn flush_deleted(&self) {
        let _ = self
            .db
            .with_conn(|c| c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).map_err(|e| e.to_string()));
    }

    pub fn delete_document(&self, doc_id: &str) -> Result<(), String> {
        let err = |e: rusqlite::Error| e.to_string();
        // All or nothing: a crash midway can't leave chunks without their
        // document, or a document without its chunks.
        self.db.with_conn(|conn| {
            let tx = conn.unchecked_transaction().map_err(err)?;
            super::tables::delete_in(&tx, doc_id)?;
            for sql in [
                "DELETE FROM document_chunks WHERE document_id = ?1",
                "DELETE FROM documents WHERE id = ?1",
                "DELETE FROM conversation_documents_used WHERE document_id = ?1",
                "DELETE FROM conversation_documents WHERE document_id = ?1",
            ] {
                tx.execute(sql, [doc_id]).map_err(err)?;
            }
            tx.commit().map_err(err)
        })
    }
}

/// Keyword matches kept per search: plenty for the few places they can take.
const KEYWORD_CANDIDATES: usize = 200;

/// A scope given as a JSON array of document ids in `?1`.
const IN_SCOPE: &str = "document_id IN (SELECT value FROM json_each(?1))";

/// The search itself (see `VectorStore::search`), on one connection.
fn search_in(
    conn: &rusqlite::Connection,
    query_vec: &[f32],
    terms: &QueryTerms,
    limit: usize,
    scope: Option<&str>,
) -> Result<Vec<DocumentChunk>, String> {
    let err = |e: rusqlite::Error| e.to_string();

    // By meaning. Chunks with no usable vector (not embedded yet, or from
    // another model still waiting to be rebuilt) are skipped here and can
    // only come from the keyword ranking.
    let mut by_meaning: Vec<(String, f32)> = Vec::new();
    if !query_vec.is_empty() {
        let dims = (query_vec.len() * 4) as i64;
        let sql = match scope {
            Some(_) => format!("SELECT id, embedding FROM document_chunks WHERE length(embedding) = ?2 AND {IN_SCOPE}"),
            None => "SELECT id, embedding FROM document_chunks WHERE length(embedding) = ?2 AND ?1 IS NULL".to_string(),
        };
        let mut stmt = conn.prepare(&sql).map_err(err)?;
        let rows = stmt
            .query_map(rusqlite::params![scope, dims], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .map_err(err)?;
        for (id, embedding) in rows.filter_map(|r| r.ok()) {
            let score = cosine_similarity(query_vec, &bytes_to_embedding(&embedding));
            if score >= SIMILARITY_THRESHOLD {
                by_meaning.push((id, score));
            }
        }
    }
    by_meaning.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // By keywords, best first, in scope.
    let by_keywords = |terms: &[String]| -> Vec<String> {
        fts_query(terms)
            .map(|q| keyword_ranking(conn, &q, scope).unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .take(limit)
            .collect()
    };
    let by_specific = by_keywords(&terms.specific);
    let by_words = by_keywords(&terms.words);

    // Meaning sets the order. A passage holding a specific term from the
    // question ("4.3", "EIN", "Marcus") that meaning missed takes one of the
    // last places: embeddings know what a passage is about, not that it
    // contains that exact string.
    let mut picked: Vec<&str> = by_meaning.iter().map(|(id, _)| id.as_str()).take(limit).collect();
    let seats: Vec<&str> = by_specific
        .iter()
        .map(String::as_str)
        .filter(|id| !picked.contains(id))
        .take(KEYWORD_SEATS.min(limit))
        .collect();
    picked.truncate(limit - seats.len());
    picked.extend(seats);
    // Room left (no embedding model, chunks not embedded yet, or few
    // passages above the similarity floor): fill from the keywords.
    for id in by_specific.iter().chain(&by_words) {
        if picked.len() >= limit {
            break;
        }
        if !picked.contains(&id.as_str()) {
            picked.push(id);
        }
    }
    if picked.is_empty() {
        return Ok(Vec::new());
    }

    // Only now the text, for the passages picked.
    let ids = serde_json::to_string(&picked).map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT id, document_id, filename, chunk_index, content, created_at, page_number \
             FROM document_chunks WHERE id IN (SELECT value FROM json_each(?1))",
        )
        .map_err(err)?;
    let mut found: HashMap<String, DocumentChunk> = stmt
        .query_map([ids], |r| {
            Ok(DocumentChunk {
                id: r.get(0)?,
                document_id: r.get(1)?,
                filename: r.get(2)?,
                chunk_index: r.get::<_, i64>(3)? as usize,
                content: r.get(4)?,
                created_at: r.get(5)?,
                score: 0.0,
                page_number: r.get::<_, Option<i64>>(6)?.map(|p| p as usize),
            })
        })
        .map_err(err)?
        .filter_map(|r| r.ok())
        .map(|c| (c.id.clone(), c))
        .collect();

    // `score` is the cosine similarity, 0 for keyword-only matches.
    let similarity: HashMap<&str, f32> = by_meaning.iter().map(|(id, s)| (id.as_str(), *s)).collect();
    Ok(picked
        .into_iter()
        .filter_map(|id| {
            let mut chunk = found.remove(id)?;
            chunk.score = similarity.get(id).copied().unwrap_or(0.0);
            Some(chunk)
        })
        .collect())
}

/// Chunk ids matching `fts_query` within the scope, best BM25 score first.
fn keyword_ranking(conn: &rusqlite::Connection, fts_query: &str, scope: Option<&str>) -> Result<Vec<String>, String> {
    let sql = match scope {
        Some(_) => format!(
            "SELECT f.chunk_id FROM document_chunks_fts f JOIN document_chunks c ON c.id = f.chunk_id \
             WHERE document_chunks_fts MATCH ?2 AND c.{IN_SCOPE} ORDER BY f.rank LIMIT {KEYWORD_CANDIDATES}"
        ),
        None => format!(
            "SELECT chunk_id FROM document_chunks_fts WHERE document_chunks_fts MATCH ?2 AND ?1 IS NULL \
             ORDER BY rank LIMIT {KEYWORD_CANDIDATES}"
        ),
    };
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map(rusqlite::params![scope, fts_query], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .filter_map(|r| r.ok())
        .collect();
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store whose embedding model can't be reached.
    fn store() -> VectorStore {
        let store = VectorStore::offline(Database::in_memory());
        store.init_tables().unwrap();
        store
    }

    fn add_chunk(store: &VectorStore, id: &str, text: &str, vector: &[f32]) {
        let bytes: Vec<u8> = vector.iter().flat_map(|f| f.to_le_bytes()).collect();
        store
            .db
            .execute("INSERT OR IGNORE INTO documents (id, filename) VALUES ('d', 'f.txt')", &[])
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO document_chunks (id, document_id, filename, chunk_index, content, embedding) VALUES (?1, 'd', 'f.txt', 0, ?2, ?3)",
                &[&id as &dyn rusqlite::types::ToSql, &text, &bytes],
            )
            .unwrap();
    }

    /// Search time on a large library:
    /// 40 documents, 20,000 chunks of ~1,000 characters with 1024-number
    /// vectors, like Qwen3-Embedding-0.6B's. Compares reading every chunk
    /// (the search before 2026-11-30) with the scoped search. Run with
    /// `cargo test --release --lib large_library_search_time -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn large_library_search_time() {
        use std::time::Instant;
        let path = std::env::temp_dir().join(format!("efitra-bench-{}.db", uuid::Uuid::new_v4()));
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        let store = VectorStore::offline(db);
        store.init_tables().unwrap();
        const DIMS: usize = 1024;
        let text: String = "The tenant pays the rent on the first day of each month. ".repeat(18);
        // A small document (doc0, 10 chunks) and 39 large ones.
        let mut seed = 7u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        };
        store
            .db
            .with_conn(|conn| {
                let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
                let mut n = 0;
                for d in 0..40 {
                    let chunks = if d == 0 { 10 } else { 19_990 / 39 + 1 };
                    tx.execute("INSERT INTO documents (id, filename) VALUES (?1, ?1)", [format!("doc{d}")])
                        .map_err(|e| e.to_string())?;
                    for c in 0..chunks {
                        if n >= 20_000 {
                            break;
                        }
                        n += 1;
                        let v: Vec<u8> = (0..DIMS).flat_map(|_| next().to_le_bytes()).collect();
                        tx.execute(
                            "INSERT INTO document_chunks (id, document_id, filename, chunk_index, content, embedding) \
                             VALUES (?1, ?2, ?2, ?3, ?4, ?5)",
                            rusqlite::params![format!("c{n}"), format!("doc{d}"), c, format!("{text} {n}"), v],
                        )
                        .map_err(|e| e.to_string())?;
                    }
                }
                tx.commit().map_err(|e| e.to_string())
            })
            .unwrap();
        let query: Vec<f32> = (0..DIMS).map(|_| next()).collect();
        let time = |label: &str, ms: f64| println!("{label:<45} {ms:>8.1} ms");

        // Before: every chunk with its text and vector, scored in Rust.
        let start = Instant::now();
        let scored = store
            .db
            .with_conn(|conn| {
                let mut stmt = conn
                    .prepare("SELECT id, document_id, filename, chunk_index, content, created_at, embedding, page_number FROM document_chunks")
                    .unwrap();
                let rows: Vec<(String, String, Vec<u8>)> = stmt
                    .query_map([], |r| Ok((r.get(0)?, r.get(4)?, r.get(6)?)))
                    .unwrap()
                    .filter_map(|r| r.ok())
                    .collect();
                Ok(rows.iter().map(|(_, _, e)| cosine_similarity(&query, &bytes_to_embedding(e))).count())
            })
            .unwrap();
        assert_eq!(scored, 20_000);
        time("before: read and score every chunk", start.elapsed().as_secs_f64() * 1000.0);

        // Best of 3, so a cold cache doesn't count against one case.
        for (label, scope) in [
            ("now: whole library (no document selected)", None),
            ("now: one small selected document (10 chunks)", Some("doc0")),
            ("now: one large selected document (513 chunks)", Some("doc1")),
        ] {
            let only = scope.map(|d| vec![d.to_string()]);
            let mut best = f64::MAX;
            for _ in 0..3 {
                let start = Instant::now();
                let hits = store.search_with_vector("rent", query.clone(), 8, only.as_deref()).await.unwrap();
                best = best.min(start.elapsed().as_secs_f64() * 1000.0);
                assert!(!hits.is_empty() && hits.iter().all(|h| scope.map_or(true, |d| h.document_id == d)));
            }
            time(label, best);
        }

        drop(store);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn every_document_gets_a_page_count() {
        let store = store();
        // A Word file: worked out from its text (two A4 pages of words).
        let text = "word ".repeat(1200);
        let docx = store.add_document("letter.docx", "C:/gone/letter.docx", &text, None, None, None).unwrap();
        assert_eq!(store.page_count(&docx), 2);
        assert_eq!(estimate_pages(10), 1);
        // A PDF saved with its count keeps it.
        let pdf = store.add_document("book.pdf", "C:/gone/book.pdf", &text, Some(356), None, None).unwrap();
        assert_eq!(store.page_count(&pdf), 356);
        // An old PDF whose file is gone: worked out from its text too.
        let old = store.add_document("old.pdf", "C:/gone/old.pdf", &text, None, None, None).unwrap();
        assert_eq!(store.page_count(&old), 2);
        assert_eq!(store.page_count("unknown"), 0);
    }

    /// An old PDF (no count saved) is counted from its file, and the count
    /// saved (needs PDFium and a PDF named in TEST_PDF).
    #[test]
    #[ignore]
    fn an_old_pdf_is_counted_from_its_file() {
        let store = store();
        let path = std::env::var("TEST_PDF").expect("set TEST_PDF to a PDF file");
        let real = super::super::pdf_text::page_count(&std::fs::read(&path).unwrap()).unwrap();
        let old = store.add_document("bank.pdf", &path, &"word ".repeat(9000), None, None, None).unwrap();
        assert_eq!(store.page_count(&old), real);
        let saved = store
            .db
            .with_conn(|c| {
                c.query_row("SELECT page_count FROM documents WHERE id = ?1", [&old], |r| r.get::<_, Option<i64>>(0))
                    .map_err(|e| e.to_string())
            })
            .unwrap();
        assert_eq!(saved, Some(real as i64));
    }

    fn stored_model(store: &VectorStore) -> Option<String> {
        store
            .db
            .query_rows("SELECT value FROM settings WHERE key = 'embedding_model'", &[])
            .unwrap()
            .first()
            .and_then(|r| r["value"].as_str().map(str::to_string))
    }


    #[tokio::test]
    async fn migration_keeps_old_vectors_while_the_model_is_unreachable() {
        let store = store();
        add_chunk(&store, "a", "old nomic vector", &[0.1; 768]);
        assert!(store.migrate_embeddings().await.is_err());
        assert_eq!(stored_model(&store), None);
        let n = store.db.query_rows("SELECT CAST(length(embedding) AS TEXT) AS n FROM document_chunks", &[]).unwrap();
        assert_eq!(n[0]["n"].as_str(), Some("3072")); // untouched
    }

    #[tokio::test]
    async fn search_falls_back_to_keywords_without_the_model() {
        let store = store();
        add_chunk(&store, "a", "The rent is 920 euros a month.", &[0.1; 768]);
        let hits = store.search("rent", 5, None).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "a");
    }

    #[tokio::test]
    async fn search_stays_in_the_selected_documents() {
        let store = store();
        add_chunk(&store, "a", "The rent is 920 euros a month.", &[0.1; 768]);
        let in_doc = store.search("rent", 5, Some(&["d".to_string()])).await.unwrap();
        assert_eq!(in_doc.len(), 1);
        let elsewhere = store.search("rent", 5, Some(&["other".to_string()])).await.unwrap();
        assert!(elsewhere.is_empty());
    }

    #[test]
    fn question_terms_split_specific_from_ordinary_words() {
        let t = query_terms("What did Marcus Lee send me?");
        assert_eq!(t.specific, ["Marcus", "Lee"]);
        assert_eq!(t.words, ["Marcus", "Lee", "send"]);
        let t = query_terms("Policy HP-2291-0457: what is the deductible?");
        assert_eq!(t.specific, ["HP-2291-0457"]);
        assert_eq!(t.words, ["Policy", "HP-2291-0457", "deductible"]);
        let t = query_terms("¿Quién paga el IBI?");
        assert_eq!(t.specific, ["IBI"]);
        let t = query_terms("Que dit l'article 4 du contrat ?");
        assert_eq!(t.specific, ["4"]);
        assert_eq!(t.words, ["dit", "article", "4", "contrat"]);
        assert_eq!(query_terms("Pourquoi m'a-t-elle facturé ?").words, ["facturé"]);
        assert_eq!(fts_query(&[]), None);
        assert_eq!(fts_query(&["4.3".into(), "say\"".into()]).as_deref(), Some("\"4.3\" OR \"say\"\""));
    }

    #[tokio::test]
    async fn keyword_search_finds_exact_identifiers_without_the_model() {
        let store = store();
        let pages = ["4.2 A bounced payment costs $35.", "4.3 A late fee of $75 is charged.", "5. The deposit is $2,175."]
            .map(String::from);
        store.add_document("lease.pdf", "", &pages.join("\n"), Some(3), Some(&pages), None).unwrap();
        let hits = store.search("What does clause 4.3 say?", 5, None).await.unwrap();
        assert_eq!(hits[0].page_number, Some(2));
    }

    /// An erased file leaves no trace on disk: not in the database file,
    /// its write-ahead log, nor the keyword index.
    #[test]
    fn erased_files_leave_nothing_on_disk() {
        let dir = std::env::temp_dir().join(format!("efitra-erase-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        // Unencrypted on purpose: on an encrypted file nothing is readable
        // anyway; this checks secure_delete itself.
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        let store = VectorStore::offline(db);
        store.init_tables().unwrap();
        let secret = "Zebraquartz4711 owes Plumvexing 920 euros";
        let keep = store.add_document("keep.txt", "", "The deposit is two months of rent.", None, None, None).unwrap();
        let id = store.add_document("secret.txt", "", &secret.repeat(40), None, None, Some("chat-1")).unwrap();
        store.flush_deleted();
        let on_disk = |word: &str| {
            ["test.db", "test.db-wal"].iter().any(|f| {
                let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
                bytes.windows(word.len()).any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
            })
        };
        assert!(on_disk("Zebraquartz4711"), "the test must see the text before");
        store.delete_document(&id).unwrap();
        store.flush_deleted();
        for word in ["Zebraquartz4711", "Plumvexing"] {
            assert!(!on_disk(word), "{word} is still on disk after the erase");
        }
        assert!(on_disk("deposit"), "other files stay");
        let _ = keep;
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "Delete all data" leaves nothing on disk, spreadsheet tables included.
    #[test]
    fn erase_all_leaves_nothing_on_disk() {
        let dir = std::env::temp_dir().join(format!("efitra-erase-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        let db = Database::closed();
        db.open_plain(&path).unwrap();
        let store = VectorStore::offline(db.clone());
        store.init_tables().unwrap();
        crate::engine::tables::init(&db).unwrap();
        let id = store.add_document("bank.xlsx", "", "Zebraquartz4711 statement", None, None, None).unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TABLE sheet_0a1b2c (__row INTEGER, payee TEXT);
                 INSERT INTO sheet_0a1b2c VALUES (2, 'Plumvexing Ltd');",
            )
            .map_err(|e| e.to_string())?;
            c.execute(
                "INSERT INTO document_tables VALUES (?1, 0, 'Sheet1', 'sheet_0a1b2c', '[]', 1, 1, 1)",
                [&id],
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();
        db.execute("INSERT INTO settings (key, value) VALUES ('k', 'Quillmarrow')", &[]).unwrap();
        let on_disk = |word: &str| {
            ["test.db", "test.db-wal"].iter().any(|f| {
                let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
                bytes.windows(word.len()).any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
            })
        };
        assert!(on_disk("Plumvexing"), "the test must see the sheet before");
        db.erase_all().unwrap();
        for word in ["Zebraquartz4711", "Plumvexing", "Quillmarrow"] {
            assert!(!on_disk(word), "{word} is still on disk after Delete all data");
        }
        let left = db
            .query_rows("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'sheet_%'", &[])
            .unwrap();
        assert!(left.is_empty(), "spreadsheet tables are dropped");
        // The app keeps working on the empty file.
        store.add_document("next.txt", "", "A new start.", None, None, None).unwrap();
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chat_only_files_belong_to_their_chat() {
        let store = store();
        let a = store.add_document("a.txt", "", "The rent is 920 euros a month.", None, None, Some("chat-1")).unwrap();
        let b = store.add_document("b.txt", "", "The deposit is two months of rent.", None, None, Some("chat-2")).unwrap();
        store.set_chat_only(&a, Some("chat-1")).unwrap();
        assert_eq!(store.chat_only_documents("chat-1").unwrap(), vec![a.clone()]);
        assert!(store.chat_only_documents("chat-2").unwrap().is_empty());
        // Hidden from other chats only.
        assert_eq!(store.hidden_documents("chat-2").unwrap(), vec![a.clone()]);
        assert!(store.hidden_documents("chat-1").unwrap().is_empty());
        let listed = store.list_documents().unwrap();
        assert_eq!(listed.iter().find(|d| d["id"] == a.as_str()).unwrap()["chat_only"], "chat-1");
        assert!(listed.iter().find(|d| d["id"] == b.as_str()).unwrap()["chat_only"].is_null());
        // "Keep in Efitra": an ordinary file again.
        store.set_chat_only(&a, None).unwrap();
        assert!(store.hidden_documents("chat-2").unwrap().is_empty());
    }

    #[test]
    fn paused_documents_wait_until_resumed() {
        let store = store();
        let a = store.add_document("a.txt", "", "The rent is 920 euros a month.", None, None, None).unwrap();
        let b = store.add_document("b.txt", "", "The deposit is two months of rent.", None, None, None).unwrap();
        store.set_paused(&[a.clone()], true).unwrap();
        let (ids, left, _) = store.waiting_for_vectors().unwrap();
        assert_eq!(ids, vec![b.clone()]);
        assert_eq!(left, 1);
        let listed = store.list_documents().unwrap();
        let a_row = listed.iter().find(|d| d["id"] == a.as_str()).unwrap();
        assert_eq!(a_row["paused"], true);
        assert_eq!(a_row["chunks_left"], 1);

        store.set_paused(&[a.clone()], false).unwrap();
        assert_eq!(store.waiting_for_vectors().unwrap().1, 2);
    }

    #[tokio::test]
    async fn keyword_index_follows_deletes_and_catches_up_on_old_chunks() {
        let store = store();
        let doc = store.add_document("a.txt", "", "The rent is 920 euros a month.", None, None, None).unwrap();
        store.delete_document(&doc).unwrap();
        assert!(store.search("rent", 5, None).await.unwrap().is_empty());

        // A database from before the keyword index: chunks but no index rows.
        add_chunk(&store, "old", "The deposit is two months of rent.", &[0.1; 768]);
        store.db.execute("DELETE FROM document_chunks_fts", &[]).unwrap();
        assert!(store.search("deposit", 5, None).await.unwrap().is_empty());
        store.init_tables().unwrap();
        assert_eq!(store.search("deposit", 5, None).await.unwrap()[0].id, "old");
    }

    #[test]
    fn documents_list_the_chats_that_used_them() {
        let store = store();
        let doc = store.add_document("a.txt", "", "The rent is 920 euros a month.", None, None, Some("chat-a")).unwrap();
        // Picked into a second chat from the Documents page.
        store.select_document("chat-b", &doc).unwrap();
        let used = |store: &VectorStore| {
            let mut ids: Vec<String> = serde_json::from_value(store.list_documents().unwrap()[0]["used_in"].clone()).unwrap();
            ids.sort();
            ids
        };
        // Selected but no message sent yet: not used.
        assert!(used(&store).is_empty());
        store.mark_used("chat-a", &store.selected_document_ids("chat-a").unwrap()).unwrap();
        store.mark_used("chat-b", &store.selected_document_ids("chat-b").unwrap()).unwrap();
        assert_eq!(used(&store), ["chat-a", "chat-b"]);
        // Unticking keeps it listed; deleting the document removes it.
        store.deselect_document("chat-a", &doc).unwrap();
        assert_eq!(used(&store), ["chat-a", "chat-b"]);
        store.delete_document(&doc).unwrap();
        assert!(store.list_documents().unwrap().is_empty());
        let left: i64 = store
            .db
            .with_conn(|c| c.query_row("SELECT COUNT(*) FROM conversation_documents_used", [], |r| r.get(0)).map_err(|e| e.to_string()))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn used_starts_from_the_selection_once() {
        let db = Database::in_memory();
        let store = VectorStore::offline(db.clone());
        // A database from before the used list: only the selection.
        db.execute(
            "CREATE TABLE conversation_documents (conversation_id TEXT NOT NULL, document_id TEXT NOT NULL, PRIMARY KEY (conversation_id, document_id))",
            &[],
        )
        .unwrap();
        db.execute("INSERT INTO conversation_documents VALUES ('chat-a', 'doc-1')", &[]).unwrap();
        store.init_tables().unwrap();
        // Later runs don't copy the selection again.
        store.select_document("chat-b", "doc-1").unwrap();
        store.init_tables().unwrap();
        let rows: Vec<String> = db
            .with_conn(|c| {
                let mut s = c.prepare("SELECT conversation_id FROM conversation_documents_used").map_err(|e| e.to_string())?;
                let r = s.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.filter_map(|r| r.ok()).collect();
                Ok(r)
            })
            .unwrap();
        assert_eq!(rows, ["chat-a"]);
    }

    #[tokio::test]
    async fn fresh_install_just_records_the_model() {
        let store = store();
        store.migrate_embeddings().await.unwrap();
        assert_eq!(stored_model(&store).as_deref(), Some(EMBEDDING_INDEX));
    }

    #[tokio::test]
    async fn old_index_is_rebuilt_with_the_new_model() {
        if super::super::models::model_path(EMBEDDING_MODEL).is_none() || !super::super::llama::installed() {
            eprintln!("skipped: {} or the llama.cpp runtime isn't installed", EMBEDDING_MODEL);
            return;
        }
        let store = VectorStore::new(Database::in_memory());
        store.init_tables().unwrap();
        add_chunk(&store, "a", "The rent is 920 euros a month.", &[0.1; 768]);
        add_chunk(&store, "b", "Le chat dort sur le canapé.", &[0.2; 768]);
        store.migrate_embeddings().await.unwrap();
        assert_eq!(stored_model(&store).as_deref(), Some(EMBEDDING_INDEX));
        let cleared = store
            .db
            .query_rows("SELECT CAST(COUNT(*) AS TEXT) AS n FROM document_chunks WHERE embedding IS NULL", &[])
            .unwrap();
        assert_eq!(cleared[0]["n"].as_str(), Some("2"));

        assert_eq!(store.fill_missing_embeddings().await.unwrap(), 2);
        let dims = store.db.query_rows("SELECT DISTINCT CAST(length(embedding) AS TEXT) AS n FROM document_chunks", &[]).unwrap();
        assert_eq!(dims.len(), 1);
        assert_eq!(dims[0]["n"].as_str(), Some("4096")); // 1024 floats

        // Running again changes nothing.
        store.migrate_embeddings().await.unwrap();
        assert_eq!(store.fill_missing_embeddings().await.unwrap(), 0);

        // And search finds the right chunk with the new vectors.
        let hits = store.search("how much is the monthly rent?", 1, None).await.unwrap();
        assert_eq!(hits[0].id, "a");
    }
}
