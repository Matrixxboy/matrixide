//! Model registry, preset specs, and OS keychain credential state for `openide-ui`.

use std::collections::BTreeMap;
use std::sync::Arc;

use openide_core::{CustomModelEntry, Settings};
use openide_providers::{
    BUILTIN_PRESETS, CredentialBackend, HttpPolicy, KeyringStore, ModelCapabilities, ModelInfo,
    ModelRegistry, ModelRole, ProviderKind, ProviderSpec, RoleSelection, SecretString,
    build_provider, preset_by_id, resolve_api_key,
};

/// Row view-model rendered inside the `ModelPicker` overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDisplayRow {
    /// Provider identifier (`"openai"`, `"anthropic"`, `"ollama"`, etc.).
    pub provider: String,
    /// Model identifier (`"gpt-4o"`, `"claude-sonnet-4-20250514"`, etc.).
    pub id: String,
    /// Friendly display label.
    pub display_name: String,
    /// Context window token count if known.
    pub context_window: Option<u32>,
    /// Supports tool calling.
    pub supports_tools: bool,
    /// Supports reasoning/thinking tokens.
    pub supports_reasoning: bool,
    /// Credential readiness (`"local"`, `"key set"`, or `"no key"`).
    pub credential_badge: &'static str,
    /// Whether this row is currently selected for the active [`ModelRole`].
    pub is_active_for_role: bool,
}

/// Manages active model roles, provider specs, and OS keychain credential presence.
pub struct ModelHubState {
    registry: ModelRegistry,
    specs: Vec<ProviderSpec>,
    configured_keys: BTreeMap<String, bool>,
    rt: Arc<tokio::runtime::Runtime>,
}

impl ModelHubState {
    /// Initializes model state from bundled defaults, `settings`, and OS keychain checks.
    #[must_use]
    pub fn new(settings: &Settings) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map(Arc::new)
            .unwrap_or_else(|_| {
                // Single-threaded runtime fallback avoids panicking if thread spawn is restricted.
                #[allow(clippy::expect_used)]
                Arc::new(
                    tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("tokio current-thread runtime"),
                )
            });

        let mut state = Self {
            registry: ModelRegistry::with_bundled_defaults(),
            specs: Vec::new(),
            configured_keys: BTreeMap::new(),
            rt,
        };
        state.sync_from_settings(settings);
        state
    }

    /// Synchronizes provider definitions and role selections from `settings` and keychain.
    pub fn sync_from_settings(&mut self, settings: &Settings) {
        let mut specs_map: BTreeMap<String, ProviderSpec> = BTreeMap::new();
        for preset in BUILTIN_PRESETS {
            specs_map.insert(preset.id.to_string(), ProviderSpec::new(preset.id));
        }

        for (id, entry) in &settings.providers {
            let spec = specs_map
                .entry(id.clone())
                .or_insert_with(|| ProviderSpec::new(id.clone()));
            if let Some(kind_str) = &entry.kind {
                spec.kind = ProviderKind::from_config_str(kind_str);
            }
            if let Some(base_url) = &entry.base_url {
                spec.base_url = Some(base_url.clone());
            }
            if let Some(env_var) = &entry.api_key_env {
                spec.api_key_env = Some(env_var.clone());
            }
            spec.policy = HttpPolicy::default();
        }

        self.specs = specs_map.into_values().collect();

        for model in &settings.models {
            self.upsert_custom_model(model);
        }

        for (role_key, role_cfg) in &settings.roles {
            if let Some(role) = parse_model_role(role_key) {
                self.registry.set_role(
                    role,
                    RoleSelection {
                        provider: role_cfg.provider.clone(),
                        model: role_cfg.model.clone(),
                        fallbacks: role_cfg
                            .fallbacks
                            .iter()
                            .map(|fb| (fb.provider.clone(), fb.model.clone()))
                            .collect(),
                    },
                );
            }
        }

        self.refresh_credential_flags();
    }

    /// Inserts or updates a user-defined [`CustomModelEntry`] in the model registry.
    pub fn upsert_custom_model(&mut self, entry: &CustomModelEntry) {
        self.registry.upsert(ModelInfo {
            id: entry.id.clone(),
            provider: entry.provider.clone(),
            display_name: entry.display_name.clone(),
            context_window: entry.context_window,
            max_output: entry.max_output,
            supports: ModelCapabilities {
                tools: entry.tools,
                vision: entry.vision,
                reasoning: entry.reasoning,
                streaming: true,
                json: true,
            },
            pricing: None,
        });
    }

    /// Returns the credential readiness badge (`"local"`, `"key set"`, or `"no key"`) for `provider_id`.
    #[must_use]
    pub fn provider_credential_badge(&self, provider_id: &str) -> &'static str {
        let requires_key = preset_by_id(provider_id)
            .map(|p| p.requires_api_key)
            .unwrap_or(false);
        let has_key = self
            .configured_keys
            .get(provider_id)
            .copied()
            .unwrap_or(false);
        if !requires_key && !has_key {
            "local"
        } else if has_key {
            "key set"
        } else {
            "no key"
        }
    }

    /// Returns all known provider specs (presets merged with user `config.toml` providers).
    #[must_use]
    pub fn specs(&self) -> &[ProviderSpec] {
        &self.specs
    }

    /// Re-checks whether API keys exist in the OS keychain or environment variables.
    pub fn refresh_credential_flags(&mut self) {
        self.configured_keys.clear();
        for spec in &self.specs {
            let env_var = spec
                .api_key_env
                .as_deref()
                .or_else(|| preset_by_id(&spec.id).and_then(|p| p.default_env_var));
            let present = resolve_api_key(&KeyringStore, &spec.id, env_var)
                .ok()
                .flatten()
                .is_some();
            self.configured_keys.insert(spec.id.clone(), present);
        }
    }

    /// Returns a compact status-bar label for the primary `agent` role.
    #[must_use]
    pub fn status_bar_label(&self) -> String {
        match self.registry.role(ModelRole::Agent) {
            Some(sel) => format!("agent: {}/{}", sel.provider, sel.model),
            None => "agent: select model".to_string(),
        }
    }

    /// Returns the role at `role_index` wrapped across [`ModelRole::all`].
    #[must_use]
    pub fn role_at(role_index: usize) -> ModelRole {
        let all = ModelRole::all();
        all[role_index % all.len()]
    }

    /// Returns the currently assigned selection for `role`, if any.
    #[must_use]
    pub fn role_selection(&self, role: ModelRole) -> Option<&RoleSelection> {
        self.registry.role(role)
    }

    /// Assigns `(provider, model)` to `role` in the in-memory registry.
    pub fn select_model(&mut self, role: ModelRole, provider: &str, model: &str) {
        let fallbacks = self
            .registry
            .role(role)
            .map(|r| r.fallbacks.clone())
            .unwrap_or_default();
        self.registry.set_role(
            role,
            RoleSelection {
                provider: provider.to_string(),
                model: model.to_string(),
                fallbacks,
            },
        );
    }

    /// Returns sorted model rows annotated with credential readiness and active role status.
    #[must_use]
    pub fn model_rows(&self, active_role: ModelRole) -> Vec<ModelDisplayRow> {
        let active = self.registry.role(active_role);
        self.registry
            .list_all()
            .into_iter()
            .map(|info| {
                let credential_badge = self.provider_credential_badge(&info.provider);
                let is_active_for_role =
                    active.is_some_and(|sel| sel.provider == info.provider && sel.model == info.id);
                ModelDisplayRow {
                    display_name: info.display_name.unwrap_or_else(|| info.id.clone()),
                    provider: info.provider,
                    id: info.id,
                    context_window: info.context_window,
                    supports_tools: info.supports.tools,
                    supports_reasoning: info.supports.reasoning,
                    credential_badge,
                    is_active_for_role,
                }
            })
            .collect()
    }

    /// Persists or clears an API key in the OS keychain without retaining plaintext in UI state.
    pub fn store_api_key(&mut self, provider_id: &str, raw_key: &str) -> Result<(), String> {
        let trimmed = raw_key.trim();
        if trimmed.is_empty() {
            KeyringStore
                .delete_secret(provider_id)
                .map_err(|err| err.to_string())?;
        } else {
            let secret = SecretString::from(trimmed.to_string());
            KeyringStore
                .set_secret(provider_id, &secret)
                .map_err(|err| err.to_string())?;
        }
        self.refresh_credential_flags();
        Ok(())
    }

    /// Prepares a background task closure that tests connectivity and calls `list_models`.
    #[must_use]
    pub fn prepare_refresh_task(
        &self,
        provider_id: &str,
    ) -> Option<impl FnOnce() -> Result<Vec<ModelInfo>, String> + Send + 'static> {
        let spec = self.specs.iter().find(|s| s.id == provider_id)?.clone();
        let rt = Arc::clone(&self.rt);
        Some(move || {
            let provider = build_provider(&spec, &KeyringStore).map_err(|err| err.to_string())?;
            rt.block_on(provider.list_models())
                .map_err(|err| err.to_string())
        })
    }

    /// Merges discovered live models into the registry and returns the number inserted.
    pub fn apply_discovered_models(&mut self, models: Vec<ModelInfo>) -> usize {
        let count = models.len();
        for info in models {
            self.registry.upsert(info);
        }
        count
    }
}

fn parse_model_role(name: &str) -> Option<ModelRole> {
    match name.trim().to_ascii_lowercase().as_str() {
        "agent" => Some(ModelRole::Agent),
        "edit" => Some(ModelRole::Edit),
        "completion" => Some(ModelRole::Completion),
        "summarizer" => Some(ModelRole::Summarizer),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use openide_core::Settings;
    use openide_providers::ModelRole;

    use super::ModelHubState;

    #[test]
    fn syncs_settings_roles_and_tracks_selected_model() {
        let mut settings = Settings::default();
        assert!(
            settings
                .apply_toml(
                    r#"
[providers.custom_local]
kind = "openai_compat"
base_url = "http://localhost:8000/v1"

[[models]]
id = "deepseek-r1:14b"
provider = "custom_local"
display_name = "DeepSeek R1 14B"
context_window = 32768
tools = true
reasoning = true

[roles.agent]
provider = "ollama"
model = "qwen2.5-coder:latest"
"#,
                )
                .is_ok()
        );

        let mut hub = ModelHubState::new(&settings);
        assert_eq!(hub.status_bar_label(), "agent: ollama/qwen2.5-coder:latest");

        let agent_rows = hub.model_rows(ModelRole::Agent);
        assert!(agent_rows.iter().any(|r| r.provider == "custom_local"
            && r.id == "deepseek-r1:14b"
            && r.supports_reasoning));

        hub.select_model(ModelRole::Edit, "anthropic", "claude-sonnet-4-20250514");
        let rows = hub.model_rows(ModelRole::Edit);
        assert!(
            rows.iter()
                .any(|r| r.provider == "anthropic" && r.is_active_for_role)
        );
    }
}
