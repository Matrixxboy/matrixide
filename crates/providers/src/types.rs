//! Provider-agnostic request, streaming event, model metadata, and error types.

use std::pin::Pin;

use async_trait::async_trait;
use futures::Stream;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Stream of normalized [`ChatEvent`] items emitted by a [`Provider`].
pub type ChatStream = Pin<Box<dyn Stream<Item = Result<ChatEvent, ProviderError>> + Send>>;

/// Errors returned by LLM provider adapters, credential lookup, and model registry.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Network or HTTP transport error.
    #[error("provider transport error: {0}")]
    Transport(String),
    /// Non-success HTTP response returned by a provider endpoint.
    #[error("provider API error (HTTP {status}): {message}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Redacted error response body.
        message: String,
    },
    /// Request or response JSON serialization/parsing failure.
    #[error("provider serialization error: {0}")]
    Serialization(String),
    /// OS keychain or environment credential failure.
    #[error("credential error: {0}")]
    Credential(String),
    /// Invalid provider or role configuration.
    #[error("invalid provider configuration: {0}")]
    InvalidConfig(String),
    /// Stream ended unexpectedly before a terminal event.
    #[error("provider stream closed unexpectedly")]
    StreamClosed,
}

/// Wire protocol family implemented by a provider adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI-compatible Chat Completions (`/v1/chat/completions`, `/v1/models`).
    OpenAiCompat,
    /// Anthropic Messages API (`/v1/messages`, `/v1/models`).
    Anthropic,
    /// Google Gemini API (`/v1beta/models/...`).
    Gemini,
}

impl ProviderKind {
    /// Parses a config string into a [`ProviderKind`].
    #[must_use]
    pub fn from_config_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "openai_compat" | "openai" | "openrouter" | "ollama" | "agentrouter" => {
                Some(Self::OpenAiCompat)
            }
            "anthropic" => Some(Self::Anthropic),
            "gemini" => Some(Self::Gemini),
            _ => None,
        }
    }

    /// Returns the canonical lowercase adapter name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiCompat => "openai_compat",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }
}

/// Conversation role for a normalized [`Message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// System instructions.
    System,
    /// End-user turn.
    User,
    /// Model/assistant turn (optionally containing tool calls).
    Assistant,
    /// Tool execution output tied to a prior [`ToolCall`].
    Tool,
}

/// A normalized tool invocation requested by a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned or synthetic tool call ID.
    pub id: String,
    /// Tool function name.
    pub name: String,
    /// Parsed JSON arguments object.
    pub arguments: serde_json::Value,
}

/// A normalized chat message passed to [`Provider::chat_stream`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// Message role.
    pub role: Role,
    /// Text content (empty if assistant turn only invokes tools).
    pub content: String,
    /// Optional tool calls emitted on an assistant turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// Tool call ID associated with a [`Role::Tool`] message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// Tool name associated with a [`Role::Tool`] message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Message {
    /// Creates a system instruction message.
    #[must_use]
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    /// Creates a user message.
    #[must_use]
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    /// Creates a plain assistant message.
    #[must_use]
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
        }
    }

    /// Creates an assistant message carrying normalized tool calls.
    #[must_use]
    pub fn assistant_tool_calls(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            name: None,
        }
    }

    /// Creates a tool result message responding to `tool_call_id`.
    #[must_use]
    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
        }
    }
}

/// JSON-schema tool definition exposed to a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Unique tool function name.
    pub name: String,
    /// Human-readable description of when to use the tool.
    pub description: String,
    /// JSON Schema object describing parameters.
    pub parameters: serde_json::Value,
}

/// Optional reasoning/thinking budget parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReasoningCfg {
    /// Reasoning effort hint (for example, `"low"`, `"medium"`, `"high"`).
    pub effort: Option<String>,
    /// Explicit thinking token budget when supported by the provider.
    pub budget_tokens: Option<u32>,
}

/// Provider-agnostic chat completion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    /// Target model identifier.
    pub model: String,
    /// Ordered conversation history.
    pub messages: Vec<Message>,
    /// Available tools the model may invoke.
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// Sampling temperature override.
    pub temperature: Option<f32>,
    /// Maximum output tokens override.
    pub max_tokens: Option<u32>,
    /// Optional reasoning configuration.
    pub reasoning: Option<ReasoningCfg>,
}

impl ChatRequest {
    /// Creates a basic chat request for `model` and `messages`.
    #[must_use]
    pub fn new(model: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            model: model.into(),
            messages,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            reasoning: None,
        }
    }
}

/// Normalized token usage reported by a provider stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Prompt/input tokens consumed.
    pub input_tokens: u64,
    /// Output/completion tokens generated.
    pub output_tokens: u64,
    /// Reasoning/thinking tokens if reported separately.
    pub reasoning_tokens: Option<u64>,
    /// Total tokens across input and output.
    pub total_tokens: u64,
}

/// Normalized stream termination reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StopReason {
    /// Model completed its turn naturally.
    EndTurn,
    /// Model stopped to invoke one or more tools.
    ToolUse,
    /// Output hit `max_tokens` limit.
    MaxTokens,
    /// Hit a stop sequence.
    StopSequence,
    /// Provider-specific finish reason.
    Other(String),
}

/// Normalized incremental events emitted by [`Provider::chat_stream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    /// Incremental assistant text delta.
    TextDelta(String),
    /// Incremental reasoning/thinking text delta.
    ReasoningDelta(String),
    /// Complete normalized tool invocation once arguments finish streaming.
    ToolCall(ToolCall),
    /// Token usage metrics.
    Usage(Usage),
    /// Terminal event indicating why the stream stopped.
    Done(StopReason),
}

/// Feature flags supported by a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    /// Supports tool / function calling.
    pub tools: bool,
    /// Supports image / vision inputs.
    pub vision: bool,
    /// Supports reasoning / extended thinking tokens.
    pub reasoning: bool,
    /// Supports SSE streaming responses.
    pub streaming: bool,
    /// Supports structured JSON mode.
    pub json: bool,
}

/// Optional per-million-token USD pricing metadata.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Cost per 1M input tokens in USD.
    pub input_per_million_usd: f64,
    /// Cost per 1M output tokens in USD.
    pub output_per_million_usd: f64,
}

/// Metadata describing an available model in the [`crate::ModelRegistry`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Model identifier sent in [`ChatRequest::model`].
    pub id: String,
    /// Provider ID (`"openai"`, `"anthropic"`, `"gemini"`, `"ollama"`, etc.).
    pub provider: String,
    /// Optional friendly display name.
    pub display_name: Option<String>,
    /// Maximum context window in tokens.
    pub context_window: Option<u32>,
    /// Maximum output tokens per response.
    pub max_output: Option<u32>,
    /// Capability flags.
    pub supports: ModelCapabilities,
    /// Optional pricing estimate.
    pub pricing: Option<ModelPricing>,
}

/// Logical model role configured by the user (`[roles.<name>]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelRole {
    /// Primary interactive chat and coding agent.
    Agent,
    /// Fast diff/edit application model.
    Edit,
    /// Low-latency inline code completion model.
    Completion,
    /// Context and conversation summarizer.
    Summarizer,
}

impl ModelRole {
    /// Returns all supported role variants.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Agent, Self::Edit, Self::Completion, Self::Summarizer]
    }

    /// Returns the TOML key name for this role.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Edit => "edit",
            Self::Completion => "completion",
            Self::Summarizer => "summarizer",
        }
    }
}

/// Single trait implemented by all model provider adapters.
///
/// No provider-specific request or response types leak outside `openide-providers`.
#[async_trait]
pub trait Provider: Send + Sync {
    /// Stable provider identifier (for example, `"openai"`, `"anthropic"`, `"ollama"`).
    fn id(&self) -> &str;

    /// Lists available models from the provider's model endpoint.
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;

    /// Starts a streaming chat completion request and yields normalized [`ChatEvent`]s.
    async fn chat_stream(&self, req: ChatRequest) -> Result<ChatStream, ProviderError>;
}
