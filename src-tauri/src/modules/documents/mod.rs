use crate::engine::chat::ChatEngine;
use crate::engine::tools::{BoxFuture, ToolContext, ToolDefinition, ToolHandler};
use crate::engine::vector::VectorStore;

// Documents under the prompt-stuffing limit appear directly in
// [ATTACHED DOCUMENTS]; anything larger is only in [INDEXED DOCUMENTS],
// which is why the model needs to know these tools exist for both cases.
const DOCS_PROMPT: &str = "\
When documents are attached (shown in [ATTACHED DOCUMENTS] above), \
answer the user's questions based on their content directly. \
For documents listed under [INDEXED DOCUMENTS], the passages most related to the \
user's message are already shown under [RELEVANT PASSAGES]: answer from them when \
they cover the question, citing the page when one is given. \
When they don't, or when you need to find a \
specific passage rather than read a whole document, use search_documents. \
Use get_document_content when the user wants the full text of one named document — \
its output is prefixed with [Page N] markers wherever the source is a PDF, so you can \
cite the page a passage came from. \
Use list_documents when the user asks which files are in this chat, or how many pages \
a document has (page_count). \
Use search_documents when the user asks which page something is on — each result \
includes a \"page\" field (null for non-PDF documents); cite it directly rather than \
guessing. \
You can't delete documents: if the user asks to, tell them to delete it from the \
Documents page. \
If no documents are attached or indexed, let the user know they can import files. \
If text from a scanned or photographed page looks unclear or garbled in places, you can \
mention gently that a few details might not be fully accurate — but never use the word \
\"OCR\" or explain the technical reason; the user doesn't need to know how the text was \
extracted, just that it's worth double-checking.";

const GET_CONTENT_CHAR_CAP: usize = 20000;

pub fn register(chat: &mut ChatEngine, vector: VectorStore) {
    chat.set_module_prompt(DOCS_PROMPT);

    let v = vector.clone();
    chat.tools.register(
        ToolDefinition {
            name: "list_documents".to_string(),
            description: "List the documents selected in this conversation (all imported \
                          documents if none are selected). No args needed."
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {}
            }),
        },
        Box::new(move |_args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                // Every document gets a page count (a PDF's real one, else
                // worked out from its text): never null for the model.
                let mut docs = v.list_documents()?;
                for d in docs.iter_mut() {
                    if d["page_count"].is_null() {
                        let id = d["id"].as_str().unwrap_or_default().to_string();
                        d["page_count"] = v.page_count(&id).into();
                    }
                }
                if ctx.doc_ids.is_empty() {
                    docs.retain(|d| !d["id"].as_str().is_some_and(|id| ctx.hidden_doc_ids.iter().any(|h| h == id)));
                    return Ok(serde_json::json!({ "documents": docs, "count": docs.len() }));
                }
                // Only the selected ones: given every import with a flag,
                // a small model named the newest file instead of the
                // selected one. The rest is just counted.
                let total = docs.len();
                let selected: Vec<serde_json::Value> = docs
                    .into_iter()
                    .filter(|d| {
                        d["id"]
                            .as_str()
                            .is_some_and(|id| ctx.doc_ids.iter().any(|s| s == id))
                    })
                    .collect();
                Ok(serde_json::json!({
                    "documents": selected,
                    "count": selected.len(),
                    "other_documents_not_in_this_chat": total - selected.len(),
                }))
            }) as BoxFuture
        }) as ToolHandler,
    );

    let v = vector.clone();
    chat.tools.register(
        ToolDefinition {
            name: "search_documents".to_string(),
            description:
                "Search the documents selected in this conversation (all documents if none \
                           are selected) for passages relevant to a query. \
                           Args: {\"query\": \"what to look for\", \"limit\": 5}"
                    .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to search for" },
                    "limit": { "type": "integer", "description": "Max results", "default": 5 }
                },
                "required": ["query"]
            }),
        },
        Box::new(move |args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                let query = args["query"].as_str().ok_or("Missing query")?.to_string();
                let limit = args["limit"].as_i64().unwrap_or(5).max(1) as usize;

                let scope = scope(&v, &ctx)?;
                if scope.as_ref().is_some_and(|ids| ids.is_empty()) {
                    return Ok(serde_json::json!({ "results": [], "count": 0 }));
                }
                let results = v
                    .search(&query, limit, scope.as_deref())
                    .await
                    .map_err(|e| e.to_string())?;

                Ok(serde_json::json!({
                    "results": results.iter().map(|c| serde_json::json!({
                        "filename": c.filename,
                        "chunk_index": c.chunk_index,
                        "content": c.content,
                        "relevance": c.score,
                        "page": c.page_number
                    })).collect::<Vec<_>>(),
                    "count": results.len()
                }))
            }) as BoxFuture
        }) as ToolHandler,
    );

    let v = vector.clone();
    chat.tools.register(
        ToolDefinition {
            name: "get_document_content".to_string(),
            description: "Get the full text of one specific imported document by filename. \
                           Args: {\"filename\": \"the document's filename\"}".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "filename": { "type": "string", "description": "Exact filename as shown by list_documents" }
                },
                "required": ["filename"]
            }),
        },
        Box::new(move |args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                let filename = args["filename"].as_str().ok_or("Missing filename")?.to_string();
                // Only a file this chat may read (not another chat's own),
                // read by its id: two files can share a name ("scan.pdf"),
                // and reading by name would mix in the other one's text.
                // The newest readable one wins (the list is newest first).
                let allowed = scope(&v, &ctx)?;
                let doc_id = v
                    .list_documents()?
                    .iter()
                    .filter(|d| d["filename"] == filename.as_str())
                    .filter_map(|d| d["id"].as_str().map(str::to_string))
                    .find(|id| allowed.as_ref().is_none_or(|ids| ids.iter().any(|i| i == id)))
                    .ok_or_else(|| format!("No document found with filename '{}'", filename))?;
                let (content, truncated) = v.get_document_content_by_id(&doc_id, GET_CONTENT_CHAR_CAP)?;
                Ok(serde_json::json!({
                    "filename": filename,
                    "content": content,
                    "truncated": truncated
                }))
            }) as BoxFuture
        }) as ToolHandler,
    );
    register_table_tools(chat, vector.clone());

    // No delete tool on purpose: a misread request, or instructions hidden
    // in an imported document, must never be able to delete the user's
    // files. Deleting is done by the user on the Documents page.
}

/// The documents a tool may read: the ones selected in this chat, else
/// every document but other chats' chat-only files. None = all of them.
fn scope(v: &VectorStore, ctx: &ToolContext) -> Result<Option<Vec<String>>, String> {
    if !ctx.doc_ids.is_empty() {
        return Ok(Some(ctx.doc_ids.clone()));
    }
    if ctx.hidden_doc_ids.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        v.list_documents()?
            .iter()
            .filter_map(|d| d["id"].as_str())
            .filter(|id| !ctx.hidden_doc_ids.iter().any(|h| h == id))
            .map(str::to_string)
            .collect(),
    ))
}

/// The tables of the documents in scope (tables::list reads all of them
/// for no ids, so an empty scope is answered here).
fn table_scope(v: &VectorStore, ctx: &ToolContext) -> Result<Vec<crate::engine::tables::TableInfo>, String> {
    match scope(v, ctx)? {
        Some(ids) if ids.is_empty() => Ok(Vec::new()),
        Some(ids) => crate::engine::tables::list(v.db(), &ids),
        None => crate::engine::tables::list(v.db(), &[]),
    }
}

/// Questions about numbers in spreadsheets, computed by Efitra over every
/// row (engine::tables). `query_sql` is the eval's other version (the
/// model writes SQL): with EFITRA_TABLE_SQL set it replaces query_table.
fn register_table_tools(chat: &mut ChatEngine, vector: VectorStore) {
    // The eval's switch, in development and tests only.
    let sql = cfg!(any(debug_assertions, test)) && std::env::var_os("EFITRA_TABLE_SQL").is_some();
    let v = vector.clone();
    if !sql {
        chat.tools.register(
        ToolDefinition {
            name: "query_table".to_string(),
            description: "Compute a number from a table listed under [TABLES], exactly, over every row: \
                sum, average, min, max, count, list (rows) or distinct (values). \
                Args: {\"file\": \"sales.csv\", \"filters\": [{\"column\": \"region\", \"op\": \"=\", \"value\": \"North\"}, \
                {\"column\": \"date\", \"op\": \"=\", \"value\": \"2025\"}], \"operation\": \"sum\", \"column\": \"revenue\"}. \
                \"column\" is the column computed on; use the exact column names from [TABLES]. \
                Filter ops: = != > < >= <= contains in between empty. On a date column, \"2025\" means the year 2025 \
                and \"2025-03\" March 2025; \"between\" takes [\"2025-01\", \"2025-06\"]. \
                Only when the user asks for one result per group (\"per region\", \"each year\"), add \"group_by\": \"region\" \
                (a date column groups by year, or by month with \"group_part\": \"month\"); \"order\": \"desc\" with \
                \"limit\": 1 gives the top one. Add \"sheet\" when the file has several."
                .to_string(),
            parameters: serde_json::json!({ "type": "object" }),
        },
        Box::new(move |args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                let tables = table_scope(&v, &ctx)?;
                crate::engine::tables::run_query(v.db(), &tables, &args)
            }) as BoxFuture
        }) as ToolHandler,
    );
    }

    let v = vector.clone();
    chat.tools.register(
        ToolDefinition {
            name: "describe_table".to_string(),
            description: "Show a table's columns with their values or ranges, and its first rows. \
                Only when [TABLES] doesn't say which column or value to use. Args: {\"file\": \"sales.csv\"}"
                .to_string(),
            parameters: serde_json::json!({ "type": "object" }),
        },
        Box::new(move |args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                let tables = table_scope(&v, &ctx)?;
                let t = crate::engine::tables::pick(&tables, &args, &[])?;
                Ok(crate::engine::tables::describe(v.db(), t))
            }) as BoxFuture
        }) as ToolHandler,
    );

    if !sql {
        return;
    }
    let v = vector;
    chat.tools.register(
        ToolDefinition {
            name: "query_sql".to_string(),
            description: "Run one SQLite SELECT on a table listed under [TABLES], named data in the query. \
                Dates are text like '2025-03-01'. \
                Args: {\"file\": \"sales.csv\", \"sql\": \"SELECT SUM(revenue) FROM data WHERE region = 'North' AND date LIKE '2025%'\"}"
                .to_string(),
            parameters: serde_json::json!({ "type": "object" }),
        },
        Box::new(move |args: serde_json::Value, ctx: ToolContext| {
            let v = v.clone();
            Box::pin(async move {
                let tables = table_scope(&v, &ctx)?;
                crate::engine::tables::run_sql(v.db(), &tables, &args)
            }) as BoxFuture
        }) as ToolHandler,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::db::Database;
    use crate::engine::llm::LocalClient;
    use crate::engine::tools::ToolCall;

    /// Two files called "scan.pdf": reading one by name never mixes in the
    /// other, and another chat's own file stays out of reach.
    #[tokio::test]
    async fn same_name_files_are_never_mixed() {
        let db = Database::in_memory();
        let v = VectorStore::offline(db.clone());
        v.init_tables().unwrap();
        let a = v.add_document("scan.pdf", "", "Medical letter for Zebraquartz.", None, None, Some("chat-a")).unwrap();
        v.set_chat_only(&a, Some("chat-a")).unwrap();
        let b = v.add_document("scan.pdf", "", "Rental contract, 920 euros a month.", None, None, Some("chat-b")).unwrap();
        let mut chat = ChatEngine::new(db, LocalClient::new());
        register(&mut chat, v);
        let call = ToolCall { tool: "get_document_content".into(), args: serde_json::json!({ "filename": "scan.pdf" }) };
        let read = |ctx: ToolContext| {
            let call = call.clone();
            let chat = &chat;
            async move {
                let r = chat.tools.execute(&call, ctx).await;
                assert!(r.success, "{:?}", r.data);
                r.data["content"].as_str().unwrap().to_string()
            }
        };
        let selected = read(ToolContext { doc_ids: vec![b.clone()], hidden_doc_ids: vec![] }).await;
        assert!(selected.contains("Rental") && !selected.contains("Zebraquartz"), "{selected}");
        let unselected = read(ToolContext { doc_ids: vec![], hidden_doc_ids: vec![a.clone()] }).await;
        assert!(unselected.contains("Rental") && !unselected.contains("Zebraquartz"), "{unselected}");
    }
}
