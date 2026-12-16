use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolCall {
    pub tool: String,
    pub args: serde_json::Value,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ToolResult {
    pub tool: String,
    pub success: bool,
    pub data: serde_json::Value,
}

pub type BoxFuture = Pin<Box<dyn Future<Output = Result<serde_json::Value, String>> + Send>>;

// Async so handlers (like search_documents, which awaits a local embed
// call) can do real async work directly. Previously this was a sync `Fn`
// and one handler reached for `tauri::async_runtime::block_on` to bridge
// into async code — that panics ("cannot start a runtime from within a
// runtime") because tool execution already runs on a tokio worker thread
// driving the chat command's own async task.
pub type ToolHandler = Box<dyn Fn(serde_json::Value, ToolContext) -> BoxFuture + Send + Sync>;

/// What a tool needs to know about the conversation it's called from.
#[derive(Clone, Default)]
pub struct ToolContext {
    /// Documents selected (ticked) in this conversation. Document search
    /// looks only in these; empty means search all documents.
    pub doc_ids: Vec<String>,
    /// Other chats' chat-only files: left out when `doc_ids` is empty.
    pub hidden_doc_ids: Vec<String>,
}

// Clone (handlers are shared via Arc) so a chat turn can take its own copy
// and run tools after the chat lock is released.
#[derive(Clone)]
pub struct ToolRegistry {
    definitions: Vec<ToolDefinition>,
    handlers: HashMap<String, Arc<ToolHandler>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            definitions: Vec::new(),
            handlers: HashMap::new(),
        }
    }

    pub fn register(&mut self, definition: ToolDefinition, handler: ToolHandler) {
        self.handlers.insert(definition.name.clone(), Arc::new(handler));
        self.definitions.push(definition);
    }

    pub fn definitions(&self) -> &[ToolDefinition] {
        &self.definitions
    }

    pub async fn execute(&self, call: &ToolCall, ctx: ToolContext) -> ToolResult {
        match self.handlers.get(&call.tool) {
            Some(handler) => match handler(call.args.clone(), ctx).await {
                Ok(data) => ToolResult {
                    tool: call.tool.clone(),
                    success: true,
                    data,
                },
                Err(e) => ToolResult {
                    tool: call.tool.clone(),
                    success: false,
                    data: serde_json::json!({ "error": e }),
                },
            },
            None => ToolResult {
                tool: call.tool.clone(),
                success: false,
                data: serde_json::json!({ "error": format!("Unknown tool: {}", call.tool) }),
            },
        }
    }

    /// The router's answer: a tool name (or "none") and its arguments. No
    /// answer text: the router used to write the full answer too, which was
    /// then thrown away and written again by a second call.
    pub fn router_schema(&self) -> serde_json::Value {
        // "none" first: most messages need no tool (with it last, Qwen 3.5
        // 4B picked search_journal, the first tool, for "hello").
        let mut tool_names = vec!["none".to_string()];
        tool_names.extend(self.definitions.iter().map(|d| d.name.clone()));
        serde_json::json!({
            "type": "object",
            "properties": {
                "tool": {
                    "type": "string",
                    "enum": tool_names
                },
                "args": { "type": "object" }
            },
            "required": ["tool", "args"]
        })
    }

    /// Reads the router's decision. llama.cpp enforces the JSON schema, but
    /// Ollama (0.17.6, before it) didn't with thinking off, so this still
    /// accepts JSON wrapped in other text, or a bare tool name. Anything
    /// else means "no tool".
    pub fn parse_decision(&self, raw: &str) -> ToolCall {
        let none = ToolCall { tool: "none".to_string(), args: serde_json::json!({}) };
        let json = serde_json::from_str::<serde_json::Value>(raw.trim()).ok().or_else(|| {
            let start = raw.find('{')?;
            let end = raw.rfind('}')?;
            (start < end).then(|| serde_json::from_str(&raw[start..=end]).ok()).flatten()
        });
        if let Some(v) = json {
            let tool = v["tool"].as_str().unwrap_or("none");
            if self.handlers.contains_key(tool) {
                let args = if v["args"].is_object() { v["args"].clone() } else { serde_json::json!({}) };
                return ToolCall { tool: tool.to_string(), args };
            }
            return none;
        }
        let word = raw.trim().trim_matches(|c: char| !c.is_alphanumeric() && c != '_');
        if self.handlers.contains_key(word) {
            return ToolCall { tool: word.to_string(), args: serde_json::json!({}) };
        }
        none
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        for name in ["search_documents", "list_documents"] {
            r.register(
                ToolDefinition { name: name.to_string(), description: String::new(), parameters: serde_json::json!({}) },
                Box::new(|_, _| Box::pin(async { Ok(serde_json::json!({})) }) as BoxFuture),
            );
        }
        r
    }

    #[test]
    fn reads_router_decisions() {
        let r = registry();
        let d = r.parse_decision(r#"{"tool": "search_documents", "args": {"query": "nfc"}}"#);
        assert_eq!(d.tool, "search_documents");
        assert_eq!(d.args["query"], "nfc");
        assert_eq!(r.parse_decision(r#"Sure: {"tool":"list_documents","args":{}} done"#).tool, "list_documents");
        assert_eq!(r.parse_decision("None").tool, "none");
        assert_eq!(r.parse_decision("list_documents").tool, "list_documents");
        assert_eq!(r.parse_decision(r#"{"tool": "delete_everything", "args": {}}"#).tool, "none");
        assert_eq!(r.parse_decision("You are 42 years old.").tool, "none");
    }
}
