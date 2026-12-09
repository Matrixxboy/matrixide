//! Anthropic Messages API provider adapter.
//!
//! Official API references:
//! - Messages: <https://docs.anthropic.com/en/api/messages>
//! - Messages streaming: <https://docs.anthropic.com/en/api/messages-streaming>
//! - Models: <https://docs.anthropic.com/en/api/models>

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use reqwest::Client;
use reqwest::header::{CONTENT_TYPE, HeaderValue};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{HttpPolicy, build_http_client_for_url, send_with_retry};
use crate::sse::{SseEvent, sse_chat_stream};
use crate::types::{
    ChatEvent, ChatRequest, ChatStream, ModelCapabilities, ModelInfo, Provider, ProviderError,
    Role, StopReason, ToolCall, Usage,
};

const DEFAULT_ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Configuration for the Anthropic Messages adapter.
#[derive(Clone)]
pub struct AnthropicConfig {
    /// Logical provider ID (typically `"anthropic"`).
    pub id: String,
    /// Base API URL (typically `"https://api.anthropic.com"`).
    pub base_url: String,
    /// Anthropic API key stored securely.
    pub api_key: SecretString,
    /// `anthropic-version` header value.
    pub api_version: String,
    /// Default `max_tokens` required by Anthropic when omitted from [`ChatRequest`].
    pub default_max_tokens: u32,
    /// Timeout and retry policy.
    pub policy: HttpPolicy,
}

impl std::fmt::Debug for AnthropicConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicConfig")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &"[REDACTED]")
            .field("api_version", &self.api_version)
            .field("default_max_tokens", &self.default_max_tokens)
            .field("policy", &self.policy)
            .finish()
    }
}

/// Provider adapter for the Anthropic Messages API.
#[derive(Debug, Clone)]
pub struct AnthropicProvider {
    config: AnthropicConfig,
    base_url: String,
    client: Client,
}

impl AnthropicProvider {
    /// Constructs a new Anthropic provider adapter.
    pub fn new(config: AnthropicConfig) -> Result<Self, ProviderError> {
        if config.id.trim().is_empty() {
            return Err(ProviderError::InvalidConfig(
                "provider id must not be empty".to_string(),
            ));
        }
        let base_url = config.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(ProviderError::InvalidConfig(
                "anthropic base_url must not be empty".to_string(),
            ));
        }
        if config.api_version.trim().is_empty() {
            return Err(ProviderError::InvalidConfig(
                "anthropic api_version must not be empty".to_string(),
            ));
        }
        let client = build_http_client_for_url(config.policy, &base_url)?;
        Ok(Self {
            config,
            base_url,
            client,
        })
    }

    /// Creates a config targeting `https://api.anthropic.com` with sensible defaults.
    #[must_use]
    pub fn default_config(api_key: SecretString) -> AnthropicConfig {
        AnthropicConfig {
            id: "anthropic".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key,
            api_version: DEFAULT_ANTHROPIC_VERSION.to_string(),
            default_max_tokens: DEFAULT_MAX_TOKENS,
            policy: HttpPolicy::default(),
        }
    }

    fn build_request_body(&self, req: &ChatRequest) -> Value {
        let mut system_parts = Vec::new();
        let mut messages: Vec<Value> = Vec::new();

        for msg in &req.messages {
            match msg.role {
                Role::System => {
                    if !msg.content.is_empty() {
                        system_parts.push(msg.content.clone());
                    }
                }
                Role::User => push_role_blocks(
                    &mut messages,
                    "user",
                    vec![json!({ "type": "text", "text": msg.content })],
                ),
                Role::Assistant => {
                    let mut blocks = Vec::new();
                    if !msg.content.is_empty() {
                        blocks.push(json!({ "type": "text", "text": msg.content }));
                    }
                    for tc in &msg.tool_calls {
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": tc.id,
                            "name": tc.name,
                            "input": tc.arguments
                        }));
                    }
                    if !blocks.is_empty() {
                        push_role_blocks(&mut messages, "assistant", blocks);
                    }
                }
                Role::Tool => {
                    let block = json!({
                        "type": "tool_result",
                        "tool_use_id": msg.tool_call_id.clone().unwrap_or_default(),
                        "content": msg.content
                    });
                    push_role_blocks(&mut messages, "user", vec![block]);
                }
            }
        }

        let mut body = serde_json::Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert(
            "max_tokens".to_string(),
            json!(req.max_tokens.unwrap_or(self.config.default_max_tokens)),
        );
        body.insert("messages".to_string(), Value::Array(messages));
        body.insert("stream".to_string(), Value::Bool(true));

        if !system_parts.is_empty() {
            body.insert(
                "system".to_string(),
                Value::String(system_parts.join("\n\n")),
            );
        }
        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "input_schema": tool.parameters
                    })
                })
                .collect();
            body.insert("tools".to_string(), Value::Array(tools));
        }
        if let Some(temp) = req.temperature {
            body.insert("temperature".to_string(), json!(temp));
        }
        if let Some(budget) = req.reasoning.as_ref().and_then(|cfg| cfg.budget_tokens) {
            body.insert(
                "thinking".to_string(),
                json!({ "type": "enabled", "budget_tokens": budget }),
            );
        }

        Value::Object(body)
    }

    fn validate_header_values(&self) -> Result<(), ProviderError> {
        HeaderValue::from_str(self.config.api_key.expose_secret())
            .map_err(|err| ProviderError::Credential(format!("invalid anthropic key: {err}")))?;
        HeaderValue::from_str(&self.config.api_version).map_err(|err| {
            ProviderError::InvalidConfig(format!("invalid anthropic-version header: {err}"))
        })?;
        Ok(())
    }
}

fn push_role_blocks(messages: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if let Some(last) = messages.last_mut()
        && last.get("role").and_then(Value::as_str) == Some(role)
        && let Some(existing) = last.get_mut("content").and_then(Value::as_array_mut)
    {
        existing.append(&mut blocks);
        return;
    }
    messages.push(json!({ "role": role, "content": blocks }));
}

#[async_trait]
impl Provider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.validate_header_values()?;
        let url = format!("{}/v1/models", self.base_url);
        let resp = send_with_retry(self.config.policy, Some(&self.config.api_key), || {
            self.client
                .get(&url)
                .header("x-api-key", self.config.api_key.expose_secret())
                .header("anthropic-version", &self.config.api_version)
        })
        .await?;

        let payload: AnthropicModelsResponse = resp
            .json()
            .await
            .map_err(|err| ProviderError::Serialization(err.to_string()))?;

        Ok(payload
            .data
            .into_iter()
            .map(|item| ModelInfo {
                id: item.id,
                provider: self.config.id.clone(),
                display_name: item.display_name,
                context_window: None,
                max_output: None,
                supports: ModelCapabilities {
                    tools: true,
                    vision: true,
                    reasoning: true,
                    streaming: true,
                    json: false,
                },
                pricing: None,
            })
            .collect())
    }

    async fn chat_stream(&self, req: ChatRequest) -> Result<ChatStream, ProviderError> {
        if req.model.trim().is_empty() {
            return Err(ProviderError::InvalidConfig(
                "chat_stream model must not be empty".to_string(),
            ));
        }
        self.validate_header_values()?;
        let url = format!("{}/v1/messages", self.base_url);
        let body = self.build_request_body(&req);

        let response = send_with_retry(self.config.policy, Some(&self.config.api_key), || {
            self.client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .header("x-api-key", self.config.api_key.expose_secret())
                .header("anthropic-version", &self.config.api_version)
                .json(&body)
        })
        .await?;

        let state = Arc::new(Mutex::new(AnthropicStreamState::default()));
        let event_state = Arc::clone(&state);
        let eof_state = state;

        Ok(sse_chat_stream(
            response,
            move |ev| handle_sse_event(&mut lock_state(&event_state), ev),
            move || flush_on_eof(&mut lock_state(&eof_state)),
        ))
    }
}

#[derive(Debug)]
struct ActiveToolBlock {
    id: String,
    name: String,
    input_json: String,
}

#[derive(Debug, Default)]
struct AnthropicStreamState {
    tool_blocks: BTreeMap<usize, ActiveToolBlock>,
    usage: Usage,
    stop_reason: Option<StopReason>,
    saw_tool_calls: bool,
    done_emitted: bool,
}

fn lock_state(mutex: &Mutex<AnthropicStreamState>) -> MutexGuard<'_, AnthropicStreamState> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn finalize_tool_block(block: ActiveToolBlock) -> Result<ChatEvent, ProviderError> {
    let trimmed = block.input_json.trim();
    let arguments = if trimmed.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(trimmed).map_err(|err| {
            ProviderError::Serialization(format!(
                "invalid anthropic tool input JSON for `{}`: {err}",
                block.name
            ))
        })?
    };
    Ok(ChatEvent::ToolCall(ToolCall {
        id: block.id,
        name: block.name,
        arguments,
    }))
}

fn handle_sse_event(
    state: &mut MutexGuard<'_, AnthropicStreamState>,
    ev: SseEvent,
) -> Result<Vec<ChatEvent>, ProviderError> {
    let data = ev.data.trim();
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let frame: AnthropicEventPayload = serde_json::from_str(data)
        .map_err(|err| ProviderError::Serialization(format!("anthropic SSE parse error: {err}")))?;

    let kind = ev
        .event
        .as_deref()
        .or(frame.kind.as_deref())
        .unwrap_or_default();

    let mut out = Vec::new();
    match kind {
        "ping" => {}
        "error" => {
            let message = frame
                .error
                .map(|e| e.message)
                .unwrap_or_else(|| "unknown anthropic stream error".to_string());
            return Err(ProviderError::Api {
                status: 500,
                message,
            });
        }
        "message_start" => {
            if let Some(usage) = frame.message.and_then(|m| m.usage) {
                state.usage.input_tokens = usage.input_tokens;
                state.usage.output_tokens = usage.output_tokens;
                state.usage.total_tokens = usage.input_tokens + usage.output_tokens;
            }
        }
        "content_block_start" => {
            if let Some(block) = frame.content_block
                && block.kind == "tool_use"
            {
                state.saw_tool_calls = true;
                state.tool_blocks.insert(
                    frame.index.unwrap_or(0),
                    ActiveToolBlock {
                        id: block.id.unwrap_or_default(),
                        name: block.name.unwrap_or_default(),
                        input_json: String::new(),
                    },
                );
            }
        }
        "content_block_delta" => {
            if let Some(delta) = frame.delta {
                match delta.kind.as_deref() {
                    Some("text_delta") => {
                        if let Some(text) = delta.text
                            && !text.is_empty()
                        {
                            out.push(ChatEvent::TextDelta(text));
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(thinking) = delta.thinking
                            && !thinking.is_empty()
                        {
                            out.push(ChatEvent::ReasoningDelta(thinking));
                        }
                    }
                    Some("input_json_delta") => {
                        let idx = frame.index.unwrap_or(0);
                        if let Some(partial) = delta.partial_json
                            && let Some(active) = state.tool_blocks.get_mut(&idx)
                        {
                            active.input_json.push_str(&partial);
                        }
                    }
                    _ => {}
                }
            }
        }
        "content_block_stop" => {
            let idx = frame.index.unwrap_or(0);
            if let Some(active) = state.tool_blocks.remove(&idx) {
                out.push(finalize_tool_block(active)?);
            }
        }
        "message_delta" => {
            if let Some(usage) = frame.usage {
                state.usage.output_tokens = usage.output_tokens;
                state.usage.total_tokens = state.usage.input_tokens + state.usage.output_tokens;
                out.push(ChatEvent::Usage(state.usage));
            }
            if let Some(reason) = frame.delta.and_then(|d| d.stop_reason) {
                state.stop_reason = Some(map_stop_reason(&reason));
            }
        }
        "message_stop" => {
            let remaining = std::mem::take(&mut state.tool_blocks);
            for (_, active) in remaining {
                out.push(finalize_tool_block(active)?);
            }
            if !state.done_emitted {
                let reason = state.stop_reason.take().unwrap_or(if state.saw_tool_calls {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                });
                state.done_emitted = true;
                out.push(ChatEvent::Done(reason));
            }
        }
        _ => {}
    }

    Ok(out)
}

fn flush_on_eof(state: &mut MutexGuard<'_, AnthropicStreamState>) -> Vec<ChatEvent> {
    let mut out = Vec::new();
    let remaining = std::mem::take(&mut state.tool_blocks);
    for (_, active) in remaining {
        if let Ok(event) = finalize_tool_block(active) {
            out.push(event);
        }
    }
    if !state.done_emitted {
        let reason = state.stop_reason.take().unwrap_or(if state.saw_tool_calls {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        });
        state.done_emitted = true;
        out.push(ChatEvent::Done(reason));
    }
    out
}

fn map_stop_reason(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "tool_use" => StopReason::ToolUse,
        "max_tokens" => StopReason::MaxTokens,
        "stop_sequence" => StopReason::StopSequence,
        other => StopReason::Other(other.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct AnthropicModelsResponse {
    #[serde(default)]
    data: Vec<AnthropicModelEntry>,
}

#[derive(Debug, Deserialize)]
struct AnthropicModelEntry {
    id: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicEventPayload {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    message: Option<AnthropicMessageStart>,
    #[serde(default)]
    content_block: Option<AnthropicContentBlock>,
    #[serde(default)]
    delta: Option<AnthropicDelta>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
    #[serde(default)]
    error: Option<AnthropicErrorPayload>,
}

#[derive(Debug, Deserialize)]
struct AnthropicMessageStart {
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Debug, Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicDelta {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    partial_json: Option<String>,
    #[serde(default)]
    stop_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct AnthropicErrorPayload {
    message: String,
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::types::{Message, ToolSpec};

    fn must<T, E: std::fmt::Debug>(res: Result<T, E>) -> T {
        match res {
            Ok(v) => v,
            Err(err) => panic!("unexpected error: {err:?}"),
        }
    }

    async fn spawn_mock_server<F>(handler: F) -> String
    where
        F: Fn(String) -> String + Send + Sync + 'static,
    {
        let listener = must(TcpListener::bind("127.0.0.1:0").await);
        let addr = must(listener.local_addr());
        let handler = Arc::new(handler);

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let resp = handler(req);
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        format!("http://{addr}")
    }

    #[tokio::test]
    async fn streams_thinking_text_tool_use_usage_and_stop() {
        let base_url = spawn_mock_server(|req| {
            assert!(req.starts_with("POST /v1/messages "));
            assert!(req.contains("x-api-key: sk-ant-test"));
            assert!(req.contains("anthropic-version: 2023-06-01"));
            assert!(req.contains("\"system\":\"Be concise.\""));
            let body = concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"checking\"}}\n\n",
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Opening file\"}}\n\n",
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"open\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"line\\\":42}\"}}\n\n",
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
                "event: message_delta\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
                "event: message_stop\n",
                "data: {\"type\":\"message_stop\"}\n\n"
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        })
        .await;

        let mut cfg = AnthropicProvider::default_config(SecretString::new("sk-ant-test".into()));
        cfg.base_url = base_url;
        let provider = must(AnthropicProvider::new(cfg));

        let mut req = ChatRequest::new(
            "claude-sonnet-4-5",
            vec![Message::system("Be concise."), Message::user("Go")],
        );
        req.tools.push(ToolSpec {
            name: "open".to_string(),
            description: "Open line".to_string(),
            parameters: json!({"type":"object"}),
        });

        let mut stream = must(provider.chat_stream(req).await);
        let mut events = Vec::new();
        while let Some(item) = stream.next().await {
            events.push(must(item));
        }

        assert_eq!(
            events,
            vec![
                ChatEvent::ReasoningDelta("checking".to_string()),
                ChatEvent::TextDelta("Opening file".to_string()),
                ChatEvent::ToolCall(ToolCall {
                    id: "toolu_1".to_string(),
                    name: "open".to_string(),
                    arguments: json!({"line": 42}),
                }),
                ChatEvent::Usage(Usage {
                    input_tokens: 12,
                    output_tokens: 9,
                    reasoning_tokens: None,
                    total_tokens: 21,
                }),
                ChatEvent::Done(StopReason::ToolUse),
            ]
        );
    }

    #[tokio::test]
    async fn lists_anthropic_models() {
        let base_url = spawn_mock_server(|req| {
            assert!(req.starts_with("GET /v1/models "));
            let ok = r#"{"data":[{"id":"claude-sonnet-4-5","display_name":"Claude Sonnet 4.5"}]}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                ok.len(),
                ok
            )
        })
        .await;

        let mut cfg = AnthropicProvider::default_config(SecretString::new("sk-ant-test".into()));
        cfg.base_url = base_url;
        let provider = must(AnthropicProvider::new(cfg));

        let models = must(provider.list_models().await);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-sonnet-4-5");
        assert_eq!(models[0].display_name.as_deref(), Some("Claude Sonnet 4.5"));
    }
}
