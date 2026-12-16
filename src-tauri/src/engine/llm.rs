//! The local model: chat with it through the llama.cpp server Efitra runs
//! (engine::llama), and the list of models downloaded on this computer.

use reqwest::Client;
use serde::{Deserialize, Serialize};

// Clone so a long request can run on a copy without holding the chat lock
// (reqwest's Client is a cheap handle to a shared pool).
#[derive(Clone)]
pub struct LocalClient {
    client: Client,
    pub model: String,
    /// Context window the model needs. None: the smallest Efitra uses
    /// (context::MIN_CTX). A server with less is restarted with this much.
    pub num_ctx: Option<u32>,
    /// Some(false) turns off a reasoning model's thinking step. None keeps
    /// the model's default.
    pub think: Option<bool>,
}

/// llama-server's OpenAI-style chat request.
#[derive(Serialize)]
struct ChatRequest {
    messages: Vec<Message>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_format: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<serde_json::Value>,
    /// 0 for choices that must not vary (the tool and its filters); None
    /// keeps the server's default for written answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Message {
    pub role: String,
    pub content: String,
}

#[derive(Deserialize)]
struct ChatResponse {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: ChoiceMessage,
}

#[derive(Deserialize)]
struct ChoiceMessage {
    /// The answer; a reasoning model's thinking comes separately, in
    /// `reasoning_content`, and isn't shown.
    #[serde(default)]
    content: Option<String>,
}

/// llama-server answers errors as {"error": {"message": "..."}}; show that
/// message rather than an empty reply or a JSON parsing error.
fn local_model_error(model: &str, body: &str) -> String {
    let detail = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string());
    format!("The local model \"{}\" couldn't answer: {}", model, detail)
}

impl LocalClient {
    pub fn new() -> Self {
        Self {
            client: super::http::client(super::http::LOCAL_CHAT),
            model: "qwen3.5:4b".to_string(),
            num_ctx: None,
            think: None,
        }
    }

    /// The chat server, started with this client's model if it isn't
    /// running it, and restarted if it has less context than `num_ctx`.
    async fn endpoint(&self) -> Result<super::llama::Endpoint, Box<dyn std::error::Error>> {
        let ctx = self.num_ctx.unwrap_or(super::context::MIN_CTX);
        Ok(super::llama::ensure(super::llama::Role::Chat, &self.model, ctx).await?)
    }

    fn request(&self, messages: &[Message], json_schema: Option<serde_json::Value>, stream: bool) -> ChatRequest {
        ChatRequest {
            // Qwen's chat template refuses a system message anywhere but
            // first ("System message must be at the beginning"), and Efitra
            // adds instructions after the user's message (the tool choice,
            // a tool's result). Those go as user messages, in place.
            // Ministral's template refuses two messages in a row with the
            // same role ("roles must alternate"), so those are joined.
            messages: messages.iter().enumerate().fold(Vec::<Message>::new(), |mut out, (i, m)| {
                let role = if m.role == "system" && i > 0 { "user" } else { m.role.as_str() };
                match out.last_mut() {
                    Some(last) if last.role == role && role != "system" => {
                        last.content.push_str("\n\n");
                        last.content.push_str(&m.content);
                    }
                    _ => out.push(Message { role: role.into(), content: m.content.clone() }),
                }
                out
            }),
            stream,
            response_format: json_schema.map(|schema| {
                serde_json::json!({ "type": "json_schema", "json_schema": { "name": "answer", "schema": schema } })
            }),
            // Qwen's chat template reads this; others ignore it.
            chat_template_kwargs: (self.think == Some(false)).then(|| serde_json::json!({ "enable_thinking": false })),
            temperature: None,
        }
    }

    /// Whether the local runtime (llama.cpp) is installed. It starts when a
    /// model is first used, so there is nothing to wait for.
    pub async fn is_available(&self) -> Result<bool, Box<dyn std::error::Error>> {
        Ok(super::llama::installed())
    }

    /// Downloaded chat models, for the model picker, largest first: the app
    /// starts on the first, so the most capable one downloaded. The
    /// embedding model is left out.
    pub async fn list_models(&self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        Ok(self.list_models_with_size().await?.into_iter().rev().map(|(name, _)| name).collect())
    }

    /// Downloaded chat models (the list's and added ones) with their size
    /// on disk, smallest first, for Settings > Models.
    pub async fn list_models_with_size(&self) -> Result<Vec<(String, u64)>, Box<dyn std::error::Error>> {
        let tags = super::models::CATALOG
            .iter()
            .map(|m| m.tag.to_string())
            .chain(super::models::custom_models().into_iter().map(|m| m.tag));
        let mut models: Vec<(String, u64)> = tags
            .filter_map(|tag| {
                let size = std::fs::metadata(super::models::model_path(&tag)?).ok()?.len();
                Some((tag, size))
            })
            .collect();
        models.sort_by_key(|(_, size)| *size);
        Ok(models)
    }

    /// Every downloaded model, the embedding model included.
    pub async fn installed_models(&self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let mut models = self.list_models().await?;
        if super::models::model_path(super::models::EMBEDDING.tag).is_some() {
            models.push(super::models::EMBEDDING.tag.to_string());
        }
        Ok(models)
    }

    /// Sends a request to the chat server, once more if sending failed: a
    /// connection the server had already closed fails at once ("error
    /// sending request", seen in our table eval runs), and nothing was
    /// answered yet, so asking again is safe.
    async fn send(&self, body: &ChatRequest) -> Result<reqwest::Response, Box<dyn std::error::Error>> {
        let ep = self.endpoint().await?;
        let post = || self.client.post(format!("{}/v1/chat/completions", ep.base_url)).bearer_auth(&ep.key).json(body).send();
        match post().await {
            Ok(resp) => Ok(resp),
            Err(e) if e.is_request() || e.is_connect() => {
                eprintln!("[llm] sending failed ({e}), trying once more");
                let ep = self.endpoint().await?;
                Ok(self.client.post(format!("{}/v1/chat/completions", ep.base_url)).bearer_auth(&ep.key).json(body).send().await?)
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn chat(
        &self,
        messages: &[Message],
        json_schema: Option<serde_json::Value>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let resp = self.send(&self.request(messages, json_schema, false)).await?;
        if !resp.status().is_success() {
            return Err(local_model_error(&self.model, &resp.text().await.unwrap_or_default()).into());
        }
        let resp: ChatResponse = resp.json().await?;
        Ok(resp.choices.into_iter().next().and_then(|c| c.message.content).unwrap_or_default())
    }

    /// Same as `chat` at temperature 0: the same question gets the same
    /// tool and filters every time (the tool choice, table steps).
    pub async fn chat_exact(
        &self,
        messages: &[Message],
        json_schema: Option<serde_json::Value>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut request = self.request(messages, json_schema, false);
        request.temperature = Some(0.0);
        let resp = self.send(&request).await?;
        if !resp.status().is_success() {
            return Err(local_model_error(&self.model, &resp.text().await.unwrap_or_default()).into());
        }
        let resp: ChatResponse = resp.json().await?;
        Ok(resp.choices.into_iter().next().and_then(|c| c.message.content).unwrap_or_default())
    }

    /// Same as `chat`, but streams the answer (server-sent events) and calls
    /// `on_piece` with each piece of text as it arrives (the chat shows it
    /// being written). Still returns the full text at the end. Dropping the
    /// future closes the request, which stops the generation.
    pub async fn chat_stream_with(
        &self,
        messages: &[Message],
        format: Option<serde_json::Value>,
        mut on_piece: impl FnMut(&str),
    ) -> Result<String, Box<dyn std::error::Error>> {
        use futures_util::StreamExt;

        let resp = self.send(&self.request(messages, format, true)).await?;
        if !resp.status().is_success() {
            return Err(local_model_error(&self.model, &resp.text().await.unwrap_or_default()).into());
        }

        let mut byte_stream = resp.bytes_stream();
        let mut full = String::new();
        // Events are "data: {json}" lines, but chunk boundaries from the
        // HTTP stream don't line up with line boundaries: buffer until a
        // full line is available before parsing it. Bytes, not text: an "é"
        // is two bytes, and a chunk can end between them.
        let mut line_buf: Vec<u8> = Vec::new();

        while let Some(chunk) = byte_stream.next().await {
            line_buf.extend_from_slice(&chunk?);

            while let Some(pos) = line_buf.iter().position(|&b| b == b'\n') {
                let bytes: Vec<u8> = line_buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&bytes).trim().to_string();
                let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                    continue;
                };
                if data == "[DONE]" {
                    return Ok(full);
                }
                let Ok(parsed) = serde_json::from_str::<serde_json::Value>(data) else {
                    continue;
                };
                // A failure mid-stream comes as an "error" event.
                if !parsed["error"].is_null() {
                    return Err(local_model_error(&self.model, data).into());
                }
                if let Some(piece) = parsed["choices"][0]["delta"]["content"].as_str() {
                    if !piece.is_empty() {
                        full.push_str(piece);
                        on_piece(piece);
                    }
                }
            }
        }

        Ok(full)
    }

    /// Whether exactly this model (name and tag) is installed. Embedding
    /// models count, unlike in `list_models`.
    pub async fn has_model(&self, model_name: &str) -> bool {
        self.installed_models()
            .await
            .map(|models| models.iter().any(|m| m == model_name))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> Vec<Message> {
        vec![Message { role: "user".into(), content: text.into() }]
    }

    /// Later system messages become user ones, and roles in a row are
    /// joined, so strict templates (Ministral) see user/assistant turns.
    #[test]
    fn roles_alternate_in_requests() {
        let msg = |role: &str, content: &str| Message { role: role.into(), content: content.into() };
        let sent = LocalClient::new().request(
            &[msg("system", "rules"), msg("user", "q1"), msg("assistant", "a1"), msg("user", "q2"), msg("system", "tool result")],
            None,
            false,
        );
        let roles: Vec<&str> = sent.messages.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user"]);
        assert_eq!(sent.messages[3].content, "q2\n\ntool result");
    }

    /// The chat client on llama-server, with the shapes of answer the app
    /// asks for (needs the runtime and qwen3.5:4b in the models folder).
    #[tokio::test]
    #[ignore]
    async fn chats_streams_and_follows_schemas() {
        let _turn = super::super::llama::CHAT_TEST_LOCK.lock().await;
        let mut llm = LocalClient::new();
        llm.think = Some(false);

        let mut pieces = 0;
        let limit = std::time::Duration::from_secs(120);
        let streamed = tokio::time::timeout(limit, llm.chat_stream_with(&user("Count from 1 to 5, digits only."), None, |_| pieces += 1))
            .await
            .expect("stream timed out")
            .unwrap();
        eprintln!("streamed {streamed:?}");
        assert!(streamed.contains('5') && pieces > 1, "{streamed:?} in {pieces} pieces");

        // The tool router's, the double-check's and the journal draft's.
        let router = serde_json::json!({
            "type": "object",
            "properties": { "tool": { "type": "string", "enum": ["web_search", "none"] }, "args": { "type": "object" } },
            "required": ["tool", "args"]
        });
        let review = serde_json::json!({
            "type": "array",
            "items": { "type": "object", "properties": { "text": { "type": "string" }, "reason": { "type": "string" } }, "required": ["text", "reason"] }
        });
        let list = serde_json::json!({ "type": "array", "items": { "type": "string" } });
        let draft = serde_json::json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": ["task", "reflection"] }, "title": { "type": "string" },
                "key_facts": list, "dates": list
            },
            "required": ["kind", "title", "key_facts", "dates"]
        });
        // Instructions after the user's message, as the tool choice sends.
        let mut later_system = vec![Message { role: "system".into(), content: "You are a helpful assistant.".into() }];
        later_system.extend(user("hey"));
        later_system.push(Message { role: "system".into(), content: "Reply with one word.".into() });
        let out = tokio::time::timeout(limit, llm.chat(&later_system, None)).await.expect("chat timed out").unwrap();
        assert!(!out.trim().is_empty());

        for (prompt, schema) in [
            ("Which tool do you need to say hello? Answer as JSON.", router),
            ("List personal details in: 'Call Anna on 0701234567.' Answer as JSON.", review),
            ("Draft a journal entry: dentist on 12 May, bring the X-rays. Answer as JSON.", draft),
        ] {
            let out = tokio::time::timeout(limit, llm.chat(&user(prompt), Some(schema.clone()))).await.expect("chat timed out").unwrap();
            eprintln!("{out}");
            let v: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
            if let Some(required) = schema["required"].as_array() {
                for key in required {
                    assert!(!v[key.as_str().unwrap()].is_null(), "{key} missing in {out}");
                }
            } else {
                assert!(v.is_array(), "{out}");
            }
        }
        super::super::llama::stop(super::super::llama::Role::Chat).await;
    }
}
