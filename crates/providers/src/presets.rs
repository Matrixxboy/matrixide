//! Built-in provider presets (OpenAI, OpenRouter, Ollama, AgentRouter, Anthropic, Gemini)
//! and generic custom endpoint construction.

use crate::adapters::{
    AnthropicProvider, GeminiProvider, OpenAiCompatConfig, OpenAiCompatProvider,
};
use crate::credentials::{CredentialBackend, resolve_api_key};
use crate::http::HttpPolicy;
use crate::types::{Provider, ProviderError, ProviderKind};

/// Default configuration metadata for a built-in provider preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    /// Preset provider ID (for example, `"openai"`, `"openrouter"`, `"ollama"`, `"agentrouter"`).
    pub id: &'static str,
    /// Human-readable display label.
    pub display_name: &'static str,
    /// Wire protocol adapter used by this preset.
    pub kind: ProviderKind,
    /// Default base URL when the user omits `base_url` in config.
    pub default_base_url: &'static str,
    /// Default environment variable fallback checked after OS keychain.
    pub default_env_var: Option<&'static str>,
    /// Whether an API key is mandatory before building requests.
    pub requires_api_key: bool,
    /// Default HTTP headers included on every request.
    pub default_headers: &'static [(&'static str, &'static str)],
}

const OPENROUTER_HEADERS: &[(&str, &str)] = &[
    ("HTTP-Referer", "https://openide.dev"),
    ("X-Title", "OpenIDE"),
];

/// Built-in presets shipped with OpenIDE.
pub const BUILTIN_PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        id: "openai",
        display_name: "OpenAI",
        kind: ProviderKind::OpenAiCompat,
        default_base_url: "https://api.openai.com/v1",
        default_env_var: Some("OPENAI_API_KEY"),
        requires_api_key: true,
        default_headers: &[],
    },
    ProviderPreset {
        id: "openrouter",
        display_name: "OpenRouter",
        kind: ProviderKind::OpenAiCompat,
        default_base_url: "https://openrouter.ai/api/v1",
        default_env_var: Some("OPENROUTER_API_KEY"),
        requires_api_key: true,
        default_headers: OPENROUTER_HEADERS,
    },
    ProviderPreset {
        id: "ollama",
        display_name: "Ollama (Local)",
        kind: ProviderKind::OpenAiCompat,
        default_base_url: "http://localhost:11434/v1",
        default_env_var: None,
        requires_api_key: false,
        default_headers: &[],
    },
    ProviderPreset {
        id: "agentrouter",
        display_name: "AgentRouter",
        kind: ProviderKind::OpenAiCompat,
        default_base_url: "https://agent-router.net/aggregate/openai/v1",
        default_env_var: Some("AGENTROUTER_API_KEY"),
        requires_api_key: true,
        default_headers: &[],
    },
    ProviderPreset {
        id: "anthropic",
        display_name: "Anthropic",
        kind: ProviderKind::Anthropic,
        default_base_url: "https://api.anthropic.com",
        default_env_var: Some("ANTHROPIC_API_KEY"),
        requires_api_key: true,
        default_headers: &[],
    },
    ProviderPreset {
        id: "gemini",
        display_name: "Google Gemini",
        kind: ProviderKind::Gemini,
        default_base_url: "https://generativelanguage.googleapis.com",
        default_env_var: Some("GEMINI_API_KEY"),
        requires_api_key: true,
        default_headers: &[],
    },
];

/// Looks up a built-in preset by case-insensitive provider ID.
#[must_use]
pub fn preset_by_id(id: &str) -> Option<&'static ProviderPreset> {
    let needle = id.trim().to_ascii_lowercase();
    BUILTIN_PRESETS.iter().find(|p| p.id == needle)
}

/// Generic configuration needed to instantiate a [`Provider`] from config + credentials.
#[derive(Debug, Clone)]
pub struct ProviderSpec {
    /// Logical provider ID (matches a preset ID or custom name like `"local-vllm"`).
    pub id: String,
    /// Protocol adapter kind (optional when `id` matches a built-in preset).
    pub kind: Option<ProviderKind>,
    /// Override or custom endpoint base URL.
    pub base_url: Option<String>,
    /// Optional environment variable name for fallback credential lookup.
    pub api_key_env: Option<String>,
    /// HTTP timeout and retry policy.
    pub policy: HttpPolicy,
}

impl ProviderSpec {
    /// Creates a minimal specification for a preset or named provider.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: None,
            base_url: None,
            api_key_env: None,
            policy: HttpPolicy::default(),
        }
    }
}

/// Instantiates a boxed [`Provider`] using `spec`, built-in preset defaults, and `credentials`.
pub fn build_provider(
    spec: &ProviderSpec,
    credentials: &dyn CredentialBackend,
) -> Result<Box<dyn Provider>, ProviderError> {
    let id = spec.id.trim();
    if id.is_empty() {
        return Err(ProviderError::InvalidConfig(
            "provider id must not be empty".to_string(),
        ));
    }

    let preset = preset_by_id(id);
    let kind = spec
        .kind
        .or_else(|| preset.map(|p| p.kind))
        .or_else(|| ProviderKind::from_config_str(id))
        .ok_or_else(|| {
            ProviderError::InvalidConfig(format!(
                "provider `{id}` requires `kind` (openai_compat, anthropic, or gemini)"
            ))
        })?;

    let base_url = spec
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| preset.map(|p| p.default_base_url.to_string()))
        .ok_or_else(|| {
            ProviderError::InvalidConfig(format!("provider `{id}` requires a `base_url`"))
        })?;

    let env_var = spec
        .api_key_env
        .as_deref()
        .or_else(|| preset.and_then(|p| p.default_env_var));
    let api_key = resolve_api_key(credentials, id, env_var)?;

    let requires_key = preset
        .map(|p| p.requires_api_key)
        .unwrap_or_else(|| !matches!(kind, ProviderKind::OpenAiCompat));

    if requires_key && api_key.is_none() {
        let hint = env_var
            .map(|v| format!(" (or set `{v}`)"))
            .unwrap_or_default();
        return Err(ProviderError::Credential(format!(
            "missing API key for provider `{id}` in OS keychain{hint}"
        )));
    }

    match kind {
        ProviderKind::OpenAiCompat => {
            let default_headers = preset
                .map(|p| {
                    p.default_headers
                        .iter()
                        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let provider = OpenAiCompatProvider::new(OpenAiCompatConfig {
                id: id.to_string(),
                base_url,
                api_key,
                default_headers,
                policy: spec.policy,
            })?;
            Ok(Box::new(provider))
        }
        ProviderKind::Anthropic => {
            let key = api_key.ok_or_else(|| {
                ProviderError::Credential(format!("missing API key for anthropic provider `{id}`"))
            })?;
            let mut cfg = AnthropicProvider::default_config(key);
            cfg.id = id.to_string();
            cfg.base_url = base_url;
            cfg.policy = spec.policy;
            Ok(Box::new(AnthropicProvider::new(cfg)?))
        }
        ProviderKind::Gemini => {
            let key = api_key.ok_or_else(|| {
                ProviderError::Credential(format!("missing API key for gemini provider `{id}`"))
            })?;
            let mut cfg = GeminiProvider::default_config(key);
            cfg.id = id.to_string();
            cfg.base_url = base_url;
            cfg.policy = spec.policy;
            Ok(Box::new(GeminiProvider::new(cfg)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use secrecy::SecretString;

    use super::*;

    #[derive(Default)]
    struct MemStore(Mutex<HashMap<String, String>>);

    impl CredentialBackend for MemStore {
        fn get_secret(&self, provider_id: &str) -> Result<Option<SecretString>, ProviderError> {
            let guard = self
                .0
                .lock()
                .map_err(|_| ProviderError::Credential("poisoned".to_string()))?;
            Ok(guard.get(provider_id).cloned().map(SecretString::from))
        }

        fn set_secret(
            &self,
            provider_id: &str,
            secret: &SecretString,
        ) -> Result<(), ProviderError> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| ProviderError::Credential("poisoned".to_string()))?;
            guard.insert(
                provider_id.to_string(),
                secrecy::ExposeSecret::expose_secret(secret).to_string(),
            );
            Ok(())
        }

        fn delete_secret(&self, provider_id: &str) -> Result<(), ProviderError> {
            let mut guard = self
                .0
                .lock()
                .map_err(|_| ProviderError::Credential("poisoned".to_string()))?;
            guard.remove(provider_id);
            Ok(())
        }
    }

    #[test]
    fn builds_ollama_without_key_and_rejects_missing_openai_key() {
        let store = MemStore::default();

        let ollama = build_provider(&ProviderSpec::new("ollama"), &store);
        assert!(ollama.is_ok());

        let missing_openai = build_provider(&ProviderSpec::new("openai"), &store);
        assert!(matches!(missing_openai, Err(ProviderError::Credential(_))));
    }

    #[test]
    fn builds_all_presets_and_custom_endpoint_with_keys() {
        let store = MemStore::default();
        for id in ["openai", "openrouter", "agentrouter", "anthropic", "gemini"] {
            assert!(
                store
                    .set_secret(id, &SecretString::from("test-key-value".to_string()))
                    .is_ok()
            );
            let built = build_provider(&ProviderSpec::new(id), &store);
            assert!(built.is_ok(), "failed to build preset `{id}`");
        }

        let custom = ProviderSpec {
            id: "local-vllm".to_string(),
            kind: Some(ProviderKind::OpenAiCompat),
            base_url: Some("http://localhost:8000/v1".to_string()),
            api_key_env: None,
            policy: HttpPolicy::default(),
        };
        let built_custom = build_provider(&custom, &store);
        assert!(built_custom.is_ok());
    }
}
