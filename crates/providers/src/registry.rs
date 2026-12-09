//! Model registry combining bundled defaults, dynamic `list_models`, and user overrides.

use std::collections::HashMap;
use std::sync::Arc;

use crate::types::{ModelCapabilities, ModelInfo, ModelRole, Provider, ProviderError};

/// Resolved `(provider_id, model_id)` target plus optional fallback chain for a [`ModelRole`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleSelection {
    /// Primary provider ID.
    pub provider: String,
    /// Primary model ID.
    pub model: String,
    /// Ordered fallback `(provider, model)` pairs tried on outage or rate limit.
    pub fallbacks: Vec<(String, String)>,
}

/// Central catalog of known models across configured providers.
#[derive(Debug, Default, Clone)]
pub struct ModelRegistry {
    models: HashMap<(String, String), ModelInfo>,
    roles: HashMap<ModelRole, RoleSelection>,
}

impl ModelRegistry {
    /// Creates a registry populated with bundled default model metadata.
    #[must_use]
    pub fn with_bundled_defaults() -> Self {
        let mut registry = Self::default();
        for info in bundled_default_models() {
            registry.upsert(info);
        }
        registry
    }

    /// Inserts or updates metadata for `(info.provider, info.id)`.
    pub fn upsert(&mut self, info: ModelInfo) {
        self.models
            .insert((info.provider.clone(), info.id.clone()), info);
    }

    /// Queries `provider.list_models()` and merges discovered models into the registry.
    pub async fn refresh_provider(
        &mut self,
        provider: &Arc<dyn Provider>,
    ) -> Result<usize, ProviderError> {
        let discovered = provider.list_models().await?;
        let count = discovered.len();
        for info in discovered {
            self.upsert(info);
        }
        Ok(count)
    }

    /// Returns all known models sorted by `(provider, id)`.
    #[must_use]
    pub fn list_all(&self) -> Vec<ModelInfo> {
        let mut out: Vec<ModelInfo> = self.models.values().cloned().collect();
        out.sort_by(|a, b| a.provider.cmp(&b.provider).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Returns all known models for `provider_id`.
    #[must_use]
    pub fn list_for_provider(&self, provider_id: &str) -> Vec<ModelInfo> {
        let mut out: Vec<ModelInfo> = self
            .models
            .values()
            .filter(|m| m.provider == provider_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// Looks up metadata for `(provider_id, model_id)`.
    #[must_use]
    pub fn get(&self, provider_id: &str, model_id: &str) -> Option<&ModelInfo> {
        self.models
            .get(&(provider_id.to_string(), model_id.to_string()))
    }

    /// Assigns a [`RoleSelection`] for `role`.
    pub fn set_role(&mut self, role: ModelRole, selection: RoleSelection) {
        self.roles.insert(role, selection);
    }

    /// Returns the configured selection for `role`.
    #[must_use]
    pub fn role(&self, role: ModelRole) -> Option<&RoleSelection> {
        self.roles.get(&role)
    }
}

fn bundled_default_models() -> Vec<ModelInfo> {
    let full_caps = ModelCapabilities {
        tools: true,
        vision: true,
        reasoning: true,
        streaming: true,
        json: true,
    };
    let chat_caps = ModelCapabilities {
        tools: true,
        vision: false,
        reasoning: false,
        streaming: true,
        json: true,
    };

    vec![
        ModelInfo {
            id: "gpt-4o".to_string(),
            provider: "openai".to_string(),
            display_name: Some("GPT-4o".to_string()),
            context_window: Some(128_000),
            max_output: Some(16_384),
            supports: chat_caps,
            pricing: None,
        },
        ModelInfo {
            id: "o3-mini".to_string(),
            provider: "openai".to_string(),
            display_name: Some("o3-mini".to_string()),
            context_window: Some(200_000),
            max_output: Some(100_000),
            supports: full_caps,
            pricing: None,
        },
        ModelInfo {
            id: "claude-sonnet-4-20250514".to_string(),
            provider: "anthropic".to_string(),
            display_name: Some("Claude Sonnet 4".to_string()),
            context_window: Some(200_000),
            max_output: Some(16_384),
            supports: full_caps,
            pricing: None,
        },
        ModelInfo {
            id: "gemini-2.5-flash".to_string(),
            provider: "gemini".to_string(),
            display_name: Some("Gemini 2.5 Flash".to_string()),
            context_window: Some(1_048_576),
            max_output: Some(65_536),
            supports: full_caps,
            pricing: None,
        },
        ModelInfo {
            id: "gemini-2.5-pro".to_string(),
            provider: "gemini".to_string(),
            display_name: Some("Gemini 2.5 Pro".to_string()),
            context_window: Some(1_048_576),
            max_output: Some(65_536),
            supports: full_caps,
            pricing: None,
        },
        ModelInfo {
            id: "anthropic/claude-sonnet-4".to_string(),
            provider: "openrouter".to_string(),
            display_name: Some("OpenRouter: Claude Sonnet 4".to_string()),
            context_window: Some(200_000),
            max_output: Some(16_384),
            supports: full_caps,
            pricing: None,
        },
        ModelInfo {
            id: "qwen2.5-coder:latest".to_string(),
            provider: "ollama".to_string(),
            display_name: Some("Qwen 2.5 Coder (Local)".to_string()),
            context_window: Some(32_768),
            max_output: Some(8_192),
            supports: chat_caps,
            pricing: None,
        },
        ModelInfo {
            id: "gpt-4o".to_string(),
            provider: "agentrouter".to_string(),
            display_name: Some("AgentRouter: GPT-4o".to_string()),
            context_window: Some(128_000),
            max_output: Some(16_384),
            supports: chat_caps,
            pricing: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::{ModelRegistry, ModelRole, RoleSelection};

    #[test]
    fn lists_bundled_models_and_resolves_roles() {
        let mut registry = ModelRegistry::with_bundled_defaults();
        assert!(!registry.list_for_provider("openai").is_empty());
        assert!(!registry.list_for_provider("anthropic").is_empty());
        assert!(!registry.list_for_provider("gemini").is_empty());
        assert!(!registry.list_for_provider("openrouter").is_empty());
        assert!(!registry.list_for_provider("ollama").is_empty());
        assert!(!registry.list_for_provider("agentrouter").is_empty());

        registry.set_role(
            ModelRole::Agent,
            RoleSelection {
                provider: "anthropic".to_string(),
                model: "claude-sonnet-4-20250514".to_string(),
                fallbacks: vec![("openai".to_string(), "gpt-4o".to_string())],
            },
        );
        let sel = registry.role(ModelRole::Agent).unwrap();
        assert_eq!(sel.provider, "anthropic");
        assert_eq!(sel.fallbacks.len(), 1);
    }
}
