//! Model provider trait, protocol adapters, presets, credential lookup, and model registry.

pub mod adapters;
pub mod credentials;
pub mod http;
pub mod presets;
pub mod registry;
pub mod sse;
pub mod types;

pub use adapters::{
    AnthropicConfig, AnthropicProvider, GeminiConfig, GeminiProvider, OpenAiCompatConfig,
    OpenAiCompatProvider,
};
pub use credentials::{CredentialBackend, KeyringStore, redact_secret, resolve_api_key};
pub use http::HttpPolicy;
pub use presets::{BUILTIN_PRESETS, ProviderPreset, ProviderSpec, build_provider, preset_by_id};
pub use registry::{ModelRegistry, RoleSelection};
pub use secrecy::SecretString;
pub use types::{
    ChatEvent, ChatRequest, ChatStream, Message, ModelCapabilities, ModelInfo, ModelPricing,
    ModelRole, Provider, ProviderError, ProviderKind, ReasoningCfg, Role, StopReason, ToolCall,
    ToolSpec, Usage,
};

/// Returns the crate identifier for `openide-providers`.
#[must_use]
pub fn crate_name() -> &'static str {
    "openide-providers"
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures::StreamExt;
    use secrecy::SecretString;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn must<T, E: std::fmt::Debug>(res: Result<T, E>) -> T {
        match res {
            Ok(v) => v,
            Err(err) => panic!("unexpected error: {err:?}"),
        }
    }

    async fn spawn_one_shot_router(
        response_fn: impl Fn(String) -> String + Send + Sync + 'static,
    ) -> String {
        let listener = must(TcpListener::bind("127.0.0.1:0").await);
        let addr = must(listener.local_addr());
        let response_fn = Arc::new(response_fn);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let response_fn = Arc::clone(&response_fn);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let resp = response_fn(req);
                    let _ = socket.write_all(resp.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn all_three_adapters_normalize_events_behind_provider_trait() {
        let openai_url = spawn_one_shot_router(|_| {
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"tc_1\",\"function\":{\"name\":\"ping\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        })
        .await;

        let anthropic_url = spawn_one_shot_router(|_| {
            let body = concat!(
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"tc_1\",\"name\":\"ping\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n\n",
                "event: content_block_stop\n",
                "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
                "event: message_delta\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":2}}\n\n",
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

        let gemini_url = spawn_one_shot_router(|_| {
            let body = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ok\"},{\"functionCall\":{\"id\":\"tc_1\",\"name\":\"ping\",\"args\":{}}}]},\"finishReason\":\"STOP\"}]}\n\n";
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
        })
        .await;

        let providers: Vec<Box<dyn Provider>> = vec![
            Box::new(must(OpenAiCompatProvider::new(OpenAiCompatConfig {
                id: "openai".to_string(),
                base_url: format!("{openai_url}/v1"),
                api_key: Some(SecretString::from("k".to_string())),
                default_headers: Vec::new(),
                policy: HttpPolicy::default(),
            }))),
            Box::new(must(AnthropicProvider::new(AnthropicConfig {
                id: "anthropic".to_string(),
                base_url: anthropic_url,
                api_key: SecretString::from("k".to_string()),
                api_version: "2023-06-01".to_string(),
                default_max_tokens: 1024,
                policy: HttpPolicy::default(),
            }))),
            Box::new(must(GeminiProvider::new(GeminiConfig {
                id: "gemini".to_string(),
                base_url: gemini_url,
                api_key: SecretString::from("k".to_string()),
                policy: HttpPolicy::default(),
            }))),
        ];

        for provider in providers {
            let mut req = ChatRequest::new("test-model", vec![Message::user("hi")]);
            req.tools.push(ToolSpec {
                name: "ping".to_string(),
                description: "Ping".to_string(),
                parameters: json!({"type": "object"}),
            });

            let mut stream = must(provider.chat_stream(req).await);
            let mut text = String::new();
            let mut calls = Vec::new();
            let mut stop = None;
            while let Some(item) = stream.next().await {
                match must(item) {
                    ChatEvent::TextDelta(t) => text.push_str(&t),
                    ChatEvent::ToolCall(tc) => calls.push(tc),
                    ChatEvent::Done(reason) => stop = Some(reason),
                    _ => {}
                }
            }
            assert_eq!(text, "ok", "provider {}", provider.id());
            assert_eq!(
                calls,
                vec![ToolCall {
                    id: "tc_1".to_string(),
                    name: "ping".to_string(),
                    arguments: json!({}),
                }],
                "provider {}",
                provider.id()
            );
            assert_eq!(
                stop,
                Some(StopReason::ToolUse),
                "provider {}",
                provider.id()
            );
        }
    }
}
