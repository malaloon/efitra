//! Journal: entries, journals, drafts from a chat, export.

use super::*;

#[tauri::command]
pub async fn journal_list(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<crate::modules::journal::JournalEntry>, String> {
    state.journal.list()
}

#[tauri::command]
pub async fn journal_create(
    journal_id: String,
    title: String,
    content: String,
    highlights: Vec<crate::modules::journal::Highlight>,
    origin: Option<crate::modules::journal::DraftOrigin>,
    state: tauri::State<'_, AppState>,
) -> Result<crate::modules::journal::JournalEntry, String> {
    state
        .journal
        .create(&journal_id, &title, &content, &highlights, origin.as_ref())
        .await
}

#[derive(Serialize, Clone)]
pub struct ChatJournalDraft {
    #[serde(flatten)]
    pub draft: crate::modules::journal::ChatDraft,
    pub conversation_id: String,
    pub conversation_title: String,
    pub documents: Vec<crate::modules::journal::DocRef>,
    pub model: String,
}

/// Drafts a journal entry from the active chat, on the local model only.
/// Nothing is saved: the draft opens on the Journal page for the user to
/// review, edit and save.
#[tauri::command]
pub async fn journal_draft_from_chat(
    messages: Vec<crate::modules::journal::ChatLine>,
    model: String,
    language: Option<String>,
    conversation_id: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<ChatJournalDraft, String> {
    let mut stop = state.stop.draft.subscribe();
    let conversation_id = chat_for(&state, conversation_id).await;
    let conversation_title = state
        .db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT COALESCE(c.title, \
                    (SELECT content FROM messages m WHERE m.conversation_id = c.id \
                        AND m.role = 'user' ORDER BY m.created_at ASC LIMIT 1)) \
                 FROM conversations c WHERE c.id = ?1",
                [&conversation_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
        // An untitled chat: the first thing typed.
        .or_else(|| messages.iter().find(|m| m.role == "user").map(|m| m.content.clone()))
        .unwrap_or_default();
    let conversation_title: String = match conversation_title.trim().char_indices().nth(48) {
        Some((i, _)) => format!("{}…", &conversation_title.trim()[..i]),
        None => conversation_title.trim().to_string(),
    };
    let vector = state.vector.lock().await.clone();
    let documents: Vec<crate::modules::journal::DocRef> = vector
        .selected_documents(&conversation_id)?
        .into_iter()
        .map(|(id, filename)| crate::modules::journal::DocRef { id, filename })
        .collect();
    let names: Vec<String> = documents.iter().map(|d| d.filename.clone()).collect();
    // The entry so far goes to the page while the model is still writing.
    // Same context size as chat, so the model isn't restarted.
    let num_ctx = crate::engine::context::saved(&state.db, &model).unwrap_or(crate::engine::context::MIN_CTX);
    let drafting = crate::modules::journal::draft_from_chat(&messages, &model, num_ctx, &names, language.as_deref(), |title, content| {
        use tauri::Emitter;
        let _ = app.emit(
            "journal-draft-progress",
            serde_json::json!({ "title": title, "content": content }),
        );
    });
    // One local request at a time: choosing another model in Settings
    // restarts the model server, which would cut this one (it waits).
    let _one_at_a_time = tokio::select! {
        turn = state.send_lock.lock() => turn,
        _ = stopped(&mut stop) => return Err(DRAFT_STOPPED.to_string()),
    };
    // Stop drops the request, so the model stops writing too.
    let draft = tokio::select! {
        draft = drafting => draft?,
        _ = stopped(&mut stop) => return Err(DRAFT_STOPPED.to_string()),
    };
    Ok(ChatJournalDraft { draft, conversation_id, conversation_title, documents, model })
}

#[tauri::command]
pub async fn journal_update(
    id: String,
    title: String,
    content: String,
    highlights: Vec<crate::modules::journal::Highlight>,
    state: tauri::State<'_, AppState>,
) -> Result<crate::modules::journal::JournalEntry, String> {
    state.journal.update(&id, &title, &content, &highlights).await
}

/// Grammar and spelling fix for journal text. Always runs on the local
/// model the user picked — journal text never goes to a cloud provider.
/// Uses its own client so a long correction doesn't hold the chat lock.
#[tauri::command]
pub async fn journal_correct(
    text: String,
    model: String,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    if model.trim().is_empty() {
        return Err("No local model selected".to_string());
    }
    let mut llm = crate::engine::llm::LocalClient::new();
    // Same context size as chat, so the model isn't restarted.
    llm.num_ctx = Some(crate::engine::context::saved(&state.db, &model).unwrap_or(crate::engine::context::MIN_CTX));
    llm.model = model;
    // Thinking took qwen3.5:4b 111 s on a short paragraph (13k chars of
    // reasoning) versus 4 s without, with corrections just as good.
    llm.think = Some(false);
    let messages = vec![
        crate::engine::llm::Message {
            role: "system".to_string(),
            content: "You are a precise proofreader. Fix grammar, spelling and punctuation \
                      errors in the user's text. Keep the meaning, tone, wording, language and \
                      line breaks exactly as they are. Do not rephrase, improve the style, \
                      translate, or add anything. If there is nothing to fix, return the text \
                      unchanged. Return only the corrected text, with no comments or quotes."
                .to_string(),
        },
        crate::engine::llm::Message { role: "user".to_string(), content: text },
    ];
    let mut stop = state.stop.spelling.subscribe();
    // One local request at a time (see journal_draft_from_chat).
    let _one_at_a_time = tokio::select! {
        turn = state.send_lock.lock() => turn,
        _ = stopped(&mut stop) => return Err(DRAFT_STOPPED.to_string()),
    };
    // Stop drops the request, so the model stops writing too.
    let out = tokio::select! {
        out = llm.chat(&messages, None) => out.map_err(|e| e.to_string())?,
        _ = stopped(&mut stop) => return Err(DRAFT_STOPPED.to_string()),
    };
    // Reasoning models may prepend their thinking; keep only the answer.
    let out = match out.rfind("</think>") {
        Some(i) => out[i + "</think>".len()..].to_string(),
        None => out,
    };
    Ok(out.trim_matches('\n').to_string())
}

#[tauri::command]
pub async fn journal_books(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<crate::modules::journal::JournalBook>, String> {
    state.journal.journals()
}

#[tauri::command]
pub async fn journal_book_create(
    name: String,
    state: tauri::State<'_, AppState>,
) -> Result<crate::modules::journal::JournalBook, String> {
    state.journal.create_journal(&name)
}

#[tauri::command]
pub async fn journal_book_rename(
    id: String,
    name: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.journal.rename_journal(&id, &name)
}

#[tauri::command]
pub async fn journal_book_delete(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.journal.delete_journal(&id)
}

#[tauri::command]
pub async fn journal_delete(
    id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.journal.delete(&id)
}

#[tauri::command]
pub async fn journal_search(
    query: String,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<crate::modules::journal::JournalHit>, String> {
    state.journal.search(&query, 50).await
}

/// Writes every journal as its own Markdown file into a folder the user
/// picked. Returns how many files were written.
#[tauri::command]
pub async fn journal_export_all(
    dir: String,
    state: tauri::State<'_, AppState>,
) -> Result<usize, String> {
    was_picked(&dir)?;
    let dir = std::path::Path::new(&dir);
    let books = state.journal.journals()?;
    let mut used = std::collections::HashSet::new();
    for book in &books {
        let md = state.journal.export_markdown(&book.id)?;
        let safe: String = book
            .name
            .chars()
            .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let base = if safe.trim().is_empty() { "Journal".to_string() } else { safe.trim().to_string() };
        // Two journals can share a name; don't let one overwrite the other.
        let mut name = format!("{}.md", base);
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{} ({}).md", base, n);
            n += 1;
        }
        std::fs::write(dir.join(&name), md)
            .map_err(|e| format!("Couldn't write {}: {}", name, e))?;
    }
    Ok(books.len())
}

/// Writes one journal as Markdown to a path the user picked in a save
/// dialog.
#[tauri::command]
pub async fn journal_export(
    journal_id: String,
    path: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    was_picked(&path)?;
    let md = state.journal.export_markdown(&journal_id)?;
    std::fs::write(&path, md).map_err(|e| format!("Couldn't write the file: {}", e))
}
