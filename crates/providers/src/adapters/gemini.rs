//! Google Gemini REST streaming (`streamGenerateContent?alt=sse`) provider adapter.
//!
//! Official API references:
//! - Streaming content generation: <https://ai.google.dev/api/generate-content#v1beta.models.streamGenerateContent>
//! - Models listing: <https://ai.google.dev/api/models#method:-models.list>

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

/// Configuration for the Google Gemini adapter.
#[derive(Clone)]
pub struct GeminiConfig {
    /// Logical provider ID (typically `"gemini"`).
    pub id: String,
    /// Base API URL (typically `"https://generativelanguage.googleapis.com"`).
    pub base_url: String,
    /// Gemini API key passed via `x-goog-api-key`.
    pub api_key: SecretString,
    /// Timeout and retry policy.
    pub policy: HttpPolicy,
}

impl std::fmt::Debug for GeminiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeminiConfig")
            .field("id", &self.id)
            .field("base_url", &self.base_url)
            .field("api_key", &"[REDACTED]")
            .field("policy", &self.policy)
            .finish()
    }
}

/// Provider adapter for the Google Gemini `v1beta` REST API.
#[derive(Debug, Clone)]
pub struct GeminiProvider {
    config: GeminiConfig,
    base_url: String,
    client: Client,
}

impl GeminiProvider {
    /// Constructs a new Gemini provider adapter.
    pub fn new(config: GeminiConfig) -> Result<Self, ProviderError> {
        if config.id.trim().is_empty() {
            return Err(ProviderError::InvalidConfig(
                "provider id must not be empty".to_string(),
            ));
        }
        let base_url = config.base_url.trim().trim_end_matches('/').to_string();
        if base_url.is_empty() {
            return Err(ProviderError::InvalidConfig(
                "gemini base_url must not be empty".to_string(),
            ));
        }
        let client = build_http_client_for_url(config.policy, &base_url)?;
        Ok(Self {
            config,
            base_url,
            client,
        })
    }

    /// Creates a config targeting `https://generativelanguage.googleapis.com`.
    #[must_use]
    pub fn default_config(api_key: SecretString) -> GeminiConfig {
        GeminiConfig {
            id: "gemini".to_string(),
            base_url: "https://generativelanguage.googleapis.com".to_string(),
            api_key,
            policy: HttpPolicy::default(),
        }
    }

    fn validate_key(&self) -> Result<(), ProviderError> {
        HeaderValue::from_str(self.config.api_key.expose_secret())
            .map_err(|err| ProviderError::Credential(format!("invalid gemini api key: {err}")))?;
        Ok(())
    }

    fn build_request_body(req: &ChatRequest) -> Value {
        let mut system_parts = Vec::new();
        let mut contents = Vec::new();

        for msg in &req.messages {
            match msg.role {
                Role::System => {
                    if !msg.content.is_empty() {
                        system_parts.push(json!({ "text": msg.content }));
                    }
                }
                Role::User => {
                    contents.push(json!({
                        "role": "user",
                        "parts": [{ "text": msg.content }]
                    }));
                }
                Role::Assistant => {
                    let mut parts = Vec::new();
                    if !msg.content.is_empty() {
                        parts.push(json!({ "text": msg.content }));
                    }
                    for tc in &msg.tool_calls {
                        parts.push(json!({
                            "functionCall": {
                                "name": tc.name,
                                "args": tc.arguments
                            }
                        }));
                    }
                    if !parts.is_empty() {
                        contents.push(json!({ "role": "model", "parts": parts }));
                    }
                }
                Role::Tool => {
                    let tool_name = msg
                        .name
                        .clone()
                        .or_else(|| msg.tool_call_id.clone())
                        .unwrap_or_else(|| "tool".to_string());
                    contents.push(json!({
                        "role": "user",
                        "parts": [{
                            "functionResponse": {
                                "name": tool_name,
                                "response": { "result": msg.content }
                            }
                        }]
                    }));
                }
            }
        }

        let mut body = serde_json::Map::new();
        body.insert("contents".to_string(), Value::Array(contents));
        if !system_parts.is_empty() {
            body.insert(
                "systemInstruction".to_string(),
                json!({ "parts": system_parts }),
            );
        }
        if !req.tools.is_empty() {
            let declarations: Vec<Value> = req
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters
                    })
                })
                .collect();
            body.insert(
                "tools".to_string(),
                json!([{ "functionDeclarations": declarations }]),
            );
        }

        let mut gen_cfg = serde_json::Map::new();
        if let Some(temp) = req.temperature {
            gen_cfg.insert("temperature".to_string(), json!(temp));
        }
        if let Some(max_tokens) = req.max_tokens {
            gen_cfg.insert("maxOutputTokens".to_string(), json!(max_tokens));
        }
        if let Some(budget) = req.reasoning.as_ref().and_then(|cfg| cfg.budget_tokens) {
            gen_cfg.insert(
                "thinkingConfig".to_string(),
                json!({ "thinkingBudget": budget }),
            );
        }
        if !gen_cfg.is_empty() {
            body.insert("generationConfig".to_string(), Value::Object(gen_cfg));
        }

        Value::Object(body)
    }
}

#[async_trait]
impl Provider for GeminiProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        self.validate_key()?;
        let url = format!("{}/v1beta/models", self.base_url);
        let resp = send_with_retry(self.config.policy, Some(&self.config.api_key), || {
            self.client
                .get(&url)
                .header("x-goog-api-key", self.config.api_key.expose_secret())
        })
        .await?;

        let payload: GeminiModelsResponse = resp
            .json()
            .await
            .map_err(|err| ProviderError::Serialization(err.to_string()))?;

        Ok(payload
            .models
            .into_iter()
            .map(|entry| {
                let id = entry
                    .name
                    .strip_prefix("models/")
                    .unwrap_or(&entry.name)
                    .to_string();
                let streaming = entry
                    .supported_generation_methods
                    .iter()
                    .any(|m| m == "streamGenerateContent" || m == "generateContent");
                ModelInfo {
                    id,
                    provider: self.config.id.clone(),
                    display_name: entry.display_name,
                    context_window: entry.input_token_limit,
                    max_output: entry.output_token_limit,
                    supports: ModelCapabilities {
                        tools: true,
                        vision: true,
                        reasoning: true,
                        streaming,
                        json: true,
                    },
                    pricing: None,
                }
            })
            .collect())
    }

    async fn chat_stream(&self, req: ChatRequest) -> Result<ChatStream, ProviderError> {
        let model_id = req.model.trim().trim_start_matches("models/");
        if model_id.is_empty() {
            return Err(ProviderError::InvalidConfig(
                "chat_stream model must not be empty".to_string(),
            ));
        }
        self.validate_key()?;

        let url = format!(
            "{}/v1beta/models/{model_id}:streamGenerateContent?alt=sse",
            self.base_url
        );
        let body = Self::build_request_body(&req);

        let response = send_with_retry(self.config.policy, Some(&self.config.api_key), || {
            self.client
                .post(&url)
                .header(CONTENT_TYPE, "application/json")
                .header("x-goog-api-key", self.config.api_key.expose_secret())
                .json(&body)
        })
        .await?;

        let state = Arc::new(Mutex::new(GeminiStreamState::default()));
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
struct GeminiStreamState {
    next_call_index: usize,
    saw_tool_calls: bool,
    pending_stop: Option<StopReason>,
    done_emitted: bool,
}

fn lock_state(mutex: &Mutex<GeminiStreamState>) -> MutexGuard<'_, GeminiStreamState> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn handle_sse_event(
    state: &mut MutexGuard<'_, GeminiStreamState>,
    ev: SseEvent,
) -> Result<Vec<ChatEvent>, ProviderError> {
    let data = ev.data.trim();
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let chunk: GeminiStreamChunk = serde_json::from_str(data)
        .map_err(|err| ProviderError::Serialization(format!("gemini SSE parse error: {err}")))?;

    if let Some(err_obj) = chunk.error {
        return Err(ProviderError::Api {
            status: err_obj.code.unwrap_or(500),
            message: err_obj.message,
        });
    }

    let mut out = Vec::new();
    for candidate in chunk.candidates {
        if let Some(content) = candidate.content {
            for part in content.parts {
                if let Some(text) = part.text
                    && !text.is_empty()
                {
                    if part.thought.unwrap_or(false) {
                        out.push(ChatEvent::ReasoningDelta(text));
                    } else {
                        out.push(ChatEvent::TextDelta(text));
                    }
                }
                if let Some(call) = part.function_call {
                    state.saw_tool_calls = true;
                    state.next_call_index += 1;
                    let id = call
                        .id
                        .unwrap_or_else(|| format!("gemini_call_{}", state.next_call_index));
                    out.push(ChatEvent::ToolCall(ToolCall {
                        id,
                        name: call.name,
                        arguments: call
                            .args
                            .unwrap_or_else(|| Value::Object(serde_json::Map::new())),
                    }));
                }
            }
        }
        if let Some(reason) = candidate.finish_reason {
            state.pending_stop = Some(map_finish_reason(&reason, state.saw_tool_calls));
        }
    }

    if let Some(usage) = chunk.usage_metadata {
        out.push(ChatEvent::Usage(Usage {
            input_tokens: usage.prompt_token_count,
            output_tokens: usage.candidates_token_count,
            reasoning_tokens: usage.thoughts_token_count,
            total_tokens: usage.total_token_count,
        }));
    }

    if state.pending_stop.is_some() && !state.done_emitted {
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

    Ok(out)
}

fn flush_on_eof(state: &mut MutexGuard<'_, GeminiStreamState>) -> Vec<ChatEvent> {
    if state.done_emitted {
        return Vec::new();
    }
    state.done_emitted = true;
    let reason = state
        .pending_stop
        .take()
        .unwrap_or(if state.saw_tool_calls {
            StopReason::ToolUse
        } else {
            StopReason::EndTurn
        });
    vec![ChatEvent::Done(reason)]
}

fn map_finish_reason(reason: &str, saw_tool_calls: bool) -> StopReason {
    match reason {
        "STOP" => {
            if saw_tool_calls {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            }
        }
        "MAX_TOKENS" => StopReason::MaxTokens,
        other => StopReason::Other(other.to_string()),
    }
}

#[derive(Debug, Deserialize)]
struct GeminiModelsResponse {
    #[serde(default)]
    models: Vec<GeminiModelEntry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelEntry {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    input_token_limit: Option<u32>,
    #[serde(default)]
    output_token_limit: Option<u32>,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiStreamChunk {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
    #[serde(default)]
    usage_metadata: Option<GeminiUsageMetadata>,
    #[serde(default)]
    error: Option<GeminiErrorPayload>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiCandidate {
    #[serde(default)]
    content: Option<GeminiContent>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GeminiContent {
    #[serde(default)]
    parts: Vec<GeminiPart>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiPart {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    thought: Option<bool>,
    #[serde(default)]
    function_call: Option<GeminiFunctionCall>,
}

#[derive(Debug, Deserialize)]
struct GeminiFunctionCall {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    args: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiUsageMetadata {
    #[serde(default)]
    prompt_token_count: u64,
    #[serde(default)]
    candidates_token_count: u64,
    #[serde(default)]
    thoughts_token_count: Option<u64>,
    #[serde(default)]
    total_token_count: u64,
}

#[derive(Debug, Deserialize)]
struct GeminiErrorPayload {
    #[serde(default)]
    code: Option<u16>,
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
    async fn streams_thoughts_text_function_call_usage_and_stop() {
        let base_url = spawn_mock_server(|req| {
            assert!(
                req.starts_with("POST /v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse ")
            );
            assert!(req.contains("x-goog-api-key: gk-test"));
            let body = concat!(
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"thought\":true,\"text\":\"plan\"},{\"text\":\"Done\"}]}}]}\n\n",
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"search\",\"args\":{\"q\":\"rope\"}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":20,\"candidatesTokenCount\":8,\"thoughtsTokenCount\":3,\"totalTokenCount\":28}}\n\n"
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        })
        .await;

        let mut cfg = GeminiProvider::default_config(SecretString::new("gk-test".into()));
        cfg.base_url = base_url;
        let provider = must(GeminiProvider::new(cfg));

        let mut req = ChatRequest::new(
            "gemini-2.5-flash",
            vec![Message::system("System rule"), Message::user("Find rope")],
        );
        req.tools.push(ToolSpec {
            name: "search".to_string(),
            description: "Search files".to_string(),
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
                ChatEvent::ReasoningDelta("plan".to_string()),
                ChatEvent::TextDelta("Done".to_string()),
                ChatEvent::ToolCall(ToolCall {
                    id: "gemini_call_1".to_string(),
                    name: "search".to_string(),
                    arguments: json!({"q": "rope"}),
                }),
                ChatEvent::Usage(Usage {
                    input_tokens: 20,
                    output_tokens: 8,
                    reasoning_tokens: Some(3),
                    total_tokens: 28,
                }),
                ChatEvent::Done(StopReason::ToolUse),
            ]
        );
    }

    #[tokio::test]
    async fn lists_gemini_models() {
        let base_url = spawn_mock_server(|req| {
            assert!(req.starts_with("GET /v1beta/models "));
            let ok = r#"{"models":[{"name":"models/gemini-2.5-pro","displayName":"Gemini 2.5 Pro","inputTokenLimit":1048576,"outputTokenLimit":65536,"supportedGenerationMethods":["streamGenerateContent"]}]}"#;
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                ok.len(),
                ok
            )
        })
        .await;

        let mut cfg = GeminiProvider::default_config(SecretString::new("gk-test".into()));
        cfg.base_url = base_url;
        let provider = must(GeminiProvider::new(cfg));

        let models = must(provider.list_models().await);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gemini-2.5-pro");
        assert_eq!(models[0].context_window, Some(1_048_576));
        assert!(models[0].supports.streaming);
    }
}
