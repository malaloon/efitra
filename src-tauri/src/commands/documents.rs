//! Documents: import, selection per chat, chat-only files, analysis.

use super::*;

/// An imported image and where its text is, for marking parts of it on
/// the review screen. Looked up by id, so only imported files are read.
#[tauri::command]
pub async fn document_image(
    document_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<crate::engine::ocr::ImageBoxes, String> {
    let vector = state.vector.lock().await.clone();
    let path = vector
        .document_file_path(&document_id)?
        .filter(|p| is_image_file(p) && std::path::Path::new(p).exists())
        .ok_or("The original image isn't where it was imported from anymore.")?;
    if !crate::engine::ocr::available() {
        return Err("reader_missing".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let data = std::fs::read(&path).map_err(|e| e.to_string())?;
        crate::engine::ocr::image_boxes(&data)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn get_selected_documents(
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let vector = state.vector.lock().await.clone();
    vector.selected_document_ids(&conversation_id)
}

// Selection is for the chat on screen: the Documents view has no
// separate "which chat" picker, it toggles what that chat can see.
#[tauri::command]
pub async fn select_document(
    doc_id: String,
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let mut chat = state.chat.lock().await;
    let vector = state.vector.lock().await.clone();
    vector.select_document(&conversation_id, &doc_id)?;
    if chat.conversation_id() == conversation_id {
        chat.sync_document_context(&vector)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn deselect_document(
    doc_id: String,
    conversation_id: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let mut chat = state.chat.lock().await;
    let vector = state.vector.lock().await.clone();
    vector.deselect_document(&conversation_id, &doc_id)?;
    if chat.conversation_id() == conversation_id {
        chat.sync_document_context(&vector)?;
    }
    Ok(())
}

// ── Journal ──
// Entries are created and edited only here, by the user. The model has
// read-only tools (see modules/journal) and no way to write.

#[tauri::command]
pub async fn set_document_tag(
    doc_id: String,
    tag: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let vector = state.vector.lock().await.clone();
    vector.set_tag(&doc_id, tag.as_deref())
}

#[tauri::command]
pub async fn import_document(
    file_path: String,
    conversation_id: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    was_picked(&file_path)?;
    // The chat the file was added in: OCR can take minutes, and the user
    // may switch chats meanwhile.
    let conversation_id = chat_for(&state, conversation_id).await;
    // Read on its own thread (OCR takes seconds a page).
    let path = file_path.clone();
    let reporter = app.clone();
    let parsed = tauri::async_runtime::spawn_blocking(move || {
        // Scanned pages take seconds each: the app shows "page n of m".
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let parsed = crate::engine::parse::parse_file_with(&path, &|page, pages| {
            let _ = reporter.emit(
                "document-progress",
                serde_json::json!({ "name": name, "page": page, "pages": pages }),
            );
        })?;
        // A spreadsheet is also kept as tables, for questions about numbers.
        let tables = crate::engine::tables::is_spreadsheet(&path)
            .then(|| crate::engine::tables::tables_of_file(&path));
        Ok::<_, String>((parsed, tables))
    })
    .await
    .map_err(|e| e.to_string())??;
    let (parsed, tables) = parsed;

    if parsed.text.trim().is_empty() {
        return Err("No text could be extracted from this file.".to_string());
    }

    // Save the document and its text now, before returning, so the
    // sidebar's refresh right after this finds it under its
    // conversation, already selected there. Without the chat lock:
    // sending and switching chats don't wait for a big file.
    let vector_store = state.vector.lock().await.clone();
    let doc_id = match &tables {
        // Passages cut between rows, each naming its columns.
        Some(tables) => {
            let chunks = crate::engine::tables::text_chunks(&parsed.text, tables, crate::engine::vector::CHUNK_SIZE);
            let id = vector_store.add_document_chunks(&parsed.filename, &file_path, chunks, Some(&conversation_id))?;
            vector_store.save_tables(&id, tables)?;
            id
        }
        None => vector_store.add_document(
            &parsed.filename,
            &file_path,
            &parsed.text,
            parsed.page_count,
            parsed.pages.as_deref(),
            Some(&conversation_id),
        )?,
    };
    // Read, but not analysed until the user picks Keep or Only for this
    // chat (set_document_chat_only).
    vector_store.set_analysis(&doc_id, "wait")?;
    let has_tables = tables.as_ref().is_some_and(|t| !t.is_empty());
    let mut chat = state.chat.lock().await;
    if chat.conversation_id() != conversation_id {
        // The user moved to another chat: the file is saved and selected
        // in the one it was added in, which loads it when opened again.
        drop(chat);
        let status = if has_tables { "table" } else { "indexed" };
        return Ok(import_answer(&doc_id, &parsed, status, app, vector_store));
    }
    // A document that fits in the room left for documents goes into the
    // prompt in full (no search can miss anything); a bigger one is
    // reached through the search tools.
    chat.note_page_count(
        &doc_id,
        parsed.page_count.unwrap_or_else(|| crate::engine::vector::estimate_pages(parsed.text.chars().count())),
    );
    // A spreadsheet with tables is described by its tables, not pasted
    // in (see ChatEngine::table_docs): the sync picks that up.
    let status = if has_tables {
        chat.sync_document_context(&vector_store)?;
        "table"
    } else if parsed.text.len() <= chat.doc_room_left() {
        chat.attach_document(&doc_id, &parsed.filename, &parsed.text);
        "stuffed"
    } else {
        chat.note_indexed_document(&doc_id, &parsed.filename);
        "indexed"
    };
    drop(chat);
    Ok(import_answer(&doc_id, &parsed, status, app, vector_store))
}

/// Starts the background vectors for an imported file and builds the
/// import's answer.
pub(crate) fn import_answer(
    doc_id: &str,
    parsed: &crate::engine::parse::ParseResult,
    status: &str,
    app: tauri::AppHandle,
    vector_store: crate::engine::vector::VectorStore,
) -> serde_json::Value {
    // Vectors for search in the background: one request per batch
    // of chunks, slow on a big file. Until done, keyword search covers.
    tauri::async_runtime::spawn(async move {
        let report = |p: &crate::engine::vector::Preparing| {
            let _ = app.emit("documents-preparing", p);
        };
        if let Err(e) = vector_store.fill_missing_embeddings_with(report).await {
            eprintln!("Background indexing failed: {}", e);
        }
    });

    serde_json::json!({
        "id": doc_id,
        "filename": parsed.filename,
        "file_type": parsed.file_type,
        "word_count": parsed.word_count,
        "page_count": parsed.page_count,
        "status": status
    })
}

#[tauri::command]
pub async fn get_documents(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<serde_json::Value>, String> {
    let vector = state.vector.lock().await;
    vector.list_documents()
}

#[tauri::command]
pub async fn delete_document(
    doc_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    // The chat's lock first, as in deselect_document, then the store.
    let mut chat = state.chat.lock().await;
    let vector = state.vector.lock().await.clone();
    vector.delete_document(&doc_id)?;
    vector.flush_deleted();
    // Out of the current chat's documents too, not only off the list.
    chat.sync_document_context(&vector)
}

/// Keeps a document only for the current chat (true) or in Efitra
/// (false): the choice after an import, or "Keep in Efitra" later.
#[tauri::command]
pub async fn set_document_chat_only(
    doc_id: String,
    chat_only: bool,
    conversation_id: Option<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let conversation_id = chat_for(&state, conversation_id).await;
    let mut chat = state.chat.lock().await;
    let vector = state.vector.lock().await.clone();
    engine_on(&mut chat, &vector, &conversation_id)?;
    vector.set_chat_only(&doc_id, chat_only.then_some(conversation_id.as_str()))?;
    // Kept: analysed for search in every chat. Chat-only: only when it's
    // too big to go into the prompt whole (then searched in this chat).
    let skip = chat_only && chat.is_whole_in_prompt(&doc_id);
    vector.set_analysis(&doc_id, if skip { "skip" } else { "go" })?;
    drop(chat);
    if !skip {
        tauri::async_runtime::spawn(async move {
            let report = |p: &crate::engine::vector::Preparing| {
                let _ = app.emit("documents-preparing", p);
            };
            if let Err(e) = vector.fill_missing_embeddings_with(report).await {
                eprintln!("Background indexing failed: {}", e);
            }
        });
    }
    Ok(())
}

/// Stops analysing these documents after the batch that is running.
/// What's done is kept; resume_documents carries on from there.
#[tauri::command]
pub async fn pause_documents(
    doc_ids: Vec<String>,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.vector.lock().await.set_paused(&doc_ids, true)
}

#[tauri::command]
pub async fn resume_documents(
    doc_ids: Vec<String>,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let vector_store = state.vector.lock().await.clone();
    vector_store.set_paused(&doc_ids, false)?;
    // Same background run as after an import; if one is already going
    // it picks these up at its next batch.
    tauri::async_runtime::spawn(async move {
        let report = |p: &crate::engine::vector::Preparing| {
            let _ = app.emit("documents-preparing", p);
        };
        if let Err(e) = vector_store.fill_missing_embeddings_with(report).await {
            eprintln!("Background indexing failed: {}", e);
        }
    });
    Ok(())
}
