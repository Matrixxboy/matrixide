//! Built-in protocol adapters for OpenAI-compatible, Anthropic, and Gemini endpoints.

pub mod anthropic;
pub mod gemini;
pub mod openai_compat;

pub use anthropic::{AnthropicConfig, AnthropicProvider};
pub use gemini::{GeminiConfig, GeminiProvider};
pub use openai_compat::{OpenAiCompatConfig, OpenAiCompatProvider};
