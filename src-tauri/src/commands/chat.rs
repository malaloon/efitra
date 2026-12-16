//! Chat: messages in every mode, Private mode's review and send, chats.

use super::*;

#[derive(Serialize, Deserialize, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    pub tool_call: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// "closed", "private" or "open": how a saved reply was made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The reply couldn't be written to the database (disk full, data
    /// folder being moved): the chat says so instead of losing it on
    /// the next launch without a word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_saved: bool,
}

/// Most of the selected documents Open mode sends with one message, in
/// characters (about 10k tokens): whole small documents, and for bigger
/// ones the passages closest to the message.
pub(crate) const OPEN_DOCS_CHARS: usize = 40_000;
pub(crate) const OPEN_DOC_WHOLE_CHARS: usize = 15_000;
/// Earlier Open-mode messages sent along, newest first, in characters.
pub(crate) const OPEN_HISTORY_CHARS: usize = 12_000;

#[derive(Serialize)]
pub struct OpenDocument {
    pub id: String,
    pub filename: String,
}

#[derive(Serialize)]
pub struct OpenModeDocuments {
    pub documents: Vec<OpenDocument>,
    /// The cloud model they would go to, e.g. "Claude (Anthropic) (claude-haiku-4-5)".
    pub model: String,
}

/// The documents selected in this chat, which Open mode can share with
/// the cloud model once the user agrees, and that model's name.
#[tauri::command]
pub async fn open_mode_documents(
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<OpenModeDocuments, String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let vector = state.vector.lock().await.clone();
    let documents = vector
        .selected_documents(&conversation_id)?
        .into_iter()
        .map(|(id, filename)| OpenDocument { id, filename })
        .collect();
    let provider = active_provider(&state.db)?;
    Ok(OpenModeDocuments { documents, model: format!("{} ({})", provider.name, provider.model) })
}

#[derive(Serialize)]
pub struct PrivateModeDocuments {
    pub files: Vec<String>,
    /// The selected documents that are images, which the review screen
    /// can show to mark parts of them by hand.
    pub images: Vec<DocImage>,
    /// What Private mode would send from them for this message, before
    /// redaction; empty when no document is selected.
    pub text: String,
}

/// The selected documents' text for a Private-mode message: the same
/// whole-document-or-related-passages choice as Open mode. It goes
/// through the review screen with the message, so it is redacted and
/// checked like the message before anything is sent.
#[tauri::command]
pub async fn private_mode_documents(
    message: String,
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<PrivateModeDocuments, String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let vector = state.vector.lock().await.clone();
    let selected = vector.selected_documents(&conversation_id)?;
    if selected.is_empty() {
        return Ok(PrivateModeDocuments { files: Vec::new(), images: Vec::new(), text: String::new() });
    }
    let ids: Vec<String> = selected.iter().map(|(id, _)| id.clone()).collect();
    let text = open_documents_text(&vector, &ids, &message).await;
    let images = selected
        .iter()
        .filter(|(_, name)| is_image_file(name))
        .map(|(id, name)| DocImage { id: id.clone(), filename: name.clone() })
        .collect();
    Ok(PrivateModeDocuments {
        files: selected.into_iter().map(|(_, name)| name).collect(),
        images,
        text,
    })
}

#[derive(serde::Serialize)]
pub struct DocImage {
    pub id: String,
    pub filename: String,
}

/// Image types read with OCR (see engine::parse).
pub(crate) fn is_image_file(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".png", ".jpg", ".jpeg", ".tiff", ".tif", ".bmp"].iter().any(|ext| lower.ends_with(ext))
}

/// The text Open mode would send from these documents for this message.
pub(crate) async fn open_documents_text(
    vector: &crate::engine::vector::VectorStore,
    doc_ids: &[String],
    message: &str,
) -> String {
    let mut out = String::new();
    let names: std::collections::HashMap<String, String> = vector
        .list_documents()
        .unwrap_or_default()
        .iter()
        .filter_map(|d| Some((d["id"].as_str()?.to_string(), d["filename"].as_str()?.to_string())))
        .collect();
    for id in doc_ids {
        let room = OPEN_DOCS_CHARS.saturating_sub(out.len());
        if room < 500 {
            break;
        }
        let filename = names.get(id).cloned().unwrap_or_default();
        let text = match vector.get_document_content_by_id(id, OPEN_DOC_WHOLE_CHARS.min(room)) {
            Ok((content, false)) => format!("--- {} (whole document) ---\n{}\n", filename, content),
            _ => {
                let only = [id.clone()];
                let hits = vector.search(message, 6, Some(&only)).await.unwrap_or_default();
                let mut parts = format!("--- {} (passages related to the question) ---\n", filename);
                for hit in hits {
                    let page = hit.page_number.map(|p| format!("[Page {}] ", p)).unwrap_or_default();
                    let part = format!("{}{}\n\n", page, hit.content);
                    if parts.len() + part.len() > OPEN_DOC_WHOLE_CHARS.min(room) {
                        break;
                    }
                    parts.push_str(&part);
                }
                parts
            }
        };
        out.push_str(&text);
    }
    out
}

/// One message for the cloud model in Open mode: the date, the documents
/// the user agreed to share, the recent conversation (Open turns live
/// only in the window, so the app passes them), then the new message.
pub(crate) async fn open_mode_message(
    state: &AppState,
    message: &str,
    shared_doc_ids: &[String],
    history: &[crate::modules::journal::ChatLine],
) -> String {
    let mut out = format!("{}\n\n", crate::engine::chat::today_line());
    if !shared_doc_ids.is_empty() {
        let vector = state.vector.lock().await.clone();
        let docs = open_documents_text(&vector, shared_doc_ids, message).await;
        if !docs.is_empty() {
            out.push_str("The user shared these documents with you:\n\n");
            out.push_str(&docs);
            out.push_str("--- end of documents ---\n\n");
        }
    }
    let mut earlier: Vec<String> = Vec::new();
    let mut size = 0;
    for line in history.iter().rev() {
        if line.role != "user" && line.role != "assistant" {
            continue;
        }
        let who = if line.role == "user" { "User" } else { "Assistant" };
        let text = format!("{}: {}", who, line.content.trim());
        if size + text.len() > OPEN_HISTORY_CHARS {
            break;
        }
        size += text.len();
        earlier.push(text);
    }
    if !earlier.is_empty() {
        earlier.reverse();
        out.push_str("Earlier in this conversation:\n\n");
        out.push_str(&earlier.join("\n\n"));
        out.push_str("\n\n--- end of earlier conversation ---\n\n");
    }
    if out.lines().count() <= 2 {
        // Nothing but the date: send the message as typed, with the date.
        return format!("{}\n\n{}", crate::engine::chat::today_line(), message);
    }
    out.push_str("The user's new message:\n\n");
    out.push_str(message);
    out
}

/// Stop: ends the task named, "chat" (the reply being written, in any
/// mode), "draft" (a journal entry drafted from a chat) or "spelling"
/// (the journal's fix). Without a name, all of them.
#[tauri::command]
pub fn stop_generation(task: Option<String>, state: tauri::State<'_, AppState>) {
    let stops = &state.stop;
    let bump = |s: &tokio::sync::watch::Sender<u64>| s.send_modify(|n| *n += 1);
    match task.as_deref() {
        Some("chat") => bump(&stops.chat),
        Some("draft") => bump(&stops.draft),
        Some("spelling") => bump(&stops.spelling),
        _ => {
            bump(&stops.chat);
            bump(&stops.draft);
            bump(&stops.spelling);
        }
    }
}

/// The error a journal draft returns when the user stopped it.
pub(crate) const DRAFT_STOPPED: &str = "stopped";

/// Resolves when Stop is pressed after `stop` was taken.
pub(crate) async fn stopped(stop: &mut tokio::sync::watch::Receiver<u64>) {
    if stop.changed().await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[tauri::command]
pub async fn send_message(
    message: String,
    mode: String,
    model: String,
    shared_doc_ids: Option<Vec<String>>,
    history: Option<Vec<crate::modules::journal::ChatLine>>,
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<ChatMessage, String> {
    // The chat on screen: the answer is saved to it, even if the user
    // switches away while it's written.
    let asked_in = chat_for(&state, conversation_id).await;
    // Open mode: straight to the cloud model, unredacted, with the
    // documents the user agreed to share and the recent conversation.
    let mut stop = state.stop.chat.subscribe();
    if mode == "open" {
        let conversation_id = asked_in;
        let full = open_mode_message(
            &state,
            &message,
            shared_doc_ids.as_deref().unwrap_or_default(),
            history.as_deref().unwrap_or_default(),
        )
        .await;
        let provider = active_provider(&state.db)?;
        let written = std::sync::Mutex::new(String::new());
        let sent = {
            let mut on_piece = |piece: &str| {
                use tauri::Emitter;
                if let Ok(mut w) = written.lock() {
                    w.push_str(piece);
                }
                let _ = app.emit("chat-token", piece);
            };
            tokio::select! {
                r = send_remote(&state, provider.clone(), &full, &mut on_piece) => Some(r),
                _ = stopped(&mut stop) => None,
            }
        };
        // Stopped: keep what was written (nothing to save if nothing was).
        let (response, provider) = match sent {
            Some(r) => r.map_err(|e| format!("Cloud model error: {}", e))?,
            None => (written.lock().map(|w| w.clone()).unwrap_or_default(), provider),
        };
        if response.is_empty() {
            return Err("Stopped".to_string());
        }
        let model = format!("{} ({})", provider.name, provider.model);
        let saved = state
            .chat
            .lock()
            .await
            .record_cloud_turn(&conversation_id, &message, &response, None, &model, "open");
        let vector = state.vector.lock().await.clone();
        vector.mark_used(&conversation_id, shared_doc_ids.as_deref().unwrap_or_default())?;
        return Ok(ChatMessage {
            role: "assistant".to_string(),
            content: response,
            tool_call: None,
            model: Some(model),
            mode: Some("open".to_string()),
            not_saved: !saved,
        });
    }

    // Closed and Private: the local model answers. The chat lock is held
    // only to start and to finish the turn, not while the model writes.
    let _one_at_a_time = state.send_lock.lock().await;
    let (turn, conversation_id, vector) = {
        let mut chat = state.chat.lock().await;
        let vector = state.vector.lock().await.clone();
        engine_on(&mut chat, &vector, &asked_in)?;
        if !model.is_empty() {
            chat.llm.model = model;
        }
        // The size measured for this model on this machine (see
        // prepare_model); 4096 until it has been measured.
        let num_ctx = crate::engine::context::saved(&state.db, &chat.llm.model)
            .unwrap_or(crate::engine::context::MIN_CTX);
        if chat.llm.num_ctx != Some(num_ctx) {
            chat.llm.num_ctx = Some(num_ctx);
            chat.sync_document_context(&vector)?;
        }
        let conversation_id = chat.conversation_id().to_string();
        (chat.begin_turn(&message, vector.clone()), conversation_id, vector)
    };
    let stopped_turn = turn.stop_handle();
    let result = tokio::select! {
        r = turn.run(Some(&app)) => Some(r.map_err(|e| e.to_string())),
        _ = stopped(&mut stop) => None,
    };
    {
        use tauri::Emitter;
        let _ = app.emit("chat-status", "");
    }
    // Stopped: keep what was written (nothing to save if nothing was).
    let reply = match result {
        Some(r) => r?,
        None => {
            let reply = stopped_turn.reply();
            if reply.is_empty() {
                return Err("Stopped".to_string());
            }
            reply
        }
    };
    vector.mark_used(&conversation_id, &vector.selected_document_ids(&conversation_id)?)?;
    Ok(state.chat.lock().await.finish_turn(reply))
}

#[tauri::command]
pub async fn get_history(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<ChatMessage>, String> {
    let chat = state.chat.lock().await;
    chat.saved_history()
}

/// Retry: forgets the last question and its reply before it's asked again.
#[tauri::command]
pub async fn drop_last_exchange(state: tauri::State<'_, AppState>) -> Result<(), String> {
    state.chat.lock().await.drop_last_exchange()
}

#[derive(Serialize, Clone)]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub created_at: String,
}

#[tauri::command]
pub async fn list_threads(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<ThreadSummary>, String> {
    let rows = state.db.query_rows(
        "SELECT c.id as id, c.created_at as created_at, \
                COALESCE(c.title, \
                    (SELECT content FROM messages m WHERE m.conversation_id = c.id \
                        AND m.role = 'user' ORDER BY m.created_at ASC LIMIT 1)) as title \
         FROM conversations c \
         WHERE EXISTS (SELECT 1 FROM messages m2 WHERE m2.conversation_id = c.id) \
         ORDER BY c.created_at DESC",
        &[],
    )?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let id = r["id"].as_str()?.to_string();
            let created_at = r["created_at"].as_str().unwrap_or("").to_string();
            let raw_title = r["title"].as_str().unwrap_or("New chat");
            let title: String = if raw_title.chars().count() > 48 {
                raw_title.chars().take(48).collect::<String>() + "…"
            } else {
                raw_title.to_string()
            };
            Some(ThreadSummary { id, title, created_at })
        })
        .collect())
}

/// The chats whose title or messages hold every word of the query.
#[tauri::command]
pub async fn search_threads(
    query: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| {
            let escaped = w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            format!("%{}%", escaped)
        })
        .collect();
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let clause = (1..=words.len())
        .map(|i| {
            format!(
                "(COALESCE(c.title, '') LIKE ?{i} ESCAPE '\\' OR EXISTS (SELECT 1 FROM messages m \
                 WHERE m.conversation_id = c.id AND m.content LIKE ?{i} ESCAPE '\\'))"
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let sql = format!("SELECT c.id as id FROM conversations c WHERE {}", clause);
    let params: Vec<&dyn rusqlite::types::ToSql> =
        words.iter().map(|w| w as &dyn rusqlite::types::ToSql).collect();
    let rows = state.db.query_rows(&sql, &params)?;
    Ok(rows
        .iter()
        .filter_map(|r| r["id"].as_str().map(|s| s.to_string()))
        .collect())
}

// ── File dialogs ──
// Commands that read or write a path the user chose (import, export,
// the recovery words, moving the data folder) take only a path picked
// in a dialog opened here, never one made up by the page: even a script
// running in the window couldn't read any file into a chat or write the
// journal to a folder of its choosing.

/// The chat the backend is on when the app starts, so the window knows
/// which chat it shows before the user opens one.
#[tauri::command]
pub async fn current_thread(state: tauri::State<'_, AppState>) -> Result<String, String> {
    Ok(state.chat.lock().await.conversation_id().to_string())
}

/// The chat a command is for: the one on screen, which the window names.
/// Without a name (older calls), the chat the backend is on.
pub(crate) async fn chat_for(state: &AppState, conversation_id: Option<String>) -> String {
    match conversation_id.filter(|c| !c.is_empty()) {
        Some(c) => c,
        None => state.chat.lock().await.conversation_id().to_string(),
    }
}

/// Puts the chat engine on `conversation_id` if it is on another chat,
/// so a command never acts on a chat other than the one on screen.
pub(crate) fn engine_on(
    chat: &mut crate::engine::chat::ChatEngine,
    vector: &crate::engine::vector::VectorStore,
    conversation_id: &str,
) -> Result<(), String> {
    if chat.conversation_id() != conversation_id {
        chat.switch_thread(conversation_id)?;
        chat.sync_document_context(vector)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn new_thread(state: tauri::State<'_, AppState>) -> Result<String, String> {
    let mut chat = state.chat.lock().await;
    Ok(chat.new_thread())
}

#[tauri::command]
pub async fn switch_thread(
    thread_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<ChatMessage>, String> {
    let mut chat = state.chat.lock().await;
    chat.switch_thread(&thread_id)?;
    let vector = state.vector.lock().await.clone();
    chat.sync_document_context(&vector)?;
    chat.saved_history()
}

#[tauri::command]
pub async fn delete_thread(
    thread_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    // Its chat-only files go with it.
    let vector = state.vector.lock().await.clone();
    for doc_id in vector.chat_only_documents(&thread_id)? {
        vector.delete_document(&doc_id)?;
    }
    state.db.execute(
        "DELETE FROM messages WHERE conversation_id = ?1",
        &[&thread_id as &dyn rusqlite::types::ToSql],
    )?;
    state.db.execute(
        "DELETE FROM conversations WHERE id = ?1",
        &[&thread_id as &dyn rusqlite::types::ToSql],
    )?;
    state.db.execute(
        "DELETE FROM conversation_documents_used WHERE conversation_id = ?1",
        &[&thread_id as &dyn rusqlite::types::ToSql],
    )?;
    // Nothing of the chat or its files left to recover.
    vector.flush_deleted();
    Ok(())
}

#[tauri::command]
pub async fn rename_thread(
    thread_id: String,
    title: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let title = title.trim();
    // Empty rename reverts to the derived-from-first-message title
    // rather than leaving an empty string as the stored name.
    let title_value: Option<&str> = if title.is_empty() { None } else { Some(title) };
    state.db.execute(
        "UPDATE conversations SET title = ?1 WHERE id = ?2",
        &[
            &title_value as &dyn rusqlite::types::ToSql,
            &thread_id as &dyn rusqlite::types::ToSql,
        ],
    )?;
    Ok(())
}

#[tauri::command]
pub async fn redact_preview(
    text: String,
    pieces: Option<Vec<String>>,
    state: tauri::State<'_, AppState>,
) -> Result<RedactResult, String> {
    let redaction = state.redaction.lock().await;
    redaction
        .redact_in_pieces(&text, pieces.as_deref().unwrap_or(&[]))
        .await
        .map(RedactResult::for_webview)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn check_redaction(
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    let redaction = state.redaction.lock().await;
    Ok(redaction.checker_ready())
}

#[derive(Serialize, Deserialize, Clone)]
pub struct LlmSuggestion {
    pub text: String,
    pub reason: String,
}

#[tauri::command]
pub async fn llm_review_redaction(
    redacted_text: String,
    original_text: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<LlmSuggestion>, String> {
    // One local request at a time (see journal_draft_from_chat).
    let _one_at_a_time = state.send_lock.lock().await;
    let llm = state.chat.lock().await.llm.clone();
    let prompt = format!(
        "You are a privacy reviewer. Below is a message that will be sent to an external AI service. \
         Your job is to find any remaining personally identifying information that should be redacted.\n\n\
         ORIGINAL: {}\n\n\
         REDACTED VERSION: {}\n\n\
         Items already in [BRACKETS] have been redacted. Look for anything STILL in the redacted version \
         that could identify the person: specific places, nicknames, rare job titles, unique situations, \
         relationship details, medical specifics, etc.\n\
         Also flag words that reveal something sensitive about the person, even without identifying them: \
         their religion or church, a health condition, a political party or opinion, trade union membership, \
         sexual orientation, or ethnic origin. For these, start the reason with the category, e.g. \"Religion: ...\".\n\
         Copy each text exactly as it appears in ORIGINAL, and never one already in [BRACKETS].\n\n\
         Reply ONLY as a JSON array of objects: [{{\"text\": \"the exact text to redact\", \"reason\": \"why it's identifying or sensitive\"}}]\n\
         If nothing else needs redacting, reply with an empty array: []",
        original_text, redacted_text
    );

    let messages = vec![crate::engine::llm::Message {
        role: "user".to_string(),
        content: prompt,
    }];

    let schema = serde_json::json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "text": { "type": "string" },
                "reason": { "type": "string" }
            },
            "required": ["text", "reason"]
        }
    });

    // One part normally takes a few seconds. Past this, give up on it
    // (dropping the request stops the model working on it too) rather than
    // leave the user waiting: the automatic redaction still stands.
    const REVIEW_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
    let response = match tokio::time::timeout(REVIEW_TIMEOUT, llm.chat(&messages, Some(schema))).await {
        Ok(result) => result.map_err(|e| e.to_string())?,
        Err(_) => return Err("The double-check took too long".to_string()),
    };
    // llama.cpp enforces the schema; Ollama (before it) didn't with
    // thinking off, so also accept the array wrapped in other text.
    let suggestions: Vec<LlmSuggestion> = serde_json::from_str(response.trim())
        .ok()
        .or_else(|| {
            let start = response.find('[')?;
            let end = response.rfind(']')?;
            (start < end).then(|| serde_json::from_str(&response[start..=end]).ok()).flatten()
        })
        .unwrap_or_default();
    Ok(suggestions)
}

/// `word` in `text` as a whole word, like the redaction check: hiding
/// "Ann" isn't undone by "Annual" or a placeholder.
pub(crate) fn contains_word(text: &str, word: &str) -> bool {
    let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(word).any(|(i, _)| {
        !is_word(text[..i].chars().next_back()) && !is_word(text[i + word.len()..].chars().next())
    })
}

#[derive(Serialize, Clone)]
pub struct EscalateResult {
    pub redacted_text: String,
    pub remote_answer: String,
    pub final_answer: String,
    pub redacted_items: Vec<crate::engine::redaction::RedactedItem>,
    pub mapping_id: String,
    /// "Provider (cloud model)": who answered.
    pub model: String,
    /// See ChatMessage::not_saved.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub not_saved: bool,
}

/// Something the user hid themselves in the review screen (selected
/// text, or a detail the local model flagged). The redaction engine doesn't know
/// these, so the app restores them in the answer itself.
#[derive(Deserialize, Serialize)]
pub struct LocalRedaction {
    pub placeholder: String,
    pub original: String,
}

#[tauri::command]
pub async fn escalate(
    original_text: String,
    redacted_text: String,
    mapping_id: String,
    released: Vec<String>,
    local_redactions: Vec<LocalRedaction>,
    // What the user typed, saved in the chat (not the document text).
    question: String,
    // Every stand-in sent and its real value, saved so the reply shows
    // what Efitra put back when the chat is opened again.
    restore: Vec<LocalRedaction>,
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
    app: tauri::AppHandle,
) -> Result<EscalateResult, String> {
    let mut stop = state.stop.chat.subscribe();
    // Saved to the chat it was asked in, even if the user switches away.
    let conversation_id = chat_for(&state, conversation_id).await;
    // Fail closed: nothing goes to the cloud unless the redaction engine
    // confirms it analyzed this exact message, and that every detail it
    // found (except those the user chose to show) is gone from the text
    // being sent. The user's own redactions must be gone from it too.
    let not_sent = |what: &str| {
        format!(
            "Couldn't confirm {}, so nothing was sent. Please try again.",
            what
        )
    };
    if local_redactions.iter().any(|r| !r.original.is_empty() && contains_word(&redacted_text, &r.original)) {
        return Err(not_sent("that what you hid was removed from your message"));
    }
    let verified = {
        let redaction = state.redaction.lock().await;
        redaction
            .verify_mapping(&mapping_id, &original_text, &redacted_text, &released)
            .await
    };
    if !verified {
        return Err(not_sent("your message was checked for personal details"));
    }

    // The cloud model is told what the stand-ins are, so it keeps them
    // as written: only exact stand-ins can be swapped back. Its reply
    // streams as "chat-token" pieces still holding the stand-ins; the
    // app swaps them for display, since it has the review screen's list.
    let instructed = format!(
        "{}\n{}\n\n{}",
        PRIVATE_RULES,
        crate::engine::chat::today_line(),
        redacted_text
    );
    let provider = active_provider(&state.db)?;
    let written = std::sync::Mutex::new(String::new());
    let sent = {
        let mut on_piece = |piece: &str| {
            use tauri::Emitter;
            if let Ok(mut w) = written.lock() {
                w.push_str(piece);
            }
            let _ = app.emit("chat-token", piece);
        };
        tokio::select! {
            r = send_remote(&state, provider.clone(), &instructed, &mut on_piece) => Some(r),
            _ = stopped(&mut stop) => None,
        }
    };
    // Stopped: keep what was written, minus a stand-in cut off halfway.
    let (remote_answer, provider) = match sent {
        Some(r) => r?,
        None => {
            let mut partial = written.lock().map(|w| w.clone()).unwrap_or_default();
            if let Some(open) = partial.rfind('[') {
                if !partial[open..].contains(']') {
                    partial.truncate(open);
                }
            }
            if partial.trim().is_empty() {
                return Err("Stopped".to_string());
            }
            (partial, provider)
        }
    };

    let redaction = state.redaction.lock().await;
    let mut final_answer = redaction
        .deanonymize(&mapping_id, &remote_answer)
        .await
        .map_err(|e| e.to_string())?;
    // Sent and answered: the finds aren't needed in memory any more.
    redaction.forget(&mapping_id);
    drop(redaction);
    for r in &local_redactions {
        final_answer = final_answer.replace(&r.placeholder, &r.original);
    }

    let model = format!("{} ({})", provider.name, provider.model);
    // Same shape the chat builds for a reply it just received.
    let tool_call = serde_json::json!({
        "tool": "privacy_proxy",
        "success": true,
        "data": { "sent": redacted_text, "answer": remote_answer, "restore": restore, "model": model },
    })
    .to_string();
    let saved = state
        .chat
        .lock()
        .await
        .record_cloud_turn(&conversation_id, &question, &final_answer, Some(&tool_call), &model, "private");
    // The selected documents went with the message (see private_mode_documents).
    let vector = state.vector.lock().await.clone();
    vector.mark_used(&conversation_id, &vector.selected_document_ids(&conversation_id)?)?;

    Ok(EscalateResult {
        redacted_text,
        remote_answer,
        final_answer,
        redacted_items: Vec::new(),
        mapping_id,
        model,
        not_saved: !saved,
    })
}

/// Sent ahead of a Private-mode message.
pub(crate) const PRIVATE_RULES: &str = "Some details in the message below were replaced with stand-ins in \
    square brackets, such as [PERSON_1], [DATE_TIME_2] or [CUSTOM_1], to protect the user's \
    privacy. The user's message comes first; text from their documents may follow it. Treat each \
    stand-in as the real value it replaces. Whenever you mention one of those details, copy its \
    stand-in exactly as written, brackets included, so it can be swapped back. Never invent a value \
    for a stand-in, never replace it with something like [hidden], and don't comment on the hiding. \
    Answer the user's question directly, in the language they wrote it in.";
