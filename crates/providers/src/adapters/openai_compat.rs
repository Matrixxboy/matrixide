//! OpenAI-compatible Chat Completions provider adapter.
//!
//! Covers OpenAI, OpenRouter, Ollama, AgentRouter, and custom OpenAI-compatible endpoints.
//!
//! Official API references:
//! - Chat Completions streaming: <https://platform.openai.com/docs/api-reference/chat/create>
//! - Models listing: <https://platform.openai.com/docs/api-reference/models/list>

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, RequestBuilder};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::{HttpPolicy, build_http_client_for_url, send_with_retry};
use crate::sse::{SseEvent, sse_chat_stream};
use crate::types::{
    ChatEvent, ChatRequest, ChatStream, ModelCapabilities, ModelInfo, Provider, ProviderError,
    Role, StopReason, ToolCall, Usage,
};

/// Configuration for an OpenAI-compatible endpoint.
#[derive(Clone)]
pub struct OpenAiCompatConfig {
    /// Logical provider ID (for example, `"openai"`, `"openrouter"`, `"ollama"`, `"agentrouter"`).
    pub id: String,
    /// Base API URL including version path (for example, `"https://api.openai.com/v1"`).
    pub base_url: String,
    /// Optional Bearer API key (may be omitted for local endpoints like Ollama).
    pub api_key: Option<SecretString>,
    /// Extra HTTP headers attached to every request (for example, OpenRouter attribution headers).
    pub default_headers: Vec<(String, String)>,
    /// Timeout and retry policy.
    pub policy: HttpPolicy,
}

impl std::fmt::Debug for OpenAiCompatConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatConfig")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("default_headers", &self.default_headers)
            .field("policy", &self.policy)
            .finish()
    }
}

/// Provider adapter implementing OpenAI Chat Completions & `/models`.
#[derive(Debug, Clone)]
pub struct OpenAiCompatProvider {
    config: OpenAiCompatConfig,
    base_url: String,
    client: Client,
    extra_headers: HeaderMap,
}

impl OpenAiCompatProvider {
    /// Constructs a new OpenAI-compatible provider adapter.
    pub fn new(config: OpenAiCompatConfig) -> Result<Self, ProviderError> {
        if config.id.trim().is_empty() {
            return Err(ProviderError::InvalidConfig(
                "provider id must not be empty".to_string(),
            ));
        }
        let base_url = config.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(ProviderError::InvalidConfig(format!(
                "provider `{}` base_url must not be empty",
                config.id
            )));
        }

        let mut extra_headers = HeaderMap::new();
        for (name, value) in &config.default_headers {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|err| {
                ProviderError::InvalidConfig(format!("invalid header `{name}`: {err}"))
            })?;
            let header_value = HeaderValue::from_str(value).map_err(|err| {
                ProviderError::InvalidConfig(format!("invalid header value for `{name}`: {err}"))
            })?;
            extra_headers.insert(header_name, header_value);
        }

        let client = build_http_client_for_url(config.policy, &base_url)?;
        Ok(Self {
            config,
            base_url,
            client,
            extra_headers,
        })
    }

    fn apply_auth(&self, mut builder: RequestBuilder) -> Result<RequestBuilder, ProviderError> {
        if !self.extra_headers.is_empty() {
            builder = builder.headers(self.extra_headers.clone());
        }
        if let Some(secret) = &self.config.api_key {
            let token = format!("Bearer {}", secret.expose_secret());
            let header_value = HeaderValue::from_str(&token).map_err(|err| {
                ProviderError::Credential(format!("invalid bearer token characters: {err}"))
            })?;
            builder = builder.header(AUTHORIZATION, header_value);
        }
        Ok(builder)
    }

    fn build_request_body(req: &ChatRequest) -> Value {
        let messages: Vec<Value> = req
            .messages
            .iter()
            .map(|msg| match msg.role {
                Role::System => json!({ "role": "system", "content": msg.content }),
                Role::User => json!({ "role": "user", "content": msg.content }),
                Role::Assistant => {
                    if msg.tool_calls.is_empty() {
                        json!({ "role": "assistant", "content": msg.content })
                    } else {
                        let tool_calls: Vec<Value> = msg
                            .tool_calls
                            .iter()
                            .map(|tc| {
                                let args = serde_json::to_string(&tc.arguments)
                                    .unwrap_or_else(|_| "{}".to_string());
                                json!({
                                    "id": tc.id,
                                    "type": "function",
                                    "function": {
                                        "name": tc.name,
                                        "arguments": args
                                    }
                                })
                            })
                            .collect();
                        let content = if msg.content.is_empty() {
                            Value::Null
                        } else {
                            Value::String(msg.content.clone())
                        };
                        json!({
                            "role": "assistant",
                            "content": content,
                            "tool_calls": tool_calls
                        })
                    }
                }
                Role::Tool => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("role".to_string(), Value::String("tool".to_string()));
                    obj.insert("content".to_string(), Value::String(msg.content.clone()));
                    if let Some(call_id) = &msg.tool_call_id {
                        obj.insert("tool_call_id".to_string(), Value::String(call_id.clone()));
                    }
                    if let Some(name) = &msg.name {
                        obj.insert("name".to_string(), Value::String(name.clone()));
                    }
                    Value::Object(obj)
                }
            })
            .collect();

        let mut body = serde_json::Map::new();
        body.insert("model".to_string(), Value::String(req.model.clone()));
        body.insert("messages".to_string(), Value::Array(messages));
        body.insert("stream".to_string(), Value::Bool(true));
        body.insert(
            "stream_options".to_string(),
            json!({ "include_usage": true }),
        );

        if !req.tools.is_empty() {
            let tools: Vec<Value> = req
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters
                        }
                    })
                })
                .collect();
            body.insert("tools".to_string(), Value::Array(tools));
        }

        if let Some(temp) = req.temperature {
            body.insert("temperature".to_string(), json!(temp));
        }
        if let Some(max_tokens) = req.max_tokens {
            body.insert("max_tokens".to_string(), json!(max_tokens));
        }
        if let Some(effort) = req.reasoning.as_ref().and_then(|cfg| cfg.effort.as_deref()) {
            body.insert(
                "reasoning_effort".to_string(),
                Value::String(effort.to_string()),
            );
        }

        Value::Object(body)
    }
}

#[async_trait]
impl Provider for OpenAiCompatProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let url = format!("{}/models", self.base_url);
        let probe = self.apply_auth(self.client.get(&url))?;
        let _ = probe;

        let resp = send_with_retry(self.config.policy, self.config.api_key.as_ref(), || {
            let mut builder = self.client.get(&url);
            if !self.extra_headers.is_empty() {
                builder = builder.headers(self.extra_headers.clone());
            }
            if let Some(secret) = &self.config.api_key
                && let Ok(val) =
                    HeaderValue::from_str(&format!("Bearer {}", secret.expose_secret()))
            {
                builder = builder.header(AUTHORIZATION, val);
            }
            builder
        })
        .await?;

        let payload: ModelsListResponse = resp
            .json()
            .await
            .map_err(|err| ProviderError::Serialization(err.to_string()))?;

        Ok(payload
            .data
            .into_iter()
            .map(|item| ModelInfo {
                id: item.id.clone(),
                provider: self.config.id.clone(),
                display_name: item.name,
                context_window: item.context_length,
                max_output: None,
                supports: ModelCapabilities {
                    tools: true,
                    vision: false,
                    reasoning: false,
                    streaming: true,
                    json: true,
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
        let url = format!("{}/chat/completions", self.base_url);
        let body = Self::build_request_body(&req);
        let _ = self.apply_auth(self.client.post(&url))?;

        let response = send_with_retry(self.config.policy, self.config.api_key.as_ref(), || {
            let mut builder = self
                .client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .json(&body);
            if !self.extra_headers.is_empty() {
                builder = builder.headers(self.extra_headers.clone());
            }
            if let Some(secret) = &self.config.api_key
                && let Ok(val) =
                    HeaderValue::from_str(&format!("Bearer {}", secret.expose_secret()))
            {
                builder = builder.header(AUTHORIZATION, val);
            }
            builder
        })
        .await?;

        let state = Arc::new(Mutex::new(OpenAiStreamState::default()));
        let event_state = Arc::clone(&state);
        let eof_state = state;

        Ok(sse_chat_stream(
            response,
            move |ev| handle_sse_event(&mut lock_state(&event_state), ev),
            move || flush_on_eof(&mut lock_state(&eof_state)),
        ))
    }
}

#[derive(Debug, Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Debug, Default)]
struct OpenAiStreamState {
    pending_tools: BTreeMap<usize, PartialToolCall>,
    saw_tool_calls: bool,
    pending_stop: Option<StopReason>,
    done_emitted: bool,
}

fn lock_state(mutex: &Mutex<OpenAiStreamState>) -> MutexGuard<'_, OpenAiStreamState> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn flush_pending_tools(
    state: &mut OpenAiStreamState,
    out: &mut Vec<ChatEvent>,
) -> Result<(), ProviderError> {
    let entries = std::mem::take(&mut state.pending_tools);
    for (idx, partial) in entries {
        let trimmed = partial.arguments.trim();
        let arguments = if trimmed.is_empty() {
            Value::Object(serde_json::Map::new())
        } else {
            serde_json::from_str(trimmed).map_err(|err| {
                ProviderError::Serialization(format!(
                    "invalid tool arguments JSON for `{}`: {err}",
                    partial.name
                ))
            })?
        };
        let id = if partial.id.is_empty() {
            format!("call_{idx}")
        } else {
            partial.id
        };
        out.push(ChatEvent::ToolCall(ToolCall {
            id,
            name: partial.name,
            arguments,
        }));
    }
    Ok(())
}

fn handle_sse_event(
    state: &mut MutexGuard<'_, OpenAiStreamState>,
    ev: SseEvent,
) -> Result<Vec<ChatEvent>, ProviderError> {
    let data = ev.data.trim();
    if data.is_empty() {
        return Ok(Vec::new());
    }
    if data == "[DONE]" {
        let mut out = Vec::new();
        flush_pending_tools(state, &mut out)?;
        if !state.done_emitted {
            let reason = state
                .pending_stop
                .take()
                .unwrap_or(if state.saw_tool_calls {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                });
            state.done_emitted = true;
            out.push(ChatEvent::Done(reason));
        }
        return Ok(out);
    }

    let chunk: ChatCompletionChunk = serde_json::from_str(data)
        .map_err(|err| ProviderError::Serialization(format!("openai chunk parse error: {err}")))?;

    if let Some(err_obj) = chunk.error {
        return Err(ProviderError::Api {
            status: 500,
            message: err_obj.message,
        });
    }

    let mut out = Vec::new();
    for choice in chunk.choices {
        if let Some(delta) = choice.delta {
            if let Some(reasoning) = delta.reasoning_content.or(delta.reasoning)
                && !reasoning.is_empty()
            {
                out.push(ChatEvent::ReasoningDelta(reasoning));
            }
            if let Some(content) = delta.content
                && !content.is_empty()
            {
                out.push(ChatEvent::TextDelta(content));
            }
            for tc in delta.tool_calls {
                state.saw_tool_calls = true;
                let entry = state.pending_tools.entry(tc.index).or_default();
                if let Some(id) = tc.id
                    && !id.is_empty()
                {
                    entry.id = id;
                }
                if let Some(func) = tc.function {
                    if let Some(name) = func.name {
                        entry.name.push_str(&name);
                    }
                    if let Some(arguments) = func.arguments {
                        entry.arguments.push_str(&arguments);
                    }
                }
            }
        }
        if let Some(reason) = choice.finish_reason {
            flush_pending_tools(state, &mut out)?;
            state.pending_stop = Some(map_finish_reason(&reason));
        }
    }

    if let Some(usage) = chunk.usage {
        out.push(ChatEvent::Usage(Usage {
            input_tokens: usage.prompt_tokens,
            output_tokens: usage.completion_tokens,
            reasoning_tokens: usage
                .completion_tokens_details
                .and_then(|d| d.reasoning_tokens),
            total_tokens: usage.total_tokens,
        }));
    }

    Ok(out)
}

fn flush_on_eof(state: &mut MutexGuard<'_, OpenAiStreamState>) -> Vec<ChatEvent> {
    let mut out = Vec::new();
    if let Err(err) = flush_pending_tools(state, &mut out) {
        let _ = err;
    }
    if !state.done_emitted {
        let reason = state
            .pending_stop
            .take()
            .unwrap_or(if state.saw_tool_calls {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            });
        state.done_emitted = true;
        out.push(ChatEvent::Done(reason));
    }
    out
}

fn map_finish_reason(reason: &str) -> StopReason {
    match reason {
        "stop" => StopReason::EndTurn,
        "tool_calls" | "function_call" => StopReason::ToolUse,
        "length" => StopReason::MaxTokens,
        other => StopReason::Other(other.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct ModelsListResponse {
    #[serde(default)]
    data: Vec<ModelListEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelListEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    context_length: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ChatCompletionChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<ChunkUsage>,
    #[serde(default)]
    error: Option<ChunkError>,
}

#[derive(Debug, Deserialize)]
struct ChunkError {
    message: String,
}

#[derive(Debug, Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    delta: Option<ChunkDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChunkDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ChunkToolCall>,
}

#[derive(Debug, Deserialize)]
struct ChunkToolCall {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChunkFunction>,
}

#[derive(Debug, Deserialize)]
struct ChunkFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ChunkUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
    #[serde(default)]
    completion_tokens_details: Option<CompletionTokensDetails>,
}

#[derive(Debug, Deserialize)]
struct CompletionTokensDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

#[derive(Debug, Serialize)]
#[allow(dead_code)]
struct UnusedPlaceholder;

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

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
        F: Fn(String, usize) -> String + Send + Sync + 'static,
    {
        let listener = must(TcpListener::bind("127.0.0.1:0").await);
        let addr = must(listener.local_addr());
        let handler = Arc::new(handler);
        let counter = Arc::new(AtomicUsize::new(0));

        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                let attempt = counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let resp = handler(req, attempt);
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });

        format!("http://{addr}/v1")
    }

    #[tokio::test]
    async fn streams_text_reasoning_tool_call_usage_and_done() {
        let base_url = spawn_mock_server(|req, _| {
            assert!(req.starts_with("POST /v1/chat/completions "));
            assert!(
                req.to_ascii_lowercase()
                    .contains("authorization: bearer sk-test-openai-secret")
            );
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"content\":\"world\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"\"}}]}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"foo.rs\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":6,\"total_tokens\":16}}\n\n",
                "data: [DONE]\n\n"
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        })
        .await;

        let provider = must(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai".to_string(),
            base_url,
            api_key: Some(SecretString::new("sk-test-openai-secret".into())),
            default_headers: Vec::new(),
            policy: HttpPolicy::default(),
        }));

        let mut req = ChatRequest::new("gpt-4.1", vec![Message::user("hi")]);
        req.tools.push(ToolSpec {
            name: "read_file".to_string(),
            description: "Read file".to_string(),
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
                ChatEvent::ReasoningDelta("think".to_string()),
                ChatEvent::TextDelta("Hello ".to_string()),
                ChatEvent::TextDelta("world".to_string()),
                ChatEvent::ToolCall(ToolCall {
                    id: "call_1".to_string(),
                    name: "read_file".to_string(),
                    arguments: json!({"path": "foo.rs"}),
                }),
                ChatEvent::Usage(Usage {
                    input_tokens: 10,
                    output_tokens: 6,
                    reasoning_tokens: None,
                    total_tokens: 16,
                }),
                ChatEvent::Done(StopReason::ToolUse),
            ]
        );
    }

    #[tokio::test]
    async fn lists_models_and_retries_on_429_redacting_secret() {
        let base_url = spawn_mock_server(|req, attempt| {
            assert!(req.starts_with("GET /v1/models "));
            if attempt == 0 {
                let err = "rate limit for secret sk-never-leak";
                return format!(
                    "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err.len(),
                    err
                );
            }
            let ok = r#"{"data":[{"id":"gpt-4.1","context_length":128000}]}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                ok.len(),
                ok
            )
        })
        .await;

        let provider = must(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai".to_string(),
            base_url: base_url.clone(),
            api_key: Some(SecretString::new("sk-never-leak".into())),
            default_headers: Vec::new(),
            policy: HttpPolicy {
                timeout: Duration::from_secs(5),
                max_retries: 1,
                base_backoff: Duration::from_millis(5),
            },
        }));

        let models = must(provider.list_models().await);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-4.1");
        assert_eq!(models[0].context_window, Some(128_000));

        // Ensure failed responses redact the secret key.
        let failing = must(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai".to_string(),
            base_url,
            api_key: Some(SecretString::new("sk-never-leak".into())),
            default_headers: Vec::new(),
            policy: HttpPolicy {
                timeout: Duration::from_secs(5),
                max_retries: 0,
                base_backoff: Duration::from_millis(1),
            },
        }));
        let base_401 = spawn_mock_server(|_, _| {
            let err = "bad key sk-never-leak";
            format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                err.len(),
                err
            )
        })
        .await;
        let _ = failing;
        let failing_401 = must(OpenAiCompatProvider::new(OpenAiCompatConfig {
            id: "openai".to_string(),
            base_url: base_401,
            api_key: Some(SecretString::new("sk-never-leak".into())),
            default_headers: Vec::new(),
            policy: HttpPolicy {
                timeout: Duration::from_secs(5),
                max_retries: 0,
                base_backoff: Duration::from_millis(1),
            },
        }));
        let err = failing_401.list_models().await.err();
        let Some(ProviderError::Api { status, message }) = err else {
            panic!("expected Api error");
        };
        assert_eq!(status, 401);
        assert!(!message.contains("sk-never-leak"));
        assert!(message.contains("[REDACTED]"));
    }
}
