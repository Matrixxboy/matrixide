# 04 — Providers and Model Selection

## Supported
Gemini, OpenAI, Anthropic, Ollama, OpenRouter, AgentRouter, and any **OpenAI-compatible** endpoint (LM Studio, vLLM, Groq, DeepSeek, etc.).

## Adapter strategy
Only **three wire adapters**; everything else is a preset:
| Adapter | Covers |
|---|---|
| `openai_compat` (chat completions / responses) | OpenAI, OpenRouter, Ollama (`/v1`), AgentRouter, LM Studio, vLLM, Groq, custom |
| `anthropic` (Messages API) | Anthropic |
| `gemini` (generateContent) | Google Gemini |

Optional: Ollama native adapter for model listing/pull (`/api/tags`).
> Agents: **verify each API's current request/response format, auth, and streaming format against official docs** (including AgentRouter's) before coding. Put the doc URL in a comment. Do not rely on memory.

## Core trait (sketch)
```rust
#[async_trait]
pub trait Provider: Send + Sync {
    fn id(&self) -> &str;
    async fn list_models(&self) -> Result<Vec<ModelInfo>>;
    async fn chat_stream(&self, req: ChatRequest) -> Result<BoxStream<'static, Result<ChatEvent>>>;
}

pub struct ChatRequest { model: String, messages: Vec<Message>, tools: Vec<ToolSpec>,
    temperature: Option<f32>, max_tokens: Option<u32>, reasoning: Option<ReasoningCfg> }

pub enum ChatEvent { TextDelta(String), ReasoningDelta(String),
    ToolCall(ToolCall), Usage(Usage), Done(StopReason) }
```
Normalize tool calling, streaming, errors, and usage across providers so `agent` never sees provider-specific shapes.

## Model registry
`ModelInfo`: id, provider, context window, max output, supports {tools, vision, reasoning, streaming, json}, pricing (optional). Sources: provider `list_models` where available + bundled defaults + user overrides in config.

## Model roles
Select models **per role**: `chat/agent`, `apply/edit`, `completion` (fast/cheap), `summarizer`. Each role: provider + model + params. Optional fallback chain (e.g., primary -> backup on rate limit/outage).

## Config (no secrets)
```toml
[providers.openrouter]
kind = "openai_compat"
base_url = "https://openrouter.ai/api/v1"

[providers.ollama]
kind = "openai_compat"
base_url = "http://localhost:11434/v1"

[providers.anthropic]
kind = "anthropic"

[roles.agent]
provider = "anthropic"
model = "<model-id>"

[roles.completion]
provider = "ollama"
model = "<local-model>"
```

## Credentials
- OS keychain via `keyring`; in memory as `secrecy::SecretString`
- Env var fallback (`OPENAI_API_KEY`, etc.) for CLI/CI
- Redact in logs and error messages; tests use mock servers only

## UX
- Provider settings pane: add provider, test connection, list models
- Model picker in the agent panel (per-session override) and in settings (defaults per role)
- Show token usage and estimated cost per run; user-set spend/step limits

## Reliability
Timeouts, retry with backoff on 429/5xx, cancellation, streaming reconnect where possible. Local models (Ollama): handle slow first token and missing-model errors clearly.

## Testing
Wire-format tests against recorded fixtures; mock HTTP server; contract tests that every adapter satisfies the same trait behaviors (tool calls, streaming, cancel).

## Optional shortcut
Crates like `genai` or `rig` could speed up adapters; evaluate license, maintenance, and tool-call fidelity in an ADR before adopting.
