use reqwest::Client;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RemoteProvider {
    pub id: String,
    pub name: String,
    pub api_url: String,
    /// Never serialized: the key lives in the OS credential store (see
    /// `secrets`), not in the settings row or anything sent to the UI.
    /// Still deserialized so keys saved by older builds can be migrated.
    #[serde(default, skip_serializing)]
    pub api_key: String,
    pub model: String,
}

#[derive(Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicContent>,
    stop_reason: Option<String>,
}

/// Replies can contain thinking blocks before the text, so only `text`
/// blocks carry the answer.
#[derive(Deserialize)]
struct AnthropicContent {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    text: String,
}

/// An HTTP error from a provider. Typed (rather than a plain string) so
/// callers can tell "this model doesn't exist" apart from other failures.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    body: String,
    message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// Providers answer an unknown or retired model ID with a 404, or with
    /// a 400 that names the model.
    pub fn is_unknown_model(&self) -> bool {
        let body = self.body.to_lowercase();
        self.status == 404
            || (self.status == 400
                && body.contains("model")
                && ["not found", "invalid", "does not exist", "not exist"]
                    .iter()
                    .any(|s| body.contains(s)))
    }
}

/// Turns a provider's raw HTTP error into something a non-technical user
/// can act on. The raw body is kept at the end for troubleshooting.
fn api_error(provider: &RemoteProvider, status: reqwest::StatusCode, body: &str) -> ApiError {
    let hint = match status.as_u16() {
        401 | 403 => "The API key was refused. Check that it was copied in full and is still active.",
        402 => "This account has no credit left. Add billing on the provider's website.",
        404 => "The provider doesn't recognize the model Efitra asked for.",
        429 => "Too many requests, or this key's usage limit was reached. Free and trial keys have low limits. Wait a minute and try again.",
        500..=599 => "The provider's service is having problems. Try again in a few minutes.",
        _ => "The request failed.",
    };
    ApiError {
        status: status.as_u16(),
        body: body.to_string(),
        message: format!("{}: {} ({} {})", provider.name, hint, status.as_u16(), body.trim()),
    }
}

#[derive(Serialize)]
struct OpenAIRequest {
    model: String,
    messages: Vec<OpenAIMessage>,
}

#[derive(Serialize)]
struct OpenAIMessage {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct OpenAIResponse {
    choices: Vec<OpenAIChoice>,
}

#[derive(Deserialize)]
struct OpenAIChoice {
    message: OpenAIChoiceMessage,
}

#[derive(Deserialize)]
struct OpenAIChoiceMessage {
    content: String,
}


pub struct RemoteClient {
    client: Client,
}

impl RemoteClient {
    pub fn new() -> Self {
        Self {
            client: super::http::client(super::http::CLOUD),
        }
    }

    pub async fn chat(
        &self,
        provider: &RemoteProvider,
        message: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        match provider.id.as_str() {
            "claude" => self.chat_anthropic(provider, message).await,
            _ => self.chat_openai_compatible(provider, message).await,
        }
    }

    /// Sends a message and calls `on_piece` with each piece of the reply as
    /// it arrives, so the chat can show it being written. Returns the full
    /// reply at the end.
    pub async fn chat_stream(
        &self,
        provider: &RemoteProvider,
        message: &str,
        on_piece: &mut (dyn FnMut(&str) + Send),
    ) -> Result<String, Box<dyn std::error::Error>> {
        match provider.id.as_str() {
            "claude" => self.stream_anthropic(provider, message, on_piece).await,
            _ => self.stream_openai_compatible(provider, message, on_piece).await,
        }
    }

    async fn chat_anthropic(
        &self,
        provider: &RemoteProvider,
        message: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let request = serde_json::json!({
            "model": provider.model,
            "max_tokens": 16000,
            "messages": [{ "role": "user", "content": message }],
        });

        let resp = self
            .client
            .post(&provider.api_url)
            .header("x-api-key", &provider.api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&request)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(api_error(provider, status, &body).into());
        }

        let parsed: AnthropicResponse = resp.json().await?;
        if parsed.stop_reason.as_deref() == Some("refusal") {
            return Err(format!("{} declined to answer this request.", provider.name).into());
        }
        Ok(parsed
            .content
            .iter()
            .filter(|c| c.kind == "text")
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join(""))
    }

    async fn chat_openai_compatible(
        &self,
        provider: &RemoteProvider,
        message: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let request = OpenAIRequest {
            model: provider.model.clone(),
            messages: vec![OpenAIMessage {
                role: "user".to_string(),
                content: message.to_string(),
            }],
        };

        let resp = self
            .client
            .post(&provider.api_url)
            .header("Authorization", format!("Bearer {}", provider.api_key))
            .header("content-type", "application/json")
            .json(&request)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(api_error(provider, status, &body).into());
        }

        let parsed: OpenAIResponse = resp.json().await?;
        Ok(parsed
            .choices
            .first()
            .map(|c| c.message.content.clone())
            .unwrap_or_default())
    }

    async fn stream_anthropic(
        &self,
        provider: &RemoteProvider,
        message: &str,
        on_piece: &mut (dyn FnMut(&str) + Send),
    ) -> Result<String, Box<dyn std::error::Error>> {
        let request = serde_json::json!({
            "model": provider.model,
            "max_tokens": 16000,
            "stream": true,
            "messages": [{ "role": "user", "content": message }],
        });

        let resp = self
            .client
            .post(&provider.api_url)
            .header("x-api-key", &provider.api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&request)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(api_error(provider, status, &body).into());
        }

        let mut full = String::new();
        let mut refused = false;
        for_each_sse_data(resp, |data| {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(data) else {
                return Ok(());
            };
            match event["type"].as_str().unwrap_or("") {
                // Thinking arrives as other delta types: only text is the answer.
                "content_block_delta" if event["delta"]["type"] == "text_delta" => {
                    if let Some(piece) = event["delta"]["text"].as_str() {
                        full.push_str(piece);
                        on_piece(piece);
                    }
                }
                "message_delta" => {
                    refused |= event["delta"]["stop_reason"] == "refusal";
                }
                // An overload or other failure after the stream started.
                "error" => {
                    let msg = event["error"]["message"].as_str().unwrap_or(data);
                    return Err(format!("{}: {}", provider.name, msg).into());
                }
                _ => {}
            }
            Ok(())
        })
        .await?;

        if refused {
            return Err(format!("{} declined to answer this request.", provider.name).into());
        }
        Ok(full)
    }

    async fn stream_openai_compatible(
        &self,
        provider: &RemoteProvider,
        message: &str,
        on_piece: &mut (dyn FnMut(&str) + Send),
    ) -> Result<String, Box<dyn std::error::Error>> {
        let request = serde_json::json!({
            "model": provider.model,
            "stream": true,
            "messages": [{ "role": "user", "content": message }],
        });

        let resp = self
            .client
            .post(&provider.api_url)
            .header("Authorization", format!("Bearer {}", provider.api_key))
            .header("content-type", "application/json")
            .json(&request)
            .send()
            .await?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(api_error(provider, status, &body).into());
        }

        let mut full = String::new();
        for_each_sse_data(resp, |data| {
            let Ok(event) = serde_json::from_str::<serde_json::Value>(data) else {
                return Ok(());
            };
            if let Some(msg) = event["error"]["message"].as_str() {
                return Err(format!("{}: {}", provider.name, msg).into());
            }
            if let Some(piece) = event["choices"][0]["delta"]["content"].as_str() {
                if !piece.is_empty() {
                    full.push_str(piece);
                    on_piece(piece);
                }
            }
            Ok(())
        })
        .await?;
        Ok(full)
    }

    /// Every model ID the provider's own list endpoint returns. Callers
    /// intersect it with Efitra's curated list, so this doesn't filter by
    /// type; it only drops models Mistral marks as being retired.
    pub async fn list_models(
        &self,
        provider: &RemoteProvider,
    ) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let req = if provider.id == "claude" {
            // Anthropic pages its list (20 by default, 1000 max).
            self.client
                .get(provider.api_url.replace("/messages", "/models?limit=1000"))
                .header("x-api-key", &provider.api_key)
                .header("anthropic-version", "2023-06-01")
        } else {
            self.client
                .get(provider.api_url.replace("/chat/completions", "/models"))
                .header("Authorization", format!("Bearer {}", provider.api_key))
        };
        let resp = req.send().await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(api_error(provider, status, &body).into());
        }
        let parsed: serde_json::Value = resp.json().await?;
        Ok(parsed["data"]
            .as_array()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|e| e["deprecation"].is_null())
                    .filter_map(|e| e["id"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }
}

/// Reads a server-sent-events body and calls `on_data` with each `data:`
/// payload, stopping at `[DONE]`. Network chunks don't line up with lines,
/// or even with UTF-8 characters, so bytes are buffered until a whole line
/// is in.
async fn for_each_sse_data(
    resp: reqwest::Response,
    mut on_data: impl FnMut(&str) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::StreamExt;

    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk?);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim_end().strip_prefix("data:") else {
                continue;
            };
            let data = data.trim_start();
            if data == "[DONE]" {
                return Ok(());
            }
            on_data(data)?;
        }
    }
    Ok(())
}
