use crate::engine::chat::ChatEngine;
use crate::engine::db::Database;
use crate::engine::tools::{BoxFuture, ToolDefinition, ToolHandler};
use crate::engine::vector::{bytes_to_embedding, cosine_similarity, VectorStore};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const MIGRATION_V1: &str = "
    CREATE TABLE IF NOT EXISTS journal_entries (
        id TEXT PRIMARY KEY,
        content TEXT NOT NULL,
        tags TEXT DEFAULT '[]',
        created_at TEXT NOT NULL DEFAULT (datetime('now')),
        updated_at TEXT NOT NULL DEFAULT (datetime('now'))
    );
    CREATE INDEX IF NOT EXISTS idx_journal_created ON journal_entries(created_at);
    CREATE INDEX IF NOT EXISTS idx_journal_content ON journal_entries(content);
";

// v2: the journal is the user's own writing, kept verbatim for years.
// - `source` records who wrote an entry ('user' today; 'imported' / 'ai'
//   reserved). It can't be reconstructed later, so it's stored from day one.
// - Editing never overwrites: the previous text goes to
//   journal_entry_versions first.
// - `embedding` powers search by meaning (same local model as documents).
const MIGRATION_V2: &str = "
    ALTER TABLE journal_entries ADD COLUMN source TEXT NOT NULL DEFAULT 'user';
    ALTER TABLE journal_entries ADD COLUMN embedding BLOB;
    CREATE TABLE IF NOT EXISTS journal_entry_versions (
        id TEXT PRIMARY KEY,
        entry_id TEXT NOT NULL,
        content TEXT NOT NULL,
        tags TEXT DEFAULT '[]',
        saved_at TEXT NOT NULL DEFAULT (datetime('now'))
    );
    CREATE INDEX IF NOT EXISTS idx_journal_versions_entry ON journal_entry_versions(entry_id);
";

// v3: several journals (e.g. "Private", "Philosophy", "Sport") and a title
// per entry. Everything written before this goes into "Private".
const MIGRATION_V3: &str = "
    CREATE TABLE IF NOT EXISTS journals (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        created_at TEXT NOT NULL DEFAULT (datetime('now'))
    );
    INSERT OR IGNORE INTO journals (id, name) VALUES ('private', 'Private');
    ALTER TABLE journal_entries ADD COLUMN journal_id TEXT NOT NULL DEFAULT 'private';
    ALTER TABLE journal_entries ADD COLUMN title TEXT NOT NULL DEFAULT '';
    ALTER TABLE journal_entry_versions ADD COLUMN title TEXT NOT NULL DEFAULT '';
    CREATE INDEX IF NOT EXISTS idx_journal_entries_journal ON journal_entries(journal_id);
";

// v4: highlighted passages, stored as character ranges over `content`
// (UTF-16 offsets, as the editor sees them). Versions keep them too.
const MIGRATION_V4: &str = "
    ALTER TABLE journal_entries ADD COLUMN highlights TEXT NOT NULL DEFAULT '[]';
    ALTER TABLE journal_entry_versions ADD COLUMN highlights TEXT NOT NULL DEFAULT '[]';
";

// v5: where an AI-drafted entry came from. `source` is 'ai' for a draft
// saved as the model wrote it, 'ai_edited' once the user changed its text.
// The chat title is copied at save time so the label survives the chat
// being renamed or deleted; documents are referenced, never copied.
const MIGRATION_V5: &str = "
    ALTER TABLE journal_entries ADD COLUMN source_conversation_id TEXT;
    ALTER TABLE journal_entries ADD COLUMN source_conversation_title TEXT NOT NULL DEFAULT '';
    ALTER TABLE journal_entries ADD COLUMN source_documents TEXT NOT NULL DEFAULT '[]';
    ALTER TABLE journal_entries ADD COLUMN source_model TEXT NOT NULL DEFAULT '';
";

// The model can read the journal but never write to it — entries are only
// ever saved by the user on the Journal page (AI drafts of a chat included:
// the user reviews and saves them). Journal tools only run in the local
// tool loop (Closed mode); nothing here is sent to a cloud model.
const MODULE_PROMPT: &str = "\
The user keeps private journals in Efitra (they may have several, e.g. \
one per topic), written in their own words. Only when they ask about their journal, use search_journal to find entries by topic or \
meaning, and journal_entries_between for a time period. Quote or summarize what they wrote and \
mention when they wrote it and in which journal. Entries with written_by 'ai' were drafted \
from a chat and reviewed by the user — say so when it matters. You cannot add or change \
journal entries — if the user wants to save something, tell them to use \"Save to journal\" \
under the chat, or to write it on the Journal page.";

/// Instructions for drafting a journal entry from a chat. Dates, amounts
/// and names must be copied, never worked out, because the user relies on
/// them years later and a small local model gets arithmetic wrong.
const DRAFT_PROMPT: &str = "\
You turn a conversation into a short private journal entry for the user, written in the \
first person as the user (\"I\"). The user will read it again in a year, so it must \
say what the conversation was about and what it established, not how it went. Write the \
title and every item in the language the user wrote in: a French conversation gets a \
French entry, never a translation. The examples below are in English only to show the shape.

Answer with one JSON object and nothing else, with the keys in this order. Every list \
item is a plain text string.
- language: the two-letter code of the language the user wrote in (\"en\", \"fr\", \"es\", ...).
- kind: \"task\" if the conversation was about a document, a task or a practical matter \
(taxes, health, insurance, paperwork, money, a plan), \"reflection\" if it was personal or \
reflective (feelings, ideas, creative work).
- title: at most eight words, naming the subject.
- summary: one to three sentences saying what the conversation was about: the question or \
goal, and the document or topic it concerned. For a reflection leave it empty.
- key_facts: the answers, findings and decisions the conversation produced, one short \
statement each, with every name, number and identifier copied exactly, including values \
read from a document. State each as a fact (\"My name on the passport is ...\"), never \
\"the assistant said\".
- dates: key dates and deadlines, each as \"<date>: <what it is for>\". Empty if none.
- next_steps: what the user still plans or needs to do, as a plan in the language of the \
conversation (\"I will ...\", \"Je vais ...\"). Empty if none.
- reflection: for a reflection only, one or two short paragraphs with the main thoughts and \
insights, in your own words: don't copy the chat line by line or keep filler like \"yeah\". \
Empty for a task. For a reflection, leave the other lists empty.

Example 1, a question about a document (the content is made up):
{\"language\": \"en\", \"kind\": \"task\", \"title\": \"Name on my passport\", \
\"summary\": \"I asked what name is printed on my passport and when it expires.\", \
\"key_facts\": [\"My name on the passport is Anna Maria Berg\", \"The passport number is X1234567\"], \
\"dates\": [\"3 May 2031: passport expires\"], \"next_steps\": [], \"reflection\": \"\"}

Example 2, a practical matter:
{\"language\": \"en\", \"kind\": \"task\", \"title\": \"Car insurance renewal\", \
\"summary\": \"I went through the renewal offer from my insurer to decide whether to keep it.\", \
\"key_facts\": [\"The renewal price is 612 EUR a year\"], \
\"dates\": [\"30 June: renewal deadline\"], \"next_steps\": [\"I will compare two other quotes\"], \
\"reflection\": \"\"}

Rules:
- Write as the user, in the first person (\"I\"), never \"the user\".
- Copy dates, amounts, reference numbers and names exactly as they appear in the \
conversation. Never calculate, convert, complete or guess one: don't add a year that \
wasn't written. If a date is unclear, leave it out.
- Only include what the conversation actually says. Do not add advice or facts of your own.
- Match the length to the conversation: a quick question needs a summary and one or two \
key facts, nothing more. Leave a list empty rather than inventing items to fill it.";

/// The JSON lists of a task draft, in the order their sections appear (the
/// summary comes first, as a plain paragraph with no heading).
const DRAFT_FIELDS: [&str; 3] = ["key_facts", "dates", "next_steps"];

/// Section headings for `DRAFT_FIELDS` plus a final "Documents" one, in the
/// language the model says the chat was in (English for anything else).
/// "Documents" isn't asked of the model: it's filled with the real names of
/// the files attached to the chat (the model described them instead of
/// naming them, e.g. "form for marriage certificates").
fn draft_headings(language: &str) -> [&'static str; 4] {
    match language.trim().to_lowercase().get(..2) {
        Some("fr") => ["Faits clés", "Dates et échéances clés", "Prochaines étapes", "Documents"],
        Some("es") => ["Datos clave", "Fechas y plazos clave", "Próximos pasos", "Documentos"],
        Some("de") => ["Wichtige Fakten", "Wichtige Termine und Fristen", "Nächste Schritte", "Dokumente"],
        Some("it") => ["Fatti chiave", "Date e scadenze chiave", "Prossimi passi", "Documenti"],
        Some("pt") => ["Pontos-chave", "Datas e prazos importantes", "Próximos passos", "Documentos"],
        Some("nl") => ["Belangrijke feiten", "Belangrijke datums en deadlines", "Volgende stappen", "Documenten"],
        Some("pl") => ["Kluczowe fakty", "Ważne daty i terminy", "Następne kroki", "Dokumenty"],
        Some("tr") => ["Önemli bilgiler", "Önemli tarihler ve son tarihler", "Sonraki adımlar", "Belgeler"],
        Some("ru") => ["Ключевые факты", "Важные даты и сроки", "Следующие шаги", "Документы"],
        Some("zh") => ["关键事实", "重要日期和截止日期", "后续步骤", "文档"],
        Some("ja") => ["重要な事実", "重要な日付と期限", "次のステップ", "資料"],
        Some("ko") => ["핵심 사항", "주요 날짜 및 마감일", "다음 단계", "문서"],
        _ => ["Key facts", "Key dates and deadlines", "Next steps", "Documents"],
    }
}

/// The English name of a language the user can choose for journal entries
/// (the list in src/lib/journalLanguage.ts), or None for any other code.
fn language_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "en" => "English",
        "fr" => "French",
        "es" => "Spanish",
        "de" => "German",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "tr" => "Turkish",
        "ru" => "Russian",
        "zh" => "Simplified Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        _ => return None,
    })
}

fn draft_schema() -> serde_json::Value {
    let list = serde_json::json!({ "type": "array", "items": { "type": "string" } });
    serde_json::json!({
        "type": "object",
        "properties": {
            "language": { "type": "string" },
            "kind": { "type": "string", "enum": ["task", "reflection"] },
            "title": { "type": "string" },
            "summary": { "type": "string" },
            "key_facts": list,
            "dates": list,
            "next_steps": list,
            "reflection": { "type": "string" }
        },
        "required": ["language", "kind", "title", "summary", "key_facts", "dates", "next_steps", "reflection"]
    })
}

/// A list item as text. Ollama (before llama.cpp) didn't enforce the schema
/// when thinking was off, so an item sometimes came back as {"date": ...,
/// "what": ...}; kept in case a model still does.
fn item_text(item: &serde_json::Value) -> Option<String> {
    let text = match item {
        serde_json::Value::String(s) => s.trim().to_string(),
        serde_json::Value::Object(map) => map
            .values()
            .filter_map(|v| v.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(": "),
        _ => String::new(),
    };
    (!text.is_empty()).then_some(text)
}

/// Tokens kept for the draft the model writes (summary, key facts, JSON).
const DRAFT_ANSWER_TOKENS: usize = 2_000;

const SIMILARITY_THRESHOLD: f32 = 0.3;

/// How far below the best meaning match an entry found only by meaning may
/// score and still be shown.
const MEANING_MARGIN: f32 = 0.08;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Highlight {
    pub start: u32,
    pub end: u32,
    pub color: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DocRef {
    pub id: String,
    pub filename: String,
}

/// Sent with an entry that started as an AI draft of a chat.
#[derive(Deserialize, Clone, Debug)]
pub struct DraftOrigin {
    pub conversation_id: Option<String>,
    pub conversation_title: String,
    pub documents: Vec<DocRef>,
    pub model: String,
    /// The draft exactly as the model wrote it, to tell whether the user
    /// changed it before saving.
    pub original_content: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct ChatLine {
    pub role: String,
    pub content: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatDraft {
    pub title: String,
    pub content: String,
    /// True when the chat was too long and only its latest part was used.
    pub truncated: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct JournalEntry {
    pub id: String,
    pub journal_id: String,
    pub journal_name: String,
    pub title: String,
    pub content: String,
    pub highlights: Vec<Highlight>,
    pub source: String,
    pub source_conversation_id: Option<String>,
    pub source_conversation_title: String,
    pub source_documents: Vec<DocRef>,
    pub source_model: String,
    pub created_at: String,
    pub updated_at: String,
    /// How many earlier versions were kept from edits.
    pub version_count: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct JournalBook {
    pub id: String,
    pub name: String,
    pub created_at: String,
    pub entry_count: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct JournalHit {
    #[serde(flatten)]
    pub entry: JournalEntry,
    pub score: f32,
}

// Column 2 (tags) is no longer used. It stays in the table so old
// databases need no change, and is still selected to keep the indexes.
const ENTRY_COLUMNS: &str = "e.id, e.content, e.tags, e.source, e.created_at, e.updated_at, \
     (SELECT COUNT(*) FROM journal_entry_versions v WHERE v.entry_id = e.id), \
     e.journal_id, COALESCE((SELECT name FROM journals j WHERE j.id = e.journal_id), ''), e.title, \
     e.highlights, e.source_conversation_id, e.source_conversation_title, e.source_documents, \
     e.source_model";

fn row_to_entry(row: &rusqlite::Row) -> rusqlite::Result<JournalEntry> {
    Ok(JournalEntry {
        id: row.get(0)?,
        content: row.get(1)?,
        source: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
        version_count: row.get(6)?,
        journal_id: row.get(7)?,
        journal_name: row.get(8)?,
        title: row.get(9)?,
        highlights: serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or_default(),
        source_conversation_id: row.get(11)?,
        source_conversation_title: row.get(12)?,
        source_documents: serde_json::from_str(&row.get::<_, String>(13)?).unwrap_or_default(),
        source_model: row.get(14)?,
    })
}

#[derive(Clone)]
pub struct Journal {
    db: Database,
    vector: VectorStore,
    /// Set while missing vectors are being filled in the background, so a
    /// search doesn't start a second round.
    backfilling: Arc<AtomicBool>,
}

impl Journal {
    pub fn new(db: Database, vector: VectorStore) -> Self {
        Self { db, vector, backfilling: Arc::new(AtomicBool::new(false)) }
    }

    fn query(&self, where_sql: &str, params: &[&dyn rusqlite::types::ToSql]) -> Result<Vec<JournalEntry>, String> {
        let sql = format!(
            "SELECT {} FROM journal_entries e {} ORDER BY e.created_at DESC",
            ENTRY_COLUMNS, where_sql
        );
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params, row_to_entry)
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
    }

    pub fn list(&self) -> Result<Vec<JournalEntry>, String> {
        self.query("", &[])
    }

    fn list_in(&self, journal_id: &str) -> Result<Vec<JournalEntry>, String> {
        self.query("WHERE e.journal_id = ?1", &[&journal_id as &dyn rusqlite::types::ToSql])
    }

    pub fn journals(&self) -> Result<Vec<JournalBook>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT j.id, j.name, j.created_at, \
                     (SELECT COUNT(*) FROM journal_entries e WHERE e.journal_id = j.id) \
                     FROM journals j ORDER BY j.created_at, j.name",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(JournalBook {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        created_at: row.get(2)?,
                        entry_count: row.get(3)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
    }

    fn journal_name(&self, id: &str) -> Result<String, String> {
        self.journals()?
            .into_iter()
            .find(|j| j.id == id)
            .map(|j| j.name)
            .ok_or_else(|| "Journal not found".to_string())
    }

    pub fn create_journal(&self, name: &str) -> Result<JournalBook, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the journal a name".to_string());
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.db.execute(
            "INSERT INTO journals (id, name) VALUES (?1, ?2)",
            &[&id as &dyn rusqlite::types::ToSql, &name],
        )?;
        self.journals()?
            .into_iter()
            .find(|j| j.id == id)
            .ok_or_else(|| "Journal not found".to_string())
    }

    pub fn rename_journal(&self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the journal a name".to_string());
        }
        self.db.execute(
            "UPDATE journals SET name = ?1 WHERE id = ?2",
            &[&name as &dyn rusqlite::types::ToSql, &id],
        )?;
        Ok(())
    }

    /// Deletes the journal and every entry in it, history included.
    pub fn delete_journal(&self, id: &str) -> Result<(), String> {
        self.db.execute(
            "DELETE FROM journal_entry_versions WHERE entry_id IN \
             (SELECT id FROM journal_entries WHERE journal_id = ?1)",
            &[&id as &dyn rusqlite::types::ToSql],
        )?;
        self.db.execute(
            "DELETE FROM journal_entries WHERE journal_id = ?1",
            &[&id as &dyn rusqlite::types::ToSql],
        )?;
        self.db.execute(
            "DELETE FROM journals WHERE id = ?1",
            &[&id as &dyn rusqlite::types::ToSql],
        )?;
        Ok(())
    }

    fn get(&self, id: &str) -> Result<JournalEntry, String> {
        self.query("WHERE e.id = ?1", &[&id as &dyn rusqlite::types::ToSql])?
            .into_iter()
            .next()
            .ok_or_else(|| "Journal page not found".to_string())
    }

    /// Dates are inclusive, `YYYY-MM-DD`.
    pub fn between(&self, from: &str, to: &str) -> Result<Vec<JournalEntry>, String> {
        self.query(
            "WHERE date(e.created_at) >= date(?1) AND date(e.created_at) <= date(?2)",
            &[&from as &dyn rusqlite::types::ToSql, &to],
        )
    }

    pub async fn create(
        &self,
        journal_id: &str,
        title: &str,
        content: &str,
        highlights: &[Highlight],
        origin: Option<&DraftOrigin>,
    ) -> Result<JournalEntry, String> {
        if content.trim().is_empty() {
            return Err("The page is empty".to_string());
        }
        self.journal_name(journal_id)?;
        let hl_json = serde_json::to_string(highlights).map_err(|e| e.to_string())?;
        let id = uuid::Uuid::new_v4().to_string();
        let title = title.trim();
        let source = match origin {
            None => "user",
            Some(o) if o.original_content.trim() == content.trim() => "ai",
            Some(_) => "ai_edited",
        };
        let conv_id = origin.and_then(|o| o.conversation_id.clone());
        let conv_title = origin.map(|o| o.conversation_title.trim().to_string()).unwrap_or_default();
        let docs_json = serde_json::to_string(&origin.map(|o| o.documents.clone()).unwrap_or_default())
            .map_err(|e| e.to_string())?;
        let model = origin.map(|o| o.model.clone()).unwrap_or_default();
        self.db.execute(
            "INSERT INTO journal_entries (id, journal_id, title, content, highlights, source, \
             source_conversation_id, source_conversation_title, source_documents, source_model) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            &[
                &id as &dyn rusqlite::types::ToSql,
                &journal_id,
                &title,
                &content,
                &hl_json,
                &source,
                &conv_id,
                &conv_title,
                &docs_json,
                &model,
            ],
        )?;
        self.embed_entry(&id, content).await;
        self.get(&id)
    }

    pub async fn update(
        &self,
        id: &str,
        title: &str,
        content: &str,
        highlights: &[Highlight],
    ) -> Result<JournalEntry, String> {
        if content.trim().is_empty() {
            return Err("The page is empty".to_string());
        }
        let current = self.get(id)?;
        let title = title.trim();
        if current.content == content
            && current.title == title
            && current.highlights == highlights
        {
            return Ok(current);
        }
        // Keep what was there before — the user's words are never lost to an edit.
        let old_hl = serde_json::to_string(&current.highlights).map_err(|e| e.to_string())?;
        let version_id = uuid::Uuid::new_v4().to_string();
        self.db.execute(
            "INSERT INTO journal_entry_versions (id, entry_id, title, content, highlights) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            &[&version_id as &dyn rusqlite::types::ToSql, &id, &current.title, &current.content, &old_hl],
        )?;
        let hl_json = serde_json::to_string(highlights).map_err(|e| e.to_string())?;
        self.db.execute(
            "UPDATE journal_entries SET title = ?1, content = ?2, highlights = ?3, \
             updated_at = datetime('now') WHERE id = ?4",
            &[&title as &dyn rusqlite::types::ToSql, &content, &hl_json, &id],
        )?;
        if current.content != content {
            // An AI draft the user rewrites is no longer the model's words alone.
            if current.source == "ai" {
                self.db.execute(
                    "UPDATE journal_entries SET source = 'ai_edited' WHERE id = ?1",
                    &[&id as &dyn rusqlite::types::ToSql],
                )?;
            }
            self.db.execute(
                "UPDATE journal_entries SET embedding = NULL WHERE id = ?1",
                &[&id as &dyn rusqlite::types::ToSql],
            )?;
            self.embed_entry(id, content).await;
        }
        self.get(id)
    }

    /// Deleting is a real delete, history included — the user asked for it gone.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        self.db.execute(
            "DELETE FROM journal_entry_versions WHERE entry_id = ?1",
            &[&id as &dyn rusqlite::types::ToSql],
        )?;
        self.db.execute(
            "DELETE FROM journal_entries WHERE id = ?1",
            &[&id as &dyn rusqlite::types::ToSql],
        )?;
        Ok(())
    }

    /// Best-effort: if the embedding model isn't available the entry is
    /// still saved, and search() fills in missing embeddings later.
    async fn embed_entry(&self, id: &str, content: &str) {
        if let Ok(mut embs) = self.vector.embed_text(&[content.to_string()]).await {
            if let Some(emb) = embs.pop() {
                let bytes: Vec<u8> = emb.iter().flat_map(|f| f.to_le_bytes()).collect();
                let _ = self.db.execute(
                    "UPDATE journal_entries SET embedding = ?1 WHERE id = ?2",
                    &[&bytes as &dyn rusqlite::types::ToSql, &id],
                );
            }
        }
    }

    /// Every entry's vector, by entry id (entries without one are left out).
    fn embeddings(&self) -> Result<HashMap<String, Vec<f32>>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, embedding FROM journal_entries WHERE length(embedding) > 0")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, bytes_to_embedding(&row.get::<_, Vec<u8>>(1)?))))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<HashMap<_, _>, _>>().map_err(|e| e.to_string())
        })
    }

    /// Entries that have no vector yet, as (id, content).
    fn missing_embeddings(&self) -> Result<Vec<(String, String)>, String> {
        self.db.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT id, content FROM journal_entries WHERE embedding IS NULL OR length(embedding) = 0")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
    }

    /// Embeds entries that have no vector yet: saved while the embedding
    /// model was unavailable, or cleared after the model changed.
    pub async fn backfill_embeddings(&self) -> Result<(), String> {
        for (id, content) in self.missing_embeddings()? {
            self.embed_entry(&id, &content).await;
        }
        Ok(())
    }

    /// Search by meaning; falls back to plain text matching if the local
    /// embedding model isn't available. Entries still without a vector are
    /// found by their words this time, and embedded in the background for
    /// the next search.
    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<JournalHit>, String> {
        let query_emb = self
            .vector
            .embed_text(&[query.to_string()])
            .await
            .ok()
            .and_then(|mut v| v.pop());

        let journal = self.clone();
        let with_vectors = query_emb.is_some();
        let (entries, embs, missing) = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let embs = if with_vectors { journal.embeddings()? } else { HashMap::new() };
            Ok((journal.list()?, embs, journal.missing_embeddings().map(|m| !m.is_empty()).unwrap_or(false)))
        })
        .await
        .map_err(|e| e.to_string())??;

        if missing && !self.backfilling.swap(true, Ordering::SeqCst) {
            let journal = self.clone();
            tokio::spawn(async move {
                if let Err(e) = journal.backfill_embeddings().await {
                    eprintln!("Journal re-embedding paused: {}", e);
                }
                journal.backfilling.store(false, Ordering::SeqCst);
            });
        }

        let scored: Vec<(JournalEntry, bool, Option<f32>)> = entries
            .into_iter()
            .map(|e| {
                let words = contains_words(&e, query);
                let meaning = query_emb.as_ref().and_then(|q| Some(cosine_similarity(q, embs.get(&e.id)?)));
                (e, words, meaning)
            })
            .collect();
        Ok(rank_hits(scored, limit))
    }

    /// One journal as Markdown, oldest first — the user's own copy,
    /// readable without Efitra.
    pub fn export_markdown(&self, journal_id: &str) -> Result<String, String> {
        let name = self.journal_name(journal_id)?;
        let mut entries = self.list_in(journal_id)?;
        entries.reverse();
        let mut md = format!("# {}\n\nExported from Efitra. Times are UTC.\n", name);
        for e in entries {
            if e.title.is_empty() {
                md.push_str(&format!("\n---\n\n## {}\n\n", e.created_at));
            } else {
                md.push_str(&format!("\n---\n\n## {}\n\n_{}_\n\n", e.title, e.created_at));
            }
            if let Some(label) = origin_label(&e) {
                md.push_str(&format!("_{}_\n\n", label));
            }
            if e.updated_at != e.created_at {
                md.push_str(&format!("_Last edited {}_\n\n", e.updated_at));
            }
            md.push_str(e.content.trim_end());
            md.push('\n');
        }
        Ok(md)
    }
}

/// Whether every word of the query is in the entry: its title, text
/// or journal name, ignoring case.
fn contains_words(e: &JournalEntry, query: &str) -> bool {
    let hay = format!(
        "{}\n{}\n{}",
        e.title,
        e.content,
        e.journal_name
    )
    .to_lowercase();
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    !words.is_empty() && words.iter().all(|w| hay.contains(w.as_str()))
}

/// Entries holding the query's words come first. An entry found only by
/// meaning is shown only when it scores close to the best meaning match:
/// a short query like "finance" scores every entry a little, so a fixed
/// floor alone lets unrelated entries in.
fn rank_hits(scored: Vec<(JournalEntry, bool, Option<f32>)>, limit: usize) -> Vec<JournalHit> {
    let best = scored
        .iter()
        .filter_map(|(_, _, m)| *m)
        .fold(f32::MIN, f32::max);
    let mut hits: Vec<JournalHit> = scored
        .into_iter()
        .filter_map(|(entry, words, meaning)| {
            let m = meaning.unwrap_or(0.0);
            if words {
                Some(JournalHit { entry, score: 1.0 + m })
            } else if m >= SIMILARITY_THRESHOLD && m >= best - MEANING_MARGIN {
                Some(JournalHit { entry, score: m })
            } else {
                None
            }
        })
        .collect();
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    hits.truncate(limit);
    hits
}

/// `Drafted by AI from chat "…", edited by you` — None for the user's own entries.
fn origin_label(e: &JournalEntry) -> Option<String> {
    if !e.source.starts_with("ai") {
        return None;
    }
    let mut label = if e.source_conversation_title.is_empty() {
        "Drafted by AI from a chat".to_string()
    } else {
        format!("Drafted by AI from chat \"{}\"", e.source_conversation_title)
    };
    if e.source == "ai_edited" {
        label.push_str(", edited by you");
    }
    if !e.source_documents.is_empty() {
        let names: Vec<&str> = e.source_documents.iter().map(|d| d.filename.as_str()).collect();
        label.push_str(&format!(". Documents: {}", names.join(", ")));
    }
    Some(label)
}

/// Drafts a journal entry from a chat on the user's local model. The draft
/// is only returned — the user reviews and saves it on the Journal page.
/// The chat is passed in as the window shows it: what the user sees is
/// what the entry is drafted from.
/// `num_ctx` is the chat's context size: using the same one avoids a model
/// reload, and the chat is drafted from as much of its end as fits.
pub async fn draft_from_chat(
    lines: &[ChatLine],
    model: &str,
    num_ctx: u32,
    documents: &[String],
    language: Option<&str>,
    mut on_progress: impl FnMut(&str, &str),
) -> Result<ChatDraft, String> {
    if model.trim().is_empty() {
        return Err("No local model selected".to_string());
    }
    let turns: Vec<String> = lines
        .iter()
        .filter(|l| (l.role == "user" || l.role == "assistant") && !l.content.trim().is_empty())
        .map(|l| format!("{}: {}", if l.role == "user" { "User" } else { "Assistant" }, l.content.trim()))
        .collect();
    if turns.is_empty() {
        return Err("This chat is empty".to_string());
    }
    use crate::engine::context;
    let draft_max_chars = context::chars(
        (num_ctx as usize).saturating_sub(context::tokens(DRAFT_PROMPT.len()) + DRAFT_ANSWER_TOKENS),
    )
    .max(2_000);
    // Keep the most recent turns that fit.
    let mut kept: Vec<&str> = Vec::new();
    let mut size = 0;
    for t in turns.iter().rev() {
        if size + t.len() > draft_max_chars && !kept.is_empty() {
            break;
        }
        size += t.len();
        kept.push(t);
    }
    let truncated = kept.len() < turns.len();
    kept.reverse();
    let mut transcript = kept.join("\n\n");
    if transcript.len() > draft_max_chars {
        // A single huge turn: keep its end.
        let mut cut = transcript.len() - draft_max_chars;
        while !transcript.is_char_boundary(cut) {
            cut += 1;
        }
        transcript = transcript[cut..].to_string();
    }

    let mut llm = crate::engine::llm::LocalClient::new();
    llm.model = model.to_string();
    llm.num_ctx = Some(num_ctx);
    // Thinking made drafts take minutes on a 4B model; the JSON schema
    // keeps the structure without it.
    llm.think = Some(false);
    let mut prompt = DRAFT_PROMPT.to_string();
    // An unknown code is ignored: the entry follows the chat's language.
    let language = language.filter(|code| language_name(code).is_some());
    if let Some(code) = language {
        prompt.push_str(&format!(
            "\n\nThe user chose the entry's language, and this replaces the language rule above: \
write the title and every item in {}, translating what the conversation says if it was in \
another language. Names, numbers and identifiers stay exactly as written. Set language to \"{}\".",
            language_name(code).unwrap_or("English"),
            code
        ));
    }
    let messages = vec![
        crate::engine::llm::Message { role: "system".to_string(), content: prompt },
        crate::engine::llm::Message {
            role: "user".to_string(),
            content: format!("Conversation:\n\n{}", transcript),
        },
    ];
    // The schema isn't enforced without thinking, so an answer now and then
    // can't be read or comes back empty: one retry covers that. The text is
    // streamed, so each piece that arrives is turned into the entry so far
    // and handed to `on_progress` (title, text) while the model is writing.
    for _ in 0..2 {
        let mut raw = String::new();
        let mut last = (String::new(), String::new());
        let out = llm
            .chat_stream_with(&messages, Some(draft_schema()), |piece| {
                raw.push_str(piece);
                if let Some((title, content)) = render_partial(&raw, language) {
                    if (title.as_str(), content.as_str()) != (last.0.as_str(), last.1.as_str()) {
                        on_progress(&title, &content);
                        last = (title, content);
                    }
                }
            })
            .await
            .map_err(|e| e.to_string())?;
        if let Some((title, content)) = render_draft(&out, documents, language) {
            return Ok(ChatDraft { title, content, truncated });
        }
    }
    Err("The model couldn't draft a page from this chat. Try again.".to_string())
}

/// Appends a section as plain text: the heading on its own line, then one
/// "• " line per item. Plain text because the writing page shows the text
/// as-is, so Markdown's "##" and "-" would appear literally.
fn push_section(text: &mut String, heading: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(heading);
    text.push('\n');
    for item in items {
        text.push_str(&format!("• {}\n", item));
    }
}

/// The entry text and title for a parsed model answer. Used for the final
/// answer and, on a half-written one, for the live preview.
fn render_parts(v: &serde_json::Value, documents: &[String], language: Option<&str>) -> (String, String) {
    let headings = draft_headings(language.or(v["language"].as_str()).unwrap_or("en"));
    let mut content = if v["kind"] == "reflection" {
        v["reflection"].as_str().unwrap_or("").trim().to_string()
    } else {
        let mut text = v["summary"].as_str().unwrap_or("").trim().to_string();
        if !text.is_empty() {
            text.push('\n');
        }
        for (field, heading) in DRAFT_FIELDS.iter().zip(headings) {
            let items: Vec<String> = v[field]
                .as_array()
                .map(|a| a.iter().filter_map(item_text).collect())
                .unwrap_or_default();
            push_section(&mut text, heading, &items);
        }
        text
    };
    // Nothing from the model means no entry; the file names alone aren't one.
    if !content.trim().is_empty() && !documents.is_empty() {
        content = content.trim_end().to_string();
        content.push('\n');
        push_section(&mut content, headings[3], documents);
    }
    let title = v["title"].as_str().unwrap_or("").trim().trim_matches(|c| c == '"' || c == '*').to_string();
    (title, content.trim_end().to_string())
}

/// The model's JSON answer as (title, entry text), or None if it's
/// unreadable or empty. `documents` are the attached files' names;
/// `language` is the one the user chose for entries, if any.
fn render_draft(out: &str, documents: &[String], language: Option<&str>) -> Option<(String, String)> {
    let json = &out[out.find('{')?..=out.rfind('}')?];
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let (title, content) = render_parts(&v, documents, language);
    (!content.trim().is_empty()).then_some((title, content))
}

/// The entry so far from a half-written answer, for the live preview. Waits
/// for the language key (or a bit of text) so the section headings don't
/// change language mid-stream. File names are added only to the final draft.
fn render_partial(raw: &str, language: Option<&str>) -> Option<(String, String)> {
    let v = partial_json(raw)?;
    if language.is_none() && v["language"].as_str().is_none() && raw.len() < 200 {
        return None;
    }
    let (title, content) = render_parts(&v, &[], language);
    (!title.is_empty() || !content.is_empty()).then_some((title, content))
}

/// `s` with any open string, key and brackets closed so far as needed.
fn close_json(s: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    let (mut in_str, mut esc) = (false, false);
    for c in s.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else {
            match c {
                '"' => in_str = true,
                '{' | '[' => stack.push(c),
                '}' | ']' => {
                    stack.pop();
                }
                _ => {}
            }
        }
    }
    let mut out = s.to_string();
    if in_str {
        if esc {
            out.pop();
        }
        out.push('"');
    }
    let trimmed = out.trim_end().len();
    out.truncate(trimmed);
    if out.ends_with(':') {
        out.push_str(" null");
    } else if out.ends_with(',') {
        out.pop();
    }
    for open in stack.iter().rev() {
        out.push(if *open == '{' { '}' } else { ']' });
    }
    out
}

/// Reads a JSON object that is still being written. Tries the text as it is
/// with everything closed, then with the half-finished last piece dropped.
fn partial_json(raw: &str) -> Option<serde_json::Value> {
    let s = &raw[raw.find('{')?..];
    if let Ok(v) = serde_json::from_str(&close_json(s)) {
        return Some(v);
    }
    let commas: Vec<usize> = s.match_indices(',').map(|(i, _)| i).collect();
    for &i in commas.iter().rev().take(6) {
        if let Ok(v) = serde_json::from_str(&close_json(&s[..i])) {
            return Some(v);
        }
    }
    None
}

fn entry_for_model(e: &JournalEntry) -> serde_json::Value {
    serde_json::json!({
        "written_by": if e.source.starts_with("ai") { "ai" } else { "user" },
        "documents": e.source_documents.iter().map(|d| &d.filename).collect::<Vec<_>>(),
        "journal": e.journal_name,
        "title": e.title,
        "written_at": e.created_at,
        "text": e.content,
    })
}

/// The journal's tables. Run once the database is open (at launch, or
/// after unlocking when the App lock keeps the key).
pub fn migrate(db: &Database) -> Result<(), String> {
    for (version, sql) in [(1, MIGRATION_V1), (2, MIGRATION_V2), (3, MIGRATION_V3), (4, MIGRATION_V4), (5, MIGRATION_V5)] {
        db.run_module_migration("journal", version, sql)
            .map_err(|e| format!("Journal migration v{version}: {e}"))?;
    }
    Ok(())
}

pub fn register(chat: &mut ChatEngine, journal: Journal) {
    chat.set_module_prompt(MODULE_PROMPT);

    let j = journal.clone();
    chat.tools.register(
        ToolDefinition {
            name: "search_journal".to_string(),
            description: "Search the user's journal by topic or meaning. \
                          Args: {\"query\": \"what to look for\", \"limit\": 5}"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to look for" },
                    "limit": { "type": "integer", "description": "Max results", "default": 5 }
                },
                "required": ["query"]
            }),
        },
        Box::new(move |args: serde_json::Value, _ctx: crate::engine::tools::ToolContext| {
            let j = j.clone();
            Box::pin(async move {
                let query = args["query"].as_str().ok_or("Missing query")?.to_string();
                let limit = args["limit"].as_u64().unwrap_or(5).clamp(1, 20) as usize;
                let hits = j.search(&query, limit).await?;
                let entries: Vec<_> = hits.iter().map(|h| entry_for_model(&h.entry)).collect();
                Ok(serde_json::json!({ "entries": entries, "count": entries.len() }))
            }) as BoxFuture
        }) as ToolHandler,
    );

    let j = journal.clone();
    chat.tools.register(
        ToolDefinition {
            name: "journal_entries_between".to_string(),
            description: "Get the user's journal entries written between two dates (inclusive). \
                          Args: {\"from\": \"YYYY-MM-DD\", \"to\": \"YYYY-MM-DD\"}"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "from": { "type": "string", "description": "Start date, YYYY-MM-DD" },
                    "to": { "type": "string", "description": "End date, YYYY-MM-DD" }
                },
                "required": ["from", "to"]
            }),
        },
        Box::new(move |args: serde_json::Value, _ctx: crate::engine::tools::ToolContext| {
            let j = j.clone();
            Box::pin(async move {
                let from = args["from"].as_str().ok_or("Missing from")?;
                let to = args["to"].as_str().ok_or("Missing to")?;
                let entries: Vec<_> = j.between(from, to)?.iter().map(entry_for_model).collect();
                Ok(serde_json::json!({ "entries": entries, "count": entries.len() }))
            }) as BoxFuture
        }) as ToolHandler,
    );

}

#[cfg(test)]
mod tests {
    fn entry(id: &str, journal: &str, title: &str, content: &str) -> super::JournalEntry {
        super::JournalEntry {
            id: id.into(),
            journal_id: "j".into(),
            journal_name: journal.into(),
            title: title.into(),
            content: content.into(),
            highlights: vec![],
            source: "user".into(),
            source_conversation_id: None,
            source_conversation_title: String::new(),
            source_documents: vec![],
            source_model: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            version_count: 0,
        }
    }

    #[test]
    fn search_drops_weak_meaning_matches() {
        let q = "finance";
        let scored = vec![
            (entry("a", "Finance", "spaceX", "notes"), Some(0.35)),
            (entry("b", "Private", "budget", "my savings plan"), Some(0.58)),
            (entry("c", "Private", "test", "hello"), Some(0.36)),
            (entry("d", "Church", "dons", "Résumé de mes dons"), Some(0.41)),
            (entry("e", "Private", "Bank", "personal finance review"), Some(0.40)),
        ]
        .into_iter()
        .map(|(e, m)| {
            let w = super::contains_words(&e, q);
            (e, w, m)
        })
        .collect();
        let ids: Vec<String> = super::rank_hits(scored, 50).into_iter().map(|h| h.entry.id).collect();
        // Word matches first (e then a), then the strong meaning match.
        assert_eq!(ids, vec!["e", "a", "b"]);
    }

    #[test]
    fn draft_is_plain_text_with_real_file_names() {
        let answer = r#"{"kind": "task", "title": "Marriage certificate",
            "summary": "I prepared the application for a marriage certificate.",
            "key_facts": ["I filled in the application form"],
            "dates": ["12 November: appointment at the town hall"],
            "next_steps": ["I will bring two IDs"], "reflection": ""}"#;
        let (title, content) =
            super::render_draft(answer, &["Demande_acte_mariage.pdf".to_string()], None).unwrap();
        println!("{}\n---\n{}", title, content);
        assert_eq!(title, "Marriage certificate");
        assert_eq!(
            content,
            "I prepared the application for a marriage certificate.\n\n\
             Key facts\n• I filled in the application form\n\n\
             Key dates and deadlines\n• 12 November: appointment at the town hall\n\n\
             Next steps\n• I will bring two IDs\n\n\
             Documents\n• Demande_acte_mariage.pdf"
        );
    }

    #[test]
    fn headings_follow_the_chat_language() {
        let answer = r#"{"language": "fr", "kind": "task", "title": "Acte de mariage",
            "summary": "J'ai préparé le dossier.",
            "key_facts": ["J'ai rempli le formulaire"], "dates": [],
            "next_steps": ["Je vais apporter deux pièces d'identité"], "reflection": ""}"#;
        let (_, content) =
            super::render_draft(answer, &["Demande_acte_mariage.pdf".to_string()], None).unwrap();
        println!("{}", content);
        assert_eq!(
            content,
            "J'ai préparé le dossier.\n\n\
             Faits clés\n• J'ai rempli le formulaire\n\n\
             Prochaines étapes\n• Je vais apporter deux pièces d'identité\n\n\
             Documents\n• Demande_acte_mariage.pdf"
        );
    }

    #[test]
    fn a_quick_question_is_just_a_summary_and_facts() {
        let answer = r#"{"language": "en", "kind": "task", "title": "Name on my passport",
            "summary": "I asked what name is on my passport.",
            "key_facts": ["My name on the passport is Anna Berg"],
            "dates": [], "next_steps": [], "reflection": ""}"#;
        let (_, content) = super::render_draft(answer, &["passport.jpg".to_string()], None).unwrap();
        assert_eq!(
            content,
            "I asked what name is on my passport.\n\n\
             Key facts\n• My name on the passport is Anna Berg\n\n\
             Documents\n• passport.jpg"
        );
    }

    #[test]
    fn file_names_alone_are_not_a_draft() {
        let empty = r#"{"kind": "task", "title": "x", "summary": "", "key_facts": [], "dates": [], "next_steps": [], "reflection": ""}"#;
        assert!(super::render_draft(empty, &["a.pdf".to_string()], None).is_none());
    }

    #[test]
    fn a_half_written_answer_previews_what_is_there() {
        let raw = r#"{"language": "en", "kind": "task", "title": "Name on my pas"#;
        let (title, content) = super::render_partial(raw, None).unwrap();
        assert_eq!(title, "Name on my pas");
        assert_eq!(content, "");

        let raw = r#"{"language": "en", "kind": "task", "title": "Name", "summary": "I asked what na"#;
        assert_eq!(super::render_partial(raw, None).unwrap().1, "I asked what na");

        // Stops in the middle of a key, and in the middle of a list item.
        let raw = r#"{"language": "en", "kind": "task", "title": "T", "summary": "S.", "key_f"#;
        assert_eq!(super::render_partial(raw, None).unwrap().1, "S.");
        let raw = r#"{"language": "en", "kind": "task", "title": "T", "summary": "S.", "key_facts": ["My name is A", "The nu"#;
        assert_eq!(
            super::render_partial(raw, None).unwrap().1,
            "S.\n\nKey facts\n• My name is A\n• The nu"
        );
    }

    #[test]
    fn the_preview_waits_for_the_language() {
        assert!(super::render_partial(r#"{"title": "Hi"#, None).is_none());
    }
}
