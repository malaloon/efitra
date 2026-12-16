use std::collections::HashMap;
use super::context;
use super::db::Database;
use super::llm::{Message, LocalClient};
use super::tables::TABLE_TOOLS;
use super::tools::{ToolCall, ToolContext, ToolRegistry, ToolResult};
use super::vector::VectorStore;
use crate::commands::ChatMessage;
use tauri::Emitter;

// Human-readable phase labels for the frontend's "what's happening" status
// (replaces a plain thinking-dots animation) — keyed by tool name so a
// document search reads as "Searching your documents..." rather than a
// generic "Using a tool...". Falls back to the generic label for tools
// added later that aren't listed here.
fn status_for_tool(tool_name: &str) -> &'static str {
    match tool_name {
        "search_documents" => "Searching your documents",
        "get_document_content" => "Reading the document",
        "list_documents" => "Checking your documents",
        "search_journal" => "Searching your journal",
        "journal_entries_between" => "Reading your journal",
        "describe_table" => "Reading the table",
        "query_table" | "query_sql" => "Computing",
        _ => "Using a tool",
    }
}

fn emit_status(app: Option<&tauri::AppHandle>, status: &str) {
    if let Some(app) = app {
        let _ = app.emit("chat-status", status);
    }
}

// The model may do simple maths (ages, totals, days between dates) but must
// not make up a number. Before this the prompt banned computing anything,
// so the model refused to work out an age from a passport.
const FACTS_RULE: &str = "Never invent numbers, dates or facts: take them from the user's messages, \
     their documents or a tool. Simple arithmetic on those numbers (an age, a total, the days \
     between two dates) is fine, show the numbers you used.";

/// These instructions are in English, so a small model answering in French or
/// Spanish can let an English word slip in (e.g. "titled" before a file name).
const LANGUAGE_RULE: &str = "Write your whole answer in the language of the user's message, \
     never mixing in words from another language.";

/// The document part of the system prompt when the chat has no documents
/// selected. The router reads it too, so it keeps the search tools for
/// questions about the user's files.
const NO_DOCUMENTS_SELECTED: &str = "\n\n[DOCUMENTS]\nNo documents are selected in this chat. \
     Search or read the user's documents only when their message asks about their documents or files. \
     For anything else, answer without them, and never mention documents the user didn't ask about.\n";

/// Today's local date for the system prompt. The model has no clock, so
/// without this it can't answer "how old am I" or "how long ago". Date only,
/// no time: the system prompt is the start of every request, and a value
/// that changes every minute would stop llama.cpp reusing its cached prompt.
pub fn today_line() -> String {
    format!("Today is {}.", chrono::Local::now().format("%A %-d %B %Y"))
}

pub struct ChatEngine {
    pub db: Database,
    pub llm: LocalClient,
    pub tools: ToolRegistry,
    messages: Vec<Message>,
    system_prompt: String,
    conversation_id: String,
    attached_docs: Vec<AttachedDocument>,
    /// Selected documents too big to go in whole: (document id, filename).
    indexed_docs: Vec<(String, String)>,
    /// Page counts of the selected documents, by id (a PDF's real one,
    /// else worked out from the text). Given next to the file name in the
    /// prompt: asked "how many pages", a model that only had passages
    /// guessed from a page number it saw (270 for 356).
    doc_pages: HashMap<String, usize>,
    /// Selected spreadsheets kept as tables: (document id, filename). Not
    /// put in the prompt as text: rows of numbers cost a token per digit
    /// (a 16k context overflowed) and a model can't add them up anyway.
    /// The prompt describes their tables instead (`tables_prompt`), and
    /// numbers come from the table tools.
    table_docs: Vec<(String, String)>,
    /// Those tables' columns, values and ranges (engine::tables::prompt).
    tables_prompt: String,
}

#[derive(Clone)]
pub struct AttachedDocument {
    pub id: String,
    pub filename: String,
    pub content: String,
}

/// A new, empty conversation. Each launch and each "New chat" makes one,
/// so the earlier ones nobody wrote in (no message, no file) are removed:
/// they're never listed and would only pile up.
fn start_conversation(db: &Database) -> String {
    let _ = db.execute(
        "DELETE FROM conversations WHERE \
           NOT EXISTS (SELECT 1 FROM messages m WHERE m.conversation_id = conversations.id) \
           AND NOT EXISTS (SELECT 1 FROM conversation_documents d WHERE d.conversation_id = conversations.id) \
           AND NOT EXISTS (SELECT 1 FROM conversation_documents_used u WHERE u.conversation_id = conversations.id) \
           AND NOT EXISTS (SELECT 1 FROM documents f WHERE f.conversation_id = conversations.id OR f.chat_only = conversations.id)",
        &[],
    );
    let conversation_id = uuid::Uuid::new_v4().to_string();
    let _ = db.execute(
        "INSERT INTO conversations (id, module) VALUES (?1, ?2)",
        &[&conversation_id as &dyn rusqlite::types::ToSql, &"journal"],
    );
    conversation_id
}

impl ChatEngine {
    pub fn new(db: Database, llm: LocalClient) -> Self {
        let conversation_id = start_conversation(&db);

        Self {
            db,
            llm,
            tools: ToolRegistry::new(),
            messages: Vec::new(),
            system_prompt: format!(
                "You are Efitra, a private personal assistant. You help the user manage their personal data using the available tools. {} {} If no tool is relevant, have a helpful conversation.",
                FACTS_RULE, LANGUAGE_RULE
            ),
            conversation_id,
            attached_docs: Vec::new(),
            indexed_docs: Vec::new(),
            doc_pages: HashMap::new(),
            table_docs: Vec::new(),
            tables_prompt: String::new(),
        }
    }

    pub fn set_module_prompt(&mut self, module_prompt: &str) {
        if self.system_prompt.contains("available tools") {
            self.system_prompt = format!("{}\n\n{}", self.system_prompt, module_prompt);
        } else {
            self.system_prompt = format!(
                "You are Efitra, a private personal assistant running 100% locally on the user's machine. \
                 You are powered by the local model '{}'. If the user asks which model you are, tell them the model name. \
                 {} {} If no tool is relevant, have a helpful conversation.\n\n{}",
                self.llm.model, FACTS_RULE, LANGUAGE_RULE, module_prompt
            );
        }
    }

    /// Whether this document goes into the prompt whole (no search needed).
    pub fn is_whole_in_prompt(&self, id: &str) -> bool {
        self.attached_docs.iter().any(|d| d.id == id)
    }

    pub fn attach_document(&mut self, id: &str, filename: &str, content: &str) {
        self.attached_docs.push(AttachedDocument {
            id: id.to_string(),
            filename: filename.to_string(),
            content: content.to_string(),
        });
    }

    /// Records that a (too-large-to-stuff) document was indexed into the
    /// vector store, so the model knows it exists, and its most relevant
    /// passages are pulled in with each message (see Turn::run).
    pub fn note_indexed_document(&mut self, id: &str, filename: &str) {
        self.indexed_docs.push((id.to_string(), filename.to_string()));
    }

    /// A document's page count, shown next to its name in the prompt.
    pub fn note_page_count(&mut self, id: &str, pages: usize) {
        if pages > 0 {
            self.doc_pages.insert(id.to_string(), pages);
        }
    }

    /// "file.pdf (356 pages)", or the bare name when it has no count.
    fn doc_label(&self, id: &str, filename: &str) -> String {
        match self.doc_pages.get(id) {
            Some(1) => format!("{filename} (1 page)"),
            Some(n) => format!("{filename} ({n} pages)"),
            None => filename.to_string(),
        }
    }

    /// Every document selected in this conversation.
    fn selected_doc_ids(&self) -> Vec<String> {
        self.attached_docs
            .iter()
            .map(|d| d.id.clone())
            .chain(self.indexed_docs.iter().map(|(id, _)| id.clone()))
            .chain(self.table_docs.iter().map(|(id, _)| id.clone()))
            .collect()
    }

    /// Rebuilds attached_docs/indexed_docs from whatever's selected (in
    /// `conversation_documents`) for the current conversation — needed
    /// because those two lists are in-memory only (see switch_thread) and
    /// otherwise go stale the moment you switch away from or back into a
    /// thread, or change what's selected.
    ///
    /// Documents go into the prompt in full while they fit in the room set
    /// aside for documents; the others are listed for the search tools.
    /// Call again when the context size changes.
    pub fn sync_document_context(&mut self, vector: &super::vector::VectorStore) -> Result<(), String> {
        self.attached_docs.clear();
        self.indexed_docs.clear();
        self.doc_pages.clear();
        self.table_docs.clear();
        self.tables_prompt.clear();
        let mut room = self.doc_char_budget();
        let tables = super::tables::list(vector.db(), &vector.selected_document_ids(&self.conversation_id)?)?;
        for (doc_id, filename) in vector.selected_documents(&self.conversation_id)? {
            if tables.iter().any(|t| t.doc_id == doc_id) {
                self.table_docs.push((doc_id, filename));
                continue;
            }
            self.note_page_count(&doc_id, vector.page_count(&doc_id));
            match vector.get_document_content_by_id(&doc_id, room) {
                Ok((content, false)) => {
                    room = room.saturating_sub(content.len());
                    self.attach_document(&doc_id, &filename, &content);
                }
                // Too big for the room left (or not saved yet): searchable.
                _ => self.note_indexed_document(&doc_id, &filename),
            }
        }
        self.tables_prompt = super::tables::prompt(vector.db(), &tables);
        Ok(())
    }

    /// The context size in use for the current model (see engine::context).
    pub fn num_ctx(&self) -> u32 {
        self.llm.num_ctx.unwrap_or(context::MIN_CTX)
    }

    /// Tokens left once the instructions, tool list and the answer's room
    /// are set aside: what documents and the conversation share.
    fn free_tokens(&self) -> usize {
        let fixed = context::tokens(self.system_prompt.len() + self.build_router_prompt(false).len() + 200);
        (self.num_ctx() as usize).saturating_sub(fixed + context::ANSWER_TOKENS)
    }

    /// Characters of documents that can go into the prompt in full: 60% of
    /// the free room, the rest stays for the conversation.
    pub fn doc_char_budget(&self) -> usize {
        context::chars(self.free_tokens() * 6 / 10)
    }

    /// Room left for one more full document, after those already in.
    pub fn doc_room_left(&self) -> usize {
        let used: usize = self.attached_docs.iter().map(|d| d.content.len()).sum();
        self.doc_char_budget().saturating_sub(used)
    }

    fn build_document_context(&self) -> String {
        // Nothing selected: the search tools still reach the documents kept
        // in Efitra, and a small model used them for any question ("give me
        // the link to wikipedia.org" got a reply about unrelated files).
        if self.attached_docs.is_empty() && self.indexed_docs.is_empty() && self.table_docs.is_empty() {
            return NO_DOCUMENTS_SELECTED.to_string();
        }
        // Named up front: a small model otherwise takes "the document" to be
        // whichever file it last heard of (e.g. the newest import).
        let names: Vec<String> = self
            .attached_docs
            .iter()
            .map(|d| self.doc_label(&d.id, &d.filename))
            .chain(self.indexed_docs.iter().map(|(id, f)| self.doc_label(id, f)))
            .chain(self.table_docs.iter().map(|(_, f)| f.clone()))
            .collect();
        let mut ctx = if names.len() == 1 {
            format!(
                "\n\n[SELECTED DOCUMENTS]\nThe user selected one document in this chat: {}. \
                 When they say \"the document\", \"the file\" or \"it\", they mean this one. \
                 Their other imported documents are not part of this chat.\n",
                names[0]
            )
        } else {
            format!(
                "\n\n[SELECTED DOCUMENTS]\nThe user selected these documents in this chat: {}. \
                 When they say \"the document\" or \"the file\", they mean one of these. \
                 Their other imported documents are not part of this chat.\n",
                names.join(", ")
            )
        };

        if !self.attached_docs.is_empty() {
            ctx.push_str("\n\n[ATTACHED DOCUMENTS]\n");
            for (i, doc) in self.attached_docs.iter().enumerate() {
                ctx.push_str(&format!(
                    "\n--- Document {}: {} ---\n{}\n",
                    i + 1,
                    self.doc_label(&doc.id, &doc.filename),
                    doc.content
                ));
            }
            ctx.push_str("\n[END DOCUMENTS]\n");
        }

        if !self.indexed_docs.is_empty() {
            ctx.push_str("\n\n[INDEXED DOCUMENTS]\n");
            ctx.push_str(
                "These documents were too large to include in full here. \
                 Use the search_documents tool to find relevant passages, \
                 or get_document_content for the whole thing:\n",
            );
            for (id, filename) in &self.indexed_docs {
                ctx.push_str(&format!("- {}\n", self.doc_label(id, filename)));
            }
            ctx.push_str("[END INDEXED DOCUMENTS]\n");
        }

        if !self.tables_prompt.is_empty() {
            ctx.push_str(&format!(
                "\n\n[TABLES]\nThese selected spreadsheets are kept as tables. Their rows aren't shown here; \
                 each table with its columns (type, then values or range):\n{}\
                 Any number from them (a total, sum, count, average, minimum, maximum, \"how many\", per year or \
                 per category, the top one) or rows from them must come from the table tool: never guess or add up \
                 numbers yourself.\n[END TABLES]\n",
                self.tables_prompt
            ));
        }

        ctx
    }

    /// Starts a local (Closed/Private) answer: records the user's message and
    /// copies everything the model call needs into a `Turn`. The caller then
    /// releases the chat lock and runs the turn, so switching threads,
    /// ticking documents or opening Settings doesn't wait for the answer.
    pub fn begin_turn(&mut self, user_input: &str, vector: VectorStore) -> Turn {
        self.messages.push(Message {
            role: "user".to_string(),
            content: user_input.to_string(),
        });
        persist_message(&self.db, &self.conversation_id, "user", user_input, None, None, None);

        let system_prompt = format!("{}\n{}", self.system_prompt, today_line());
        let doc_context = self.build_document_context();
        let free = self.free_tokens();
        let input_tokens = context::tokens(user_input.len());
        let mut room = free
            .saturating_sub(context::tokens(doc_context.len()))
            .saturating_sub(input_tokens);

        // Room for passages from the selected large documents: what's left
        // of the documents' share, and at least a quarter of the free room.
        let passage_chars = if self.indexed_docs.is_empty() {
            0
        } else {
            context::chars(room).min(self.doc_room_left().max(context::chars(free / 4)))
        };
        room = room.saturating_sub(context::tokens(passage_chars));

        // The earlier messages that fit, newest first.
        let history = &self.messages[..self.messages.len() - 1];
        let recent = |mut room: usize| {
            let mut start = history.len();
            while start > 0 {
                let cost = context::tokens(history[start - 1].content.len() + 20);
                if cost > room {
                    break;
                }
                room -= cost;
                start -= 1;
            }
            history[start..].to_vec()
        };

        // Older messages are left out so the prompt fits the model's
        // context: llama.cpp refuses a longer one (Ollama used to cut its
        // start: the instructions and the documents).
        let mut all_messages = vec![Message {
            role: "system".to_string(),
            content: format!("{}{}", system_prompt, doc_context),
        }];
        all_messages.extend(recent(room));
        all_messages.push(Message {
            role: "user".to_string(),
            content: user_input.to_string(),
        });

        let router_prompt = if self.tools.definitions().is_empty() {
            None
        } else {
            Some(self.build_router_prompt(!self.tables_prompt.is_empty()))
        };

        // After a tool runs, the reply sees the tool's result (up to 60% of
        // the free room) and as much recent conversation as fits in 30%.
        let tool_room = (free * 6 / 10).saturating_sub(input_tokens);
        Turn {
            conversation_id: self.conversation_id.clone(),
            user_input: user_input.to_string(),
            llm: self.llm.clone(),
            tools: self.tools.clone(),
            vector,
            system_prompt,
            all_messages,
            router_prompt,
            selected_doc_ids: self.selected_doc_ids(),
            passage_doc_ids: self.indexed_docs.iter().map(|(id, _)| id.clone()).collect(),
            passage_chars,
            tool_result_chars: context::chars(tool_room),
            tool_history: recent(free * 3 / 10),
            written: Default::default(),
        }
    }

    /// Records an exchange answered by a cloud model (Open or Private
    /// mode): the question as typed (not the document text sent with it)
    /// and the answer, in Private mode with the real details back in. A
    /// Private `tool_call` keeps what the cloud saw and wrote, for the chat
    /// to show again. Saved to the conversation it was asked in.
    pub fn record_cloud_turn(
        &mut self,
        conversation_id: &str,
        question: &str,
        answer: &str,
        tool_call: Option<&str>,
        model: &str,
        mode: &str,
    ) -> bool {
        let saved = persist_message(&self.db, conversation_id, "user", question, None, None, Some(mode))
            & persist_message(&self.db, conversation_id, "assistant", answer, tool_call, Some(model), Some(mode));
        if conversation_id == self.conversation_id {
            self.messages.push(Message { role: "user".to_string(), content: question.to_string() });
            self.messages.push(Message { role: "assistant".to_string(), content: answer.to_string() });
        }
        saved
    }

    /// Removes the active conversation's last question and everything after
    /// it (its reply, if one was saved), so Retry can ask again without the
    /// question being saved twice.
    pub fn drop_last_exchange(&mut self) -> Result<(), String> {
        // Same order as the chat is shown in: created_at, then rowid.
        self.db.execute(
            "DELETE FROM messages WHERE rowid IN ( \
               SELECT m.rowid FROM messages m, \
                 (SELECT created_at AS c, rowid AS r FROM messages \
                  WHERE conversation_id = ?1 AND role = 'user' \
                  ORDER BY created_at DESC, rowid DESC LIMIT 1) last \
               WHERE m.conversation_id = ?1 \
                 AND (m.created_at > last.c OR (m.created_at = last.c AND m.rowid >= last.r)))",
            &[&self.conversation_id as &dyn rusqlite::types::ToSql],
        )?;
        if let Some(i) = self.messages.iter().rposition(|m| m.role == "user") {
            self.messages.truncate(i);
        }
        Ok(())
    }

    /// The active conversation as saved, with each reply's tool record (the
    /// Private-mode details), for showing a chat again.
    pub fn saved_history(&self) -> Result<Vec<ChatMessage>, String> {
        let rows = self.db.query_rows(
            "SELECT role, content, tool_call, model, mode FROM messages WHERE conversation_id = ?1 \
             ORDER BY created_at ASC, rowid ASC",
            &[&self.conversation_id as &dyn rusqlite::types::ToSql],
        )?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let role = r["role"].as_str()?.to_string();
                if role == "system" {
                    return None;
                }
                let text = |key: &str| r[key].as_str().filter(|t| !t.is_empty()).map(str::to_string);
                Some(ChatMessage {
                    role,
                    content: r["content"].as_str()?.to_string(),
                    tool_call: text("tool_call"),
                    model: text("model"),
                    // None on replies saved before modes were recorded.
                    mode: text("mode"),
                    not_saved: false,
                })
            })
            .collect())
    }

    /// Records the answer of a finished turn. It's always saved to the
    /// conversation it was asked in; it only joins the in-memory history if
    /// the user is still in that conversation (they may have switched away
    /// while it was being written).
    pub fn finish_turn(&mut self, reply: TurnReply) -> ChatMessage {
        let saved = persist_message(
            &self.db,
            &reply.conversation_id,
            "assistant",
            &reply.content,
            reply.tool_call.as_deref(),
            Some(&reply.model),
            Some("closed"),
        );
        if reply.conversation_id == self.conversation_id {
            self.messages.push(Message {
                role: "assistant".to_string(),
                content: reply.content.clone(),
            });
        }
        ChatMessage {
            role: "assistant".to_string(),
            content: reply.content,
            tool_call: reply.tool_call,
            model: Some(reply.model),
            mode: Some("closed".to_string()),
            not_saved: !saved,
        }
    }

    /// What the router reads to pick a tool. The table tools are only
    /// offered when a selected spreadsheet has tables ([TABLES] above).
    fn build_router_prompt(&self, tables: bool) -> String {
        let tools_desc: Vec<String> = self
            .tools
            .definitions()
            .iter()
            .filter(|t| tables || !TABLE_TOOLS.contains(&t.name.as_str()))
            .map(|t| format!("- {}: {}", t.name, t.description))
            .collect();
        let tables = if tables {
            let tool = if self.tools.definitions().iter().any(|t| t.name == "query_sql") { "query_sql" } else { "query_table" };
            format!(
                "- For any question about a table listed under [TABLES] (a number, a total, a count, an average, \
                 the largest, per year or per category, which rows or values), use {}: Efitra computes it exactly \
                 over every row. Use the column names and values exactly as listed (a country written AT stays AT).\n",
                tool
            )
        } else {
            String::new()
        };

        format!(
            "Available tools:\n{}\n\n\
             IMPORTANT RULES:\n{}\
             - If the user asks about the CONTENT of a document (\"what's in my doc\", \"what does it say\", \"summarize\", \"what page is X on\"), use search_documents or get_document_content, NOT list_documents.\n\
             - Use list_documents when the user asks \"what files do I have\", \"show my documents\", or asks about a document's metadata (page count, when it was imported) rather than its content.\n\
             - You can't delete documents. If the user asks to, tell them to use the Documents page.\n\
             - If the user asks about their journal (their saved writing; \"what did I write about X\", \"when did I last mention Y\"), use search_journal. For a time period (\"my March entries\", \"last week\"), use journal_entries_between. Never save anything to their journal yourself, if the user wants to keep something, tell them to use \"Save to journal\" under the chat, or to write it on the Journal page.\n\n\
             Decide whether a tool is needed for the user's last message. Do not answer the question here. \
             Most messages need no tool: greetings, thanks, small talk, general questions, writing help, \
             anything not about the user's own documents or journal. Use a tool only when the message asks \
             about their documents or their journal. For example \"hello\", \"thanks!\", \"bonjour\" or \"help me write \
             an email\" all get {{\"tool\": \"none\", \"args\": {{}}}}. \
             If [RELEVANT PASSAGES] or [ATTACHED DOCUMENTS] above already cover it, no tool is needed. \
             Reply with JSON only, exactly like {{\"tool\": \"<tool name or none>\", \"args\": {{...}}}}.",
            tools_desc.join("\n"),
            tables
        )
    }

    pub fn conversation_id(&self) -> &str {
        &self.conversation_id
    }

    /// Starts a new, empty thread and makes it the active one.
    pub fn new_thread(&mut self) -> String {
        let conversation_id = start_conversation(&self.db);
        self.conversation_id = conversation_id.clone();
        self.messages.clear();
        self.attached_docs.clear();
        self.indexed_docs.clear();
        self.doc_pages.clear();
        self.table_docs.clear();
        self.tables_prompt.clear();
        conversation_id
    }

    /// Loads an existing thread's messages back into the LLM context and
    /// makes it the active one. Document attachments (attached_docs/
    /// indexed_docs) are in-memory only, so this clears them as a safe
    /// default — the caller is expected to follow up with
    /// sync_document_context() to repopulate them from whatever's
    /// selected for this conversation.
    pub fn switch_thread(&mut self, conversation_id: &str) -> Result<(), String> {
        let rows = self.db.query_rows(
            "SELECT role, content FROM messages WHERE conversation_id = ?1 ORDER BY created_at ASC, rowid ASC",
            &[&conversation_id as &dyn rusqlite::types::ToSql],
        )?;
        self.messages = rows
            .iter()
            .filter_map(|r| {
                let role = r["role"].as_str()?.to_string();
                let content = r["content"].as_str()?.to_string();
                Some(Message { role, content })
            })
            .collect();
        self.conversation_id = conversation_id.to_string();
        self.attached_docs.clear();
        self.indexed_docs.clear();
        self.doc_pages.clear();
        self.table_docs.clear();
        self.tables_prompt.clear();
        Ok(())
    }

}

fn persist_message(
    db: &Database,
    conversation_id: &str,
    role: &str,
    content: &str,
    tool_call: Option<&str>,
    model: Option<&str>,
    mode: Option<&str>,
) -> bool {
    // The chat's own row first: it's made when the chat starts, which can
    // fail (database still locked at launch, folder being moved), and
    // without it every message of the chat would be refused.
    let _ = db.execute(
        "INSERT OR IGNORE INTO conversations (id, module) VALUES (?1, 'journal')",
        &[&conversation_id as &dyn rusqlite::types::ToSql],
    );
    let id = uuid::Uuid::new_v4().to_string();
    let result = db.execute(
        "INSERT INTO messages (id, conversation_id, role, content, tool_call, model, mode) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        &[
            &id as &dyn rusqlite::types::ToSql,
            &conversation_id,
            &role,
            &content,
            &tool_call.unwrap_or("") as &dyn rusqlite::types::ToSql,
            &model.unwrap_or("") as &dyn rusqlite::types::ToSql,
            &mode.unwrap_or("") as &dyn rusqlite::types::ToSql,
        ],
    );
    if let Err(e) = &result {
        eprintln!("[chat] couldn't save a {role} message: {e}");
    }
    result.is_ok()
}

/// A local answer in progress, built by `ChatEngine::begin_turn`. It owns
/// copies of what it needs, so it runs without the chat lock.
pub struct Turn {
    conversation_id: String,
    user_input: String,
    llm: LocalClient,
    tools: ToolRegistry,
    vector: VectorStore,
    /// Base prompt plus today's date, without the document context.
    system_prompt: String,
    /// System prompt with documents, the recent conversation, the message.
    all_messages: Vec<Message>,
    /// None when no tools are registered.
    router_prompt: Option<String>,
    /// Documents selected in the conversation (where tools search).
    selected_doc_ids: Vec<String>,
    /// Selected documents too big to go in whole: their most relevant
    /// passages are added, up to `passage_chars`.
    passage_doc_ids: Vec<String>,
    passage_chars: usize,
    /// Most of a tool's result (e.g. a whole document) that fits in the
    /// context with the question.
    tool_result_chars: usize,
    /// Recent conversation shown with a tool's result.
    tool_history: Vec<Message>,
    /// The answer as written so far, kept for when the user stops it.
    written: std::sync::Arc<std::sync::Mutex<String>>,
}

/// What a stopped turn had written, for saving it as the reply.
pub struct StoppedTurn {
    conversation_id: String,
    model: String,
    written: std::sync::Arc<std::sync::Mutex<String>>,
}

impl TurnReply {
    pub fn is_empty(&self) -> bool {
        self.content.trim().is_empty()
    }
}

impl StoppedTurn {
    pub fn reply(&self) -> TurnReply {
        TurnReply {
            conversation_id: self.conversation_id.clone(),
            content: self.written.lock().map(|w| w.clone()).unwrap_or_default(),
            tool_call: None,
            model: self.model.clone(),
        }
    }
}

/// Streams the answer to the chat and keeps a copy of what's written.
async fn stream_answer(
    llm: &LocalClient,
    messages: &[Message],
    app: Option<&tauri::AppHandle>,
    written: &std::sync::Mutex<String>,
) -> Result<String, Box<dyn std::error::Error>> {
    llm.chat_stream_with(messages, None, |piece| {
        if let Ok(mut w) = written.lock() {
            w.push_str(piece);
        }
        if let Some(app) = app {
            let _ = app.emit("chat-token", piece);
        }
    })
    .await
}

/// A tool's result as the model reads it. Document text goes in as plain
/// text: inside JSON its line breaks and quotes are escaped (\r\n, \"), and
/// a small model then describes code instead of copying it out.
fn tool_result_text(data: &serde_json::Value) -> String {
    let clean = |s: &str| s.replace("\r\n", "\n");
    if let Some(content) = data["content"].as_str() {
        let name = data["filename"].as_str().unwrap_or("document");
        return format!("--- {} ---\n{}", name, clean(content));
    }
    if let Some(results) = data["results"].as_array() {
        if results.iter().all(|r| r["content"].is_string()) {
            if results.is_empty() {
                return "Nothing was found.".to_string();
            }
            return results
                .iter()
                .map(|r| {
                    let name = r["filename"].as_str().unwrap_or("document");
                    let page = r["page"].as_u64().map(|p| format!(", page {}", p)).unwrap_or_default();
                    format!("--- {}{} ---\n{}", name, page, clean(r["content"].as_str().unwrap_or("")))
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
    serde_json::to_string(data).unwrap_or_default()
}

/// The last instruction before the answer, so it is what the model reads
/// last. The language rule is repeated here with the user's own words: the
/// rule at the top of the prompt lost to a French document or French
/// earlier answers, even for an English question. "Explain in natural
/// language" used to make the model describe code it was asked to print.
fn narration_instruction(tool: &str, result_text: &str, question: &str) -> String {
    let mut quoted: String = question.chars().take(300).collect();
    if quoted.len() < question.len() {
        quoted.push_str("...");
    }
    format!(
        "Tool '{}' returned:\n{}\n[END OF RESULT]\n\n\
         Use this result to answer the user's last message: \"{}\". {}",
        tool, result_text, quoted, answer_rules(question)
    )
}

/// Most table tool calls for one question: a look at the table, the
/// computation and two fixes. A small model past that tends to go round in
/// circles rather than fix its call (seen in our table eval).
const MAX_TABLE_CALLS: usize = 4;

/// The table steps so far, for the model to decide the next one.
fn table_steps_text(steps: &[(ToolCall, ToolResult)], missed: &[String]) -> String {
    let mut out = String::from("What happened so far:\n");
    for (i, (call, result)) in steps.iter().enumerate() {
        let outcome = if result.success {
            serde_json::to_string(&result.data).unwrap_or_default()
        } else {
            format!("error: {}", result.data["error"].as_str().unwrap_or(""))
        };
        out.push_str(&format!("{}. {} {} -> {}\n", i + 1, call.tool, call.args, outcome));
    }
    if !missed.is_empty() {
        out.push_str("The last result may have left out part of the question:\n");
        for m in missed {
            out.push_str(&format!("- {}\n", m));
        }
        out.push_str(
            "If the question asks for those rows only, call query_table again with the same arguments and the \
             missing filter added. If the result already answers the question, reply {\"tool\": \"none\", \"args\": {}}. \
             Reply with JSON only.",
        );
        return out;
    }
    out.push_str(
        "Call a tool again with the arguments fixed from what came back (use the column names and values \
         exactly as shown), or reply {\"tool\": \"none\", \"args\": {}} if the table can't answer the question. \
         Reply with JSON only.",
    );
    out
}

/// A table tool's result as the model reads it: the number with how it
/// was computed, groups as lines, rows as JSON.
fn table_result_text(tool: &str, result: &ToolResult) -> String {
    let d = &result.data;
    if !result.success {
        return d["error"].as_str().unwrap_or("The table couldn't answer.").to_string();
    }
    let compact = |v: &serde_json::Value| serde_json::to_string(v).unwrap_or_default();
    match tool {
        "query_sql" => format!("Rows returned by {}:\n{}", d["sql"].as_str().unwrap_or(""), compact(&d["result_rows"])),
        "query_table" => {
            let value = |v: &serde_json::Value| match v.as_f64() {
                Some(f) => super::tables::format_number(f),
                None => v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
            };
            let how = query_description(d);
            let rows_used = d["rows_used"].as_i64().unwrap_or(0);
            if let Some(groups) = d["groups"].as_array() {
                let lines: Vec<String> = groups
                    .iter()
                    .map(|g| format!("- {}: {} ({} rows)", value(&g["group"]), value(&g["value"]), g["rows"]))
                    .collect();
                return format!("{}, {} rows in all:\n{}", how, rows_used, lines.join("\n"));
            }
            if let Some(values) = d["values"].as_array() {
                let lines: Vec<String> = values.iter().map(|v| format!("- {} ({} rows)", value(&v["value"]), v["rows"])).collect();
                return format!("{}:\n{}", how, lines.join("\n"));
            }
            if d["result"].is_null() && d["query"]["operation"] == "list" {
                return format!("{} ({} rows match, up to 50 shown):\n{}", how, rows_used, compact(&d["rows"]));
            }
            let mut text = format!("Result: {}\nHow: {}, over {} rows.", value(&d["result"]), how, rows_used);
            if let Some(unit) = d["unit"].as_str() {
                text.push_str(&format!(" The values are in {}.", unit));
            }
            if matches!(d["query"]["operation"].as_str(), Some("min" | "max")) {
                text.push_str(&format!("\nRows with that value: {}", compact(&d["rows"])));
            }
            text
        }
        _ => compact(d),
    }
}

/// "sum of revenue where region = North, date year 2025, per region".
fn query_description(d: &serde_json::Value) -> String {
    let q = &d["query"];
    let op = q["operation"].as_str().unwrap_or("count");
    let mut text = match d["column"].as_str() {
        Some(c) if op != "count" => format!("{} of {}", op, c),
        _ if op == "count" => "count of rows".to_string(),
        _ => op.to_string(),
    };
    let filters: Vec<String> = q["filters"]
        .as_array()
        .map(|fs| {
            fs.iter()
                .map(|f| {
                    let value = match &f["value"] {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Null => String::new(),
                        v => v.to_string(),
                    };
                    format!("{} {} {}", f["column"].as_str().unwrap_or(""), f["op"].as_str().unwrap_or(""), value).trim().to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    if !filters.is_empty() {
        text.push_str(&format!(" where {}", filters.join(", ")));
    }
    if let Some(g) = d["group_by"].as_str() {
        match d["group_part"].as_str() {
            Some(part) => text.push_str(&format!(", per {} of {}", part, g)),
            None => text.push_str(&format!(", per {}", g)),
        }
    }
    text
}

/// The last instruction for an answer from a table: the number is Efitra's,
/// the model only puts it in words.
fn table_instruction(result_text: &str, computed: bool, question: &str) -> String {
    let mut quoted: String = question.chars().take(300).collect();
    if quoted.len() < question.len() {
        quoted.push_str("...");
    }
    if computed {
        format!(
            "Efitra computed this from the user's table, over every matching row:\n{}\n[END OF RESULT]\n\n\
             Answer the user's last message: \"{}\" from this result. Give the numbers exactly as written here, \
             digit for digit: don't add, round or recompute them, and don't use numbers from anywhere else. \
             Say in a few words what was counted (the conditions). A list of groups is best shown as a short list. {}",
            result_text, quoted, answer_rules(question)
        )
    } else {
        format!(
            "The table couldn't answer: {}\n\n\
             Answer the user's last message: \"{}\". Say plainly that the table doesn't hold this, and what it \
             does hold (the values or the date range above). Don't invent or estimate a number. {}",
            result_text, quoted, answer_rules(question)
        )
    }
}

/// How to write the answer, sent as the last instruction of every local
/// answer. A 4B model ignores "the language of the user's message" when the
/// document is in another language (tested 2026-11-07), but follows a named
/// one. Whether to copy out a document's text is decided here from the
/// question's words: left to the model, it copied whole files for "what is
/// in this file".
fn answer_rules(question: &str) -> String {
    let language = match question_language(question) {
        Some(name) => format!(
            "The user wrote in {name}: write your whole answer in {name}, even if the documents, \
             a tool's result or the earlier answers are in another language. \
             Text or code you copy out stays as it is."
        ),
        None => "Write your whole answer in the language of the user's last message, even if the \
             documents, a tool's result or the earlier answers are in another language."
            .to_string(),
    };
    let text = if wants_text(question) {
        "The user asked to see text or code: copy it out exactly as it is in the document \
         (code in a fenced code block) instead of describing it."
    } else {
        "Answer the question first, in your own words, and be concise. Don't copy out a \
         document's text unless the user asks to see it; a short quote is fine when it helps."
    };
    format!("{} {}", language, text)
}

/// Whether the user asks to see a document's text itself ("print the
/// code", "montre-moi le texte"), not to hear what it says.
fn wants_text(question: &str) -> bool {
    const WORDS: &[&str] = &[
        "print", "show", "display", "copy", "paste", "quote", "verbatim",
        "affiche", "afficher", "montre", "montrer", "imprime", "imprimer", "copie", "copier", "colle", "cite", "citer",
        "muestra", "muéstrame", "mostrar", "imprimir", "copia", "copiar", "enseña", "enséñame", "cita",
        "zeig", "zeige", "zeigen", "drucke", "kopiere", "kopieren", "zitiere",
    ];
    const PHRASES: &[&str] = &[
        "full text", "whole text", "exact text", "word for word", "texte complet", "mot pour mot",
        "texto completo", "palabra por palabra", "ganzen text", "wortwörtlich",
    ];
    let lower = question.to_lowercase();
    PHRASES.iter().any(|p| lower.contains(p))
        || lower.split(|c: char| !c.is_alphabetic()).any(|w| WORDS.contains(&w))
}

/// Whether a document tool found nothing (an empty search).
fn found_nothing(data: &serde_json::Value) -> bool {
    data["results"].as_array().is_some_and(|r| r.is_empty())
}

/// The language of a short question, from its common words, or None when
/// it isn't clear (then the model is left to judge). Covers the app's
/// languages plus German; typos in the other words don't matter.
fn question_language(text: &str) -> Option<&'static str> {
    const LANGUAGES: [(&str, &[&str]); 4] = [
        ("English", &["the", "is", "are", "what", "this", "that", "can", "you", "me", "my", "it", "of", "and",
            "in", "about", "how", "why", "which", "where", "who", "do", "does", "show", "print", "please", "file", "doc", "with", "for"]),
        ("French", &["le", "la", "les", "un", "une", "des", "du", "de", "est", "quel", "quelle", "quels", "quelles",
            "quoi", "ce", "cet", "cette", "ces", "je", "tu", "vous", "mon", "ma", "mes", "et", "ou", "où", "pourquoi",
            "comment", "peux", "peut", "dans", "fichier", "avec", "pour", "moi", "qui", "que", "qu'est-ce", "combien", "j'ai", "ai", "sont"]),
        ("Spanish", &["el", "los", "las", "una", "es", "qué", "que", "cuál", "cual", "este", "esta", "ese", "esa",
            "yo", "puedes", "mi", "mis", "y", "por", "porqué", "cómo", "como", "dónde", "donde", "archivo", "con", "para", "del",
            "hay", "cuánto", "cuánta", "cuántos", "cuántas", "cuanto", "cuanta", "cuantos", "cuantas", "son", "tengo"]),
        ("German", &["der", "die", "das", "ein", "eine", "ist", "was", "wie", "warum", "wo", "ich", "du", "sie", "mein",
            "und", "kannst", "können", "datei", "mit", "für", "nicht", "zeig", "zeige", "bitte"]),
    ];
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphabetic() || c == '\'' || c == '-'))
        .filter(|w| !w.is_empty())
        .collect();
    let mut scores: Vec<(usize, &str)> = LANGUAGES
        .iter()
        .map(|(name, common)| (words.iter().filter(|w| common.contains(w)).count(), *name))
        .collect();
    scores.sort_by(|a, b| b.0.cmp(&a.0));
    // A clear winner only: one more common word than the next language.
    (scores[0].0 > 0 && scores[0].0 > scores[1].0).then_some(scores[0].1)
}

pub struct TurnReply {
    conversation_id: String,
    content: String,
    tool_call: Option<String>,
    model: String,
}

impl Turn {
    /// Taken before `run`: if the user stops the answer, this gives what
    /// had been written.
    pub fn stop_handle(&self) -> StoppedTurn {
        StoppedTurn {
            conversation_id: self.conversation_id.clone(),
            model: self.llm.model.clone(),
            written: self.written.clone(),
        }
    }

    pub async fn run(self, app: Option<&tauri::AppHandle>) -> Result<TurnReply, Box<dyn std::error::Error>> {
        let Turn {
            conversation_id,
            user_input,
            llm,
            tools,
            vector,
            system_prompt,
            mut all_messages,
            router_prompt,
            selected_doc_ids,
            passage_doc_ids,
            passage_chars,
            tool_result_chars,
            tool_history,
            written,
        } = self;
        // Other chats' chat-only files stay out of every tool here.
        let hidden_doc_ids = vector.hidden_documents(&conversation_id).unwrap_or_default();
        let reply = |content: String, tool_call: Option<String>| TurnReply {
            conversation_id: conversation_id.clone(),
            content,
            tool_call,
            model: llm.model.clone(),
        };

        // Large selected documents: add the passages closest to the
        // message, rather than counting on a small model to decide to
        // search (it often answered "that file isn't attached" instead).
        if passage_chars > 0 && !passage_doc_ids.is_empty() {
            emit_status(app, "Searching your documents");
            if let Ok(hits) = vector.search(&user_input, 8, Some(&passage_doc_ids)).await {
                let mut passages = String::new();
                for hit in hits {
                    let page = hit.page_number.map(|p| format!(", page {}", p)).unwrap_or_default();
                    let block = format!("\n--- {}{} ---\n{}\n", hit.filename, page, hit.content);
                    if passages.len() + block.len() > passage_chars {
                        break;
                    }
                    passages.push_str(&block);
                }
                if !passages.is_empty() {
                    all_messages[0].content.push_str(&format!(
                        "\n\n[RELEVANT PASSAGES]\nFrom the user's documents, found for their last message:\n{}[END RELEVANT PASSAGES]\n",
                        passages
                    ));
                }
            }
        }

        emit_status(app, "Thinking");

        // Answering from the documents already in the prompt, with the
        // answer rules as the last thing the model reads.
        let rules = Message { role: "system".to_string(), content: answer_rules(&user_input) };

        let Some(router_prompt) = router_prompt else {
            all_messages.push(rules);
            let response = stream_answer(&llm, &all_messages, app, &written).await?;
            return Ok(reply(response, None));
        };

        // The router only picks a tool (a few tokens). It used to also write
        // the whole answer, which was thrown away and written again below.
        all_messages.push(Message {
            role: "system".to_string(),
            content: router_prompt.clone(),
        });
        let router_response = llm.chat_exact(&all_messages, Some(tools.router_schema())).await?;
        all_messages.pop();
        let tool_call = tools.parse_decision(&router_response);

        // A question about numbers in a table: a few steps (look at the
        // table, compute, fix a filter that matched nothing), then the
        // answer from what Efitra computed.
        if TABLE_TOOLS.contains(&tool_call.tool.as_str()) {
            let ctx = ToolContext { doc_ids: selected_doc_ids.clone(), hidden_doc_ids: hidden_doc_ids.clone() };
            let mut call = tool_call;
            let mut steps: Vec<(ToolCall, ToolResult)> = Vec::new();
            let mut checked = false;
            loop {
                emit_status(app, status_for_tool(&call.tool));
                let result = tools.execute(&call, ctx.clone()).await;
                let computed = result.success && call.tool != "describe_table";
                // Outside the data's range: nothing to fix, no retry.
                let no_data = result.data["error"].as_str().is_some_and(|e| e.starts_with(super::tables::NO_DATA));
                // Once, after a result: a condition of the question that no
                // filter uses ("Netflix", "in March") gets one more call.
                let mut missed = Vec::new();
                if computed && !checked && call.tool == "query_table" {
                    checked = true;
                    if let Ok(tables) = super::tables::list(vector.db(), &selected_doc_ids) {
                        missed = super::tables::missed_conditions(vector.db(), &tables, &call.args, &user_input);
                    }
                }
                steps.push((call, result));
                if (computed && missed.is_empty()) || no_data || steps.len() >= MAX_TABLE_CALLS {
                    break;
                }
                emit_status(app, "Thinking");
                all_messages.push(Message { role: "system".to_string(), content: router_prompt.clone() });
                all_messages.push(Message { role: "system".to_string(), content: table_steps_text(&steps, &missed) });
                let next = tools.parse_decision(&llm.chat_exact(&all_messages, Some(tools.router_schema())).await?);
                all_messages.truncate(all_messages.len() - 2);
                if !TABLE_TOOLS.contains(&next.tool.as_str()) {
                    break;
                }
                call = next;
            }
            emit_status(app, "Writing a response");
            // The last result computed, else the last step (its error).
            let (last_call, last) = steps
                .iter()
                .rev()
                .find(|(c, r)| r.success && c.tool != "describe_table")
                .unwrap_or_else(|| steps.last().expect("one step at least"));
            let mut result_text = table_result_text(&last_call.tool, last);
            if result_text.len() > tool_result_chars {
                let mut cut = tool_result_chars;
                while !result_text.is_char_boundary(cut) {
                    cut -= 1;
                }
                result_text.truncate(cut);
                result_text.push_str(" [cut: too long to show in full]");
            }
            let mut messages = vec![Message { role: "system".to_string(), content: system_prompt }];
            messages.extend(tool_history);
            messages.push(Message { role: "user".to_string(), content: user_input.clone() });
            messages.push(Message {
                role: "system".to_string(),
                content: table_instruction(&result_text, last.success, &user_input),
            });
            let answer = stream_answer(&llm, &messages, app, &written).await?;
            // The last result (the Computed box) and every call made, for
            // the eval and for checking what the model asked.
            let mut record = serde_json::to_value(last).unwrap_or_default();
            record["steps"] = steps
                .iter()
                .map(|(c, r)| serde_json::json!({ "tool": c.tool, "args": c.args, "success": r.success }))
                .collect::<Vec<_>>()
                .into();
            return Ok(reply(answer, Some(record.to_string())));
        }

        // Every selected document is already in the prompt in full: a
        // document tool would only repeat it, and its answer would be
        // written without the other documents (an empty search for a vague
        // question gave "I could not find any files").
        let doc_tool = matches!(tool_call.tool.as_str(), "search_documents" | "get_document_content");
        let all_docs_in_prompt = !selected_doc_ids.is_empty() && passage_doc_ids.is_empty();
        if tool_call.tool == "none" || (doc_tool && all_docs_in_prompt) {
            all_messages.push(rules);
            let response = stream_answer(&llm, &all_messages, app, &written).await?;
            return Ok(reply(response, None));
        }

        emit_status(app, status_for_tool(&tool_call.tool));

        let ctx = ToolContext { doc_ids: selected_doc_ids.clone(), hidden_doc_ids: hidden_doc_ids.clone() };
        let result = tools.execute(&tool_call, ctx).await;
        let result_json = serde_json::to_string(&result).unwrap_or_default();

        // A search that found nothing (e.g. a document still being
        // prepared right after import): answer from what's in the prompt.
        if doc_tool && !selected_doc_ids.is_empty() && found_nothing(&result.data) {
            emit_status(app, "Writing a response");
            all_messages.push(rules);
            let response = stream_answer(&llm, &all_messages, app, &written).await?;
            return Ok(reply(response, None));
        }

        emit_status(app, "Writing a response");

        let mut result_text = tool_result_text(&result.data);
        if result_text.len() > tool_result_chars {
            let mut cut = tool_result_chars;
            while !result_text.is_char_boundary(cut) {
                cut -= 1;
            }
            result_text.truncate(cut);
            result_text.push_str(" [cut: too long to show in full]");
        }

        let question = user_input.clone();
        let mut narration_messages = vec![Message {
            role: "system".to_string(),
            content: system_prompt,
        }];
        narration_messages.extend(tool_history);
        narration_messages.extend([
            Message {
                role: "user".to_string(),
                content: user_input,
            },
            Message {
                role: "system".to_string(),
                content: narration_instruction(&tool_call.tool, &result_text, &question),
            },
        ]);

        let narration = stream_answer(&llm, &narration_messages, app, &written).await?;
        Ok(reply(narration, Some(result_json)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VBA: &str = "code vba\r\n-----\r\n#Several .xls in 1\r\n\r\nSub ConslidateWorkbooks()\r\nDim FolderPath As String\r\nDim Filename As String\r\nApplication.ScreenUpdating = False\r\nFolderPath = Environ(\"userprofile\") & \"\\Desktop\\Test\\\"\r\nFilename = Dir(FolderPath & \"*.xls*\")\r\nDo While Filename <> \"\"\r\n Workbooks.Open Filename:=FolderPath & Filename, ReadOnly:=True\r\n Workbooks(Filename).Close\r\n Filename = Dir()\r\nLoop\r\nApplication.ScreenUpdating = True\r\nEnd Sub\r\n-----\r\n#Remove top lines\r\n\r\nSub LoopThroughSheets()\r\n    Dim ws As Worksheet\r\n    For Each ws In ActiveWorkbook.Worksheets\r\n     ws.Range(\"1:4\").Delete\r\n    Next ws\r\nEnd Sub\r\n";

    #[test]
    fn document_text_reaches_the_model_unescaped() {
        let one = serde_json::json!({ "content": VBA, "filename": "code_vba.txt", "truncated": false });
        let text = tool_result_text(&one);
        assert!(text.starts_with("--- code_vba.txt ---\n"));
        assert!(text.contains(r#"Environ("userprofile") & "\Desktop\Test\""#));
        assert!(!text.contains('\r'));

        let found = serde_json::json!({ "count": 1, "results": [
            { "content": "Sub Combine()", "filename": "code_vba.txt", "page": 2, "relevance": 0.6 }
        ]});
        assert_eq!(tool_result_text(&found), "--- code_vba.txt, page 2 ---\nSub Combine()");

        // Other tools' results stay JSON.
        let other = serde_json::json!({ "entries": [{ "title": "T" }] });
        assert_eq!(tool_result_text(&other), serde_json::to_string(&other).unwrap());
    }

    #[test]
    fn page_counts_are_named_with_the_documents() {
        let mut chat = ChatEngine::new(Database::in_memory(), LocalClient::new());
        chat.attach_document("a", "notes.txt", "short");
        chat.note_indexed_document("b", "book.pdf");
        chat.note_page_count("b", 356);
        chat.note_indexed_document("c", "flyer.pdf");
        chat.note_page_count("c", 1);
        let ctx = chat.build_document_context();
        assert!(ctx.contains("notes.txt, book.pdf (356 pages), flyer.pdf (1 page)"), "{ctx}");
        assert!(ctx.contains("- book.pdf (356 pages)\n"), "{ctx}");
    }

    #[test]
    fn a_chat_without_documents_says_so() {
        let chat = ChatEngine::new(Database::in_memory(), LocalClient::new());
        assert_eq!(chat.build_document_context(), NO_DOCUMENTS_SELECTED);
        let mut chat = ChatEngine::new(Database::in_memory(), LocalClient::new());
        chat.attach_document("a", "notes.txt", "short");
        assert!(!chat.build_document_context().contains("No documents are selected"));
    }

    #[test]
    fn finds_the_language_of_short_questions() {
        for (q, lang) in [
            ("what is tghis file about", Some("English")),
            ("can you print the first code in this doc", Some("English")),
            ("why did you answered in french?", Some("English")),
            ("and what about this one?", Some("English")),
            ("quel semences ?", Some("French")),
            ("ou trouver ces semences", Some("French")),
            ("qu'est-ce que dit ce fichier", Some("French")),
            ("¿qué dice este archivo?", Some("Spanish")),
            ("¿Cuántas operaciones de Transporte hay?", Some("Spanish")),
            ("Combien ai-je dépensé chez Carrefour en mars ?", Some("French")),
            ("was steht in der Datei?", Some("German")),
            ("ConslidateWorkbooks", None),
        ] {
            assert_eq!(question_language(q), lang, "{q}");
        }
    }

    #[test]
    fn copies_text_only_when_asked() {
        for q in ["can you print the first code in this doc", "no but print the code here", "show me the code",
            "montre-moi le code", "affiche le texte complet", "muéstrame el código", "zeig mir den Code"] {
            assert!(wants_text(q), "{q}");
        }
        for q in ["what is in this file", "and in this file what can i find", "can you se ehtis ifle",
            "what is tghis file about", "qu'est-ce que dit ce fichier", "¿qué dice este archivo?"] {
            assert!(!wants_text(q), "{q}");
        }
    }

    fn english(text: &str) -> bool {
        let t = format!(" {} ", text.to_lowercase());
        let count = |words: &[&str]| words.iter().map(|w| t.matches(&format!(" {} ", w)).count()).sum::<usize>();
        count(&["the", "this", "is", "and", "of"]) > count(&["le", "la", "les", "est", "et", "des"])
    }

    /// The two cases from user testing on 2026-11-07, old instruction
    /// against new (needs the runtime and qwen3.5:4b in the models folder).
    #[tokio::test]
    #[ignore]
    async fn answers_in_the_question_language_and_prints_code() {
        let _turn = super::super::llama::CHAT_TEST_LOCK.lock().await;
        let mut llm = LocalClient::new();
        llm.think = Some(false);
        let system = Message {
            role: "system".into(),
            content: format!("You are Efitra, a private personal assistant. {} {}\n{}", FACTS_RULE, LANGUAGE_RULE, today_line()),
        };
        let msg = |role: &str, content: &str| Message { role: role.into(), content: content.into() };
        let french_doc = serde_json::json!({ "content": "Annee    Mai    Decembre % de gain\n2013    100.00    1,100.00    1000.00%\n* Aujourd'hui le market du bitcoin est a 92B et le marche crypto 175B. Donc si la prediction est juste, un marche de 11T en 2021 si l'histoire se repete.", "filename": "prediction crypto.JPG", "truncated": false });
        let vba = serde_json::json!({ "content": VBA, "filename": "code_vba.txt", "truncated": false });
        let french_answer = "Ce fichier contient des données financières sur le Bitcoin et le marché des cryptomonnaies, avec une prédiction pour 2021.";

        let old = |tool: &str, data: &serde_json::Value, _q: &str| {
            format!("Tool '{}' returned: {}. Explain this result to the user in natural language. Be concise.", tool, serde_json::to_string(data).unwrap())
        };
        let new = |tool: &str, data: &serde_json::Value, q: &str| narration_instruction(tool, &tool_result_text(data), q);

        let mut failures = Vec::new();
        for (label, build) in [("old", &old as &dyn Fn(&str, &serde_json::Value, &str) -> String), ("new", &new)] {
            for _ in 0..2 {
                // 1: English question, French document.
                let q1 = "what is tghis file about";
                let m1 = vec![system.clone(), msg("user", q1), msg("system", &build("search_documents", &french_doc, q1))];
                let a1 = llm.chat(&m1, None).await.unwrap();
                // 2: print the code, after a French answer.
                let q2 = "can you print the first code in this doc";
                let m2 = vec![system.clone(), msg("user", q1), msg("assistant", french_answer), msg("user", q2), msg("system", &build("get_document_content", &vba, q2))];
                let a2 = llm.chat(&m2, None).await.unwrap();
                let ok1 = english(&a1);
                // Only the words outside the code count for the language.
                let prose: String = a2.split("```").step_by(2).collect::<Vec<_>>().join(" ");
                let ok2 = (prose.trim().is_empty() || english(&prose)) && a2.contains("```") && a2.contains("Sub ConslidateWorkbooks()") && a2.contains("Environ(\"userprofile\")");
                eprintln!("=== {label} case 1 english={ok1}\n{a1}\n=== {label} case 2 ok={ok2}\n{a2}\n");
                if label == "new" && !(ok1 && ok2) {
                    failures.push(format!("tool path: english={ok1} code={ok2}"));
                }
            }
        }

        // Documents in the prompt in full, no tool (the usual path now).
        let with_docs = msg(
            "system",
            &format!(
                "{}\n\n[ATTACHED DOCUMENTS]\n\n--- Document 1: prediction crypto.JPG ---\n{}\n\n--- Document 2: code_vba.txt ---\n{}\n[END DOCUMENTS]\n",
                system.content,
                french_doc["content"].as_str().unwrap(),
                VBA.replace("\r\n", "\n")
            ),
        );
        for _ in 0..2 {
            let q3 = "what is in the file code_vba.txt";
            let a3 = llm.chat(&[with_docs.clone(), msg("user", q3), msg("system", &answer_rules(q3))], None).await.unwrap();
            let ok3 = english(&a3) && !a3.contains("Do While Filename");
            let q4 = "can you print the first code in code_vba.txt";
            let a4 = llm.chat(&[with_docs.clone(), msg("user", q3), msg("assistant", &a3), msg("user", q4), msg("system", &answer_rules(q4))], None).await.unwrap();
            let ok4 = a4.contains("```") && a4.contains("Do While Filename");
            let q5 = "what is the crypto file about";
            let a5 = llm.chat(&[with_docs.clone(), msg("user", q5), msg("system", &answer_rules(q5))], None).await.unwrap();
            let ok5 = english(&a5) && !a5.contains("Annee    Mai");
            eprintln!("=== in prompt, summary ok={ok3}\n{a3}\n=== in prompt, print ok={ok4}\n{a4}\n=== in prompt, french doc ok={ok5}\n{a5}\n");
            if !(ok3 && ok4 && ok5) {
                failures.push(format!("in prompt: summary={ok3} print={ok4} french doc={ok5}"));
            }
        }
        super::super::llama::stop(super::super::llama::Role::Chat).await;
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// User testing 2026-12-01: "hello" showed "Searching your journal".
    /// The router's choice for small talk and for real journal or document
    /// questions (needs the runtime and the chat model in the models folder).
    #[tokio::test]
    #[ignore]
    async fn router_leaves_small_talk_alone() {
        let _turn = super::super::llama::CHAT_TEST_LOCK.lock().await;
        let db = Database::in_memory();
        let vector = crate::engine::vector::VectorStore::new(db.clone());
        vector.init_tables().unwrap();
        let journal = crate::modules::journal::Journal::new(db.clone(), vector.clone());
        let mut llm = LocalClient::new();
        llm.think = Some(false);
        let mut chat = ChatEngine::new(db, llm);
        crate::modules::register_all(&mut chat, vector.clone(), journal);
        let cases: &[(&str, &[&str])] = &[
            ("hello", &["none"]),
            ("Hello!", &["none"]),
            ("hi, how are you?", &["none"]),
            ("bonjour", &["none"]),
            ("hola, ¿qué tal?", &["none"]),
            ("thanks!", &["none"]),
            ("what is the capital of Sweden?", &["none"]),
            ("can you help me write an email to my landlord?", &["none"]),
            // Not among the prompt's examples.
            ("good morning", &["none"]),
            ("merci beaucoup !", &["none"]),
            ("buenos días", &["none"]),
            ("explain what an index fund is", &["none"]),
            ("translate 'cat' into Spanish", &["none"]),
            ("ok great", &["none"]),
            ("when did I last write about Paris?", &["search_journal"]),
            ("did I mention my dentist anywhere?", &["search_journal", "search_documents"]),
            ("what did I write about my sister in my journal?", &["search_journal"]),
            ("show me my journal entries from last week", &["journal_entries_between", "search_journal"]),
            ("qu'est-ce que j'ai écrit sur mon travail ?", &["search_journal"]),
            ("what files do I have?", &["list_documents"]),
            ("what does my lease say about the deposit?", &["search_documents", "get_document_content"]),
        ];
        let mut wrong = Vec::new();
        for (message, expected) in cases {
            chat.new_thread();
            let turn = chat.begin_turn(message, vector.clone());
            let mut messages = turn.all_messages.clone();
            messages.push(Message { role: "system".into(), content: turn.router_prompt.clone().unwrap() });
            let raw = turn.llm.chat_exact(&messages, Some(turn.tools.router_schema())).await.unwrap();
            let tool = turn.tools.parse_decision(&raw).tool;
            let ok = expected.contains(&tool.as_str());
            eprintln!("{} {:<55} -> {}", if ok { "ok " } else { "BAD" }, message, tool);
            if !ok {
                wrong.push(format!("{message} -> {tool}"));
            }
        }
        super::super::llama::stop(super::super::llama::Role::Chat).await;
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
