//! Tabbed configuration state and actions for the in-editor Settings overlay.
//!
//! Manages General/Editor, Providers & Models, Agents, Skills, and MCP Servers
//! backed by `config.toml`, OS keychain secrets (`standard`/`full`), and Markdown
//! `.openide/agents/*.md` / `SKILL.md` files on disk.

use std::path::{Path, PathBuf};

use gpui::{Context, MouseButton, Window, div, prelude::*, px, rgb};
use openide_core::{
    AgentProfileDoc, CustomModelEntry, KeybindingEntry, McpServerConfig, McpTransport,
    PermissionLevel, ProviderConfigEntry, Settings, SkillDoc, Theme, sanitize_slug,
};
use openide_fs::{
    CatalogScope, list_agent_files, list_skill_files, remove_catalog_file, write_agent_file,
    write_skill_file,
};

/// Active section tab inside the Settings overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SettingsTab {
    /// Theme, typography, indentation, line numbers, and custom keybindings.
    #[default]
    General,
    /// Model providers, OS keychain API keys, custom model definitions, and role defaults.
    Models,
    /// Agent defaults, permission policy, saved `.md` agents, and new-agent builder.
    Agents,
    /// Discovered `SKILL.md` skills, enable toggles, extra paths, and new-skill builder.
    Skills,
    /// MCP server entries (`stdio` / `http`), tool approval policy, and editor MCP server toggle.
    Mcp,
}

impl SettingsTab {
    /// All tabs rendered in header order.
    pub const ALL: &'static [Self] = &[
        Self::General,
        Self::Models,
        Self::Agents,
        Self::Skills,
        Self::Mcp,
    ];

    /// Display label for the tab pill.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Models => "Providers & Models",
            Self::Agents => "Agents",
            Self::Skills => "Skills",
            Self::Mcp => "MCP",
        }
    }
}

/// Text input currently capturing typing inside the Settings overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsField {
    /// New keybinding shortcut (`ctrl-d`).
    KeybindKey,
    /// New keybinding command ID (`save_file`).
    KeybindCommand,
    /// Provider ID for `+ Add Provider`.
    ProviderId,
    /// Base URL for `+ Add Provider`.
    ProviderBaseUrl,
    /// Env var fallback name for `+ Add Provider`.
    ProviderApiKeyEnv,
    /// Masked API key stored in OS keychain.
    ProviderKeySecret,
    /// Provider ID for `+ Add Model`.
    ModelProvider,
    /// Model ID for `+ Add Model`.
    ModelId,
    /// Optional display name for `+ Add Model`.
    ModelDisplayName,
    /// Context window integer for `+ Add Model`.
    ModelContextWindow,
    /// Allowed command prefix input on Agents tab.
    AgentAllowCmd,
    /// Denied command prefix input on Agents tab.
    AgentDenyCmd,
    /// New agent name.
    NewAgentName,
    /// New agent description.
    NewAgentDescription,
    /// New agent optional `"provider/model"` override.
    NewAgentModel,
    /// New agent comma-separated tools list.
    NewAgentTools,
    /// New agent Markdown system prompt body (supports `Enter` newlines).
    NewAgentPrompt,
    /// Extra skill directory path input.
    SkillExtraPath,
    /// New skill name.
    NewSkillName,
    /// New skill description.
    NewSkillDescription,
    /// New skill Markdown instructions body (supports `Enter` newlines).
    NewSkillInstructions,
    /// New MCP server ID.
    McpServerId,
    /// New MCP server executable (`stdio`).
    McpCommand,
    /// New MCP server space-separated args (`stdio`).
    McpArgs,
    /// New MCP server URL (`http`).
    McpUrl,
    /// New MCP server comma-separated env var names.
    McpEnvKeys,
}

impl SettingsField {
    /// Returns `true` when pressing `Enter` should insert a newline instead of blurring.
    #[must_use]
    pub const fn is_multiline(self) -> bool {
        matches!(self, Self::NewAgentPrompt | Self::NewSkillInstructions)
    }
}

/// Discovered agent profile displayed in the Agents tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredAgent {
    /// Parsed Markdown frontmatter + prompt.
    pub doc: AgentProfileDoc,
    /// `Global` or `Project`.
    pub scope: CatalogScope,
    /// Path on disk.
    pub path: PathBuf,
}

/// Discovered skill displayed in the Skills tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkill {
    /// Parsed `SKILL.md` metadata + instructions.
    pub doc: SkillDoc,
    /// `Global`, `Project`, or `Custom`.
    pub scope: CatalogScope,
    /// Path on disk.
    pub path: PathBuf,
}

/// Mutable draft state backing the Settings modal overlay.
#[derive(Debug, Clone)]
pub struct SettingsOverlayState {
    /// Active section tab.
    pub tab: SettingsTab,
    /// Currently focused text field, if any.
    pub active_field: Option<SettingsField>,
    /// Status feedback banner inside the modal.
    pub status_note: Option<String>,
    /// General -> keybinding draft.
    pub keybind_key: String,
    /// General -> keybinding command draft.
    pub keybind_command: String,
    /// Models -> new provider ID.
    pub provider_id: String,
    /// Models -> protocol kind index (`0=openai_compat, 1=anthropic, 2=gemini`).
    pub provider_kind_idx: usize,
    /// Models -> base URL.
    pub provider_base_url: String,
    /// Models -> env var fallback name.
    pub provider_api_key_env: String,
    /// Models -> provider receiving OS keychain secret.
    pub key_target_provider: Option<String>,
    /// Models -> masked secret input buffer (cleared immediately on save/cancel).
    pub key_secret_buf: String,
    /// Models -> new custom model provider.
    pub model_provider: String,
    /// Models -> new custom model ID.
    pub model_id: String,
    /// Models -> new custom model display name.
    pub model_display_name: String,
    /// Models -> new custom model context window text.
    pub model_context_window: String,
    /// Models -> new custom model `tools` capability.
    pub model_tools: bool,
    /// Models -> new custom model `reasoning` capability.
    pub model_reasoning: bool,
    /// Models -> new custom model `vision` capability.
    pub model_vision: bool,
    /// Agents -> command prefix to allow in autonomous mode.
    pub agent_allow_cmd: String,
    /// Agents -> command prefix to deny.
    pub agent_deny_cmd: String,
    /// Agents -> new agent name.
    pub new_agent_name: String,
    /// Agents -> new agent description.
    pub new_agent_description: String,
    /// Agents -> optional model override (`provider/model`).
    pub new_agent_model: String,
    /// Agents -> default permission tier for new agent.
    pub new_agent_permission: PermissionLevel,
    /// Agents -> comma-separated tool allowlist.
    pub new_agent_tools: String,
    /// Agents -> system prompt body.
    pub new_agent_prompt: String,
    /// Agents -> save in `.openide/agents/` when true, else `~/.config/openide/agents/`.
    pub new_agent_project_scope: bool,
    /// Skills -> extra path input.
    pub skill_extra_path: String,
    /// Skills -> new skill name.
    pub new_skill_name: String,
    /// Skills -> new skill description.
    pub new_skill_description: String,
    /// Skills -> Markdown instructions body.
    pub new_skill_instructions: String,
    /// Skills -> save in `.openide/skills/` when true, else `~/.config/openide/skills/`.
    pub new_skill_project_scope: bool,
    /// MCP -> new server ID.
    pub mcp_server_id: String,
    /// MCP -> transport (`Stdio` or `Http`).
    pub mcp_transport: McpTransport,
    /// MCP -> executable command.
    pub mcp_command: String,
    /// MCP -> space-separated arguments.
    pub mcp_args: String,
    /// MCP -> HTTP endpoint URL.
    pub mcp_url: String,
    /// MCP -> comma-separated env var names.
    pub mcp_env_keys: String,
    /// Discovered agent profiles from disk.
    pub discovered_agents: Vec<DiscoveredAgent>,
    /// Discovered skills from disk.
    pub discovered_skills: Vec<DiscoveredSkill>,
}

impl SettingsOverlayState {
    /// Initializes draft state and scans disk agents/skills.
    #[must_use]
    pub fn new(settings: &Settings, project_root: Option<&Path>) -> Self {
        let mut state = Self {
            tab: SettingsTab::General,
            active_field: None,
            status_note: None,
            keybind_key: String::new(),
            keybind_command: String::new(),
            provider_id: String::new(),
            provider_kind_idx: 0,
            provider_base_url: String::new(),
            provider_api_key_env: String::new(),
            key_target_provider: None,
            key_secret_buf: String::new(),
            model_provider: "ollama".to_string(),
            model_id: String::new(),
            model_display_name: String::new(),
            model_context_window: "32768".to_string(),
            model_tools: true,
            model_reasoning: false,
            model_vision: false,
            agent_allow_cmd: String::new(),
            agent_deny_cmd: String::new(),
            new_agent_name: String::new(),
            new_agent_description: String::new(),
            new_agent_model: String::new(),
            new_agent_permission: PermissionLevel::AskFirst,
            new_agent_tools: "read_file, list_dir, search, edit, diagnostics".to_string(),
            new_agent_prompt: String::new(),
            new_agent_project_scope: project_root.is_some(),
            skill_extra_path: String::new(),
            new_skill_name: String::new(),
            new_skill_description: String::new(),
            new_skill_instructions: String::new(),
            new_skill_project_scope: project_root.is_some(),
            mcp_server_id: String::new(),
            mcp_transport: McpTransport::Stdio,
            mcp_command: String::new(),
            mcp_args: String::new(),
            mcp_url: String::new(),
            mcp_env_keys: String::new(),
            discovered_agents: Vec::new(),
            discovered_skills: Vec::new(),
        };
        state.refresh_catalog(settings, project_root);
        state
    }

    /// Re-scans global, project, and `[skills].extra_paths` Markdown catalogs.
    pub fn refresh_catalog(&mut self, settings: &Settings, project_root: Option<&Path>) {
        let user_agents = Settings::user_agents_dir();
        let proj_agents = project_root.map(Settings::project_agents_dir);
        self.discovered_agents = list_agent_files(user_agents.as_deref(), proj_agents.as_deref())
            .into_iter()
            .filter_map(|file| {
                AgentProfileDoc::from_markdown(&file.id, &file.contents)
                    .ok()
                    .map(|doc| DiscoveredAgent {
                        doc,
                        scope: file.scope,
                        path: file.path,
                    })
            })
            .collect();

        let user_skills = Settings::user_skills_dir();
        let proj_skills = project_root.map(Settings::project_skills_dir);
        let extra: Vec<PathBuf> = settings
            .skills
            .extra_paths
            .iter()
            .map(|raw| {
                let p = PathBuf::from(raw);
                if p.is_relative()
                    && let Some(root) = project_root
                {
                    root.join(p)
                } else {
                    p
                }
            })
            .collect();
        self.discovered_skills =
            list_skill_files(user_skills.as_deref(), proj_skills.as_deref(), &extra)
                .into_iter()
                .filter_map(|file| {
                    SkillDoc::from_markdown(&file.id, &file.contents)
                        .ok()
                        .map(|doc| DiscoveredSkill {
                            doc,
                            scope: file.scope,
                            path: file.path,
                        })
                })
                .collect();
    }

    /// Returns a mutable reference to the currently focused input field buffer.
    pub fn active_buffer_mut(&mut self) -> Option<&mut String> {
        let field = self.active_field?;
        Some(match field {
            SettingsField::KeybindKey => &mut self.keybind_key,
            SettingsField::KeybindCommand => &mut self.keybind_command,
            SettingsField::ProviderId => &mut self.provider_id,
            SettingsField::ProviderBaseUrl => &mut self.provider_base_url,
            SettingsField::ProviderApiKeyEnv => &mut self.provider_api_key_env,
            SettingsField::ProviderKeySecret => &mut self.key_secret_buf,
            SettingsField::ModelProvider => &mut self.model_provider,
            SettingsField::ModelId => &mut self.model_id,
            SettingsField::ModelDisplayName => &mut self.model_display_name,
            SettingsField::ModelContextWindow => &mut self.model_context_window,
            SettingsField::AgentAllowCmd => &mut self.agent_allow_cmd,
            SettingsField::AgentDenyCmd => &mut self.agent_deny_cmd,
            SettingsField::NewAgentName => &mut self.new_agent_name,
            SettingsField::NewAgentDescription => &mut self.new_agent_description,
            SettingsField::NewAgentModel => &mut self.new_agent_model,
            SettingsField::NewAgentTools => &mut self.new_agent_tools,
            SettingsField::NewAgentPrompt => &mut self.new_agent_prompt,
            SettingsField::SkillExtraPath => &mut self.skill_extra_path,
            SettingsField::NewSkillName => &mut self.new_skill_name,
            SettingsField::NewSkillDescription => &mut self.new_skill_description,
            SettingsField::NewSkillInstructions => &mut self.new_skill_instructions,
            SettingsField::McpServerId => &mut self.mcp_server_id,
            SettingsField::McpCommand => &mut self.mcp_command,
            SettingsField::McpArgs => &mut self.mcp_args,
            SettingsField::McpUrl => &mut self.mcp_url,
            SettingsField::McpEnvKeys => &mut self.mcp_env_keys,
        })
    }

    /// Inserts typed/pasted text into the active input field (or ignores when none focused).
    pub fn push_text(&mut self, text: &str) -> bool {
        let Some(field) = self.active_field else {
            return false;
        };
        let sanitized = if field.is_multiline() {
            text.to_string()
        } else {
            text.replace(['\r', '\n'], "")
        };
        if let Some(buf) = self.active_buffer_mut() {
            buf.push_str(&sanitized);
            true
        } else {
            false
        }
    }

    /// Removes the trailing character from the focused field.
    pub fn pop_char(&mut self) -> bool {
        if let Some(buf) = self.active_buffer_mut() {
            buf.pop();
            true
        } else {
            false
        }
    }

    /// Handles `Enter` inside a focused field (`newline` for multiline, blur otherwise).
    pub fn handle_enter(&mut self) {
        if let Some(field) = self.active_field {
            if field.is_multiline() {
                if let Some(buf) = self.active_buffer_mut() {
                    buf.push('\n');
                }
            } else {
                self.active_field = None;
            }
        }
    }

    /// Cycles the active Settings tab forward when `Tab` is pressed.
    pub fn cycle_tab(&mut self) {
        let idx = SettingsTab::ALL
            .iter()
            .position(|&t| t == self.tab)
            .unwrap_or(0);
        self.tab = SettingsTab::ALL[(idx + 1) % SettingsTab::ALL.len()];
        self.active_field = None;
    }

    /// Returns the protocol string for `provider_kind_idx`.
    #[must_use]
    pub const fn provider_kind_str(&self) -> &'static str {
        match self.provider_kind_idx % 3 {
            0 => "openai_compat",
            1 => "anthropic",
            _ => "gemini",
        }
    }
}

/// Validates and adds a provider draft into `settings.providers`.
pub fn add_provider_from_draft(
    settings: &mut Settings,
    draft: &mut SettingsOverlayState,
) -> Result<String, String> {
    let id = sanitize_slug(&draft.provider_id);
    if draft.provider_id.trim().is_empty() {
        return Err("Provider ID must not be empty".to_string());
    }
    let kind = draft.provider_kind_str().to_string();
    let base_url = non_empty_trimmed(&draft.provider_base_url);
    if base_url.is_none()
        && !matches!(
            id.as_str(),
            "openai" | "anthropic" | "gemini" | "ollama" | "openrouter" | "agentrouter"
        )
    {
        return Err("Custom providers require a Base URL".to_string());
    }
    let api_key_env = non_empty_trimmed(&draft.provider_api_key_env);

    settings.providers.insert(
        id.clone(),
        ProviderConfigEntry {
            enabled: true,
            kind: Some(kind),
            base_url,
            api_key_env,
        },
    );
    draft.provider_id.clear();
    draft.provider_base_url.clear();
    draft.provider_api_key_env.clear();
    Ok(format!("Added provider `{id}`"))
}

/// Validates and adds a custom model draft into `settings.models`.
pub fn add_model_from_draft(
    settings: &mut Settings,
    draft: &mut SettingsOverlayState,
) -> Result<CustomModelEntry, String> {
    let provider = draft.model_provider.trim().to_string();
    let id = draft.model_id.trim().to_string();
    if provider.is_empty() || id.is_empty() {
        return Err("Provider and Model ID are required".to_string());
    }
    let display_name = non_empty_trimmed(&draft.model_display_name);
    let context_window = if draft.model_context_window.trim().is_empty() {
        None
    } else {
        Some(
            draft
                .model_context_window
                .trim()
                .parse::<u32>()
                .map_err(|_| "Context window must be a positive integer".to_string())?,
        )
    };
    let entry = CustomModelEntry {
        id: id.clone(),
        provider: provider.clone(),
        display_name,
        context_window,
        max_output: None,
        tools: draft.model_tools,
        reasoning: draft.model_reasoning,
        vision: draft.model_vision,
    };
    if let Some(existing) = settings
        .models
        .iter_mut()
        .find(|m| m.provider == entry.provider && m.id == entry.id)
    {
        *existing = entry.clone();
    } else {
        settings.models.push(entry.clone());
    }
    draft.model_id.clear();
    draft.model_display_name.clear();
    Ok(entry)
}

/// Creates a Markdown agent profile on disk (`<scope>/agents/<slug>.md`).
pub fn create_agent_from_draft(
    draft: &mut SettingsOverlayState,
    project_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let name = draft.new_agent_name.trim().to_string();
    if name.is_empty() {
        return Err("Agent name must not be empty".to_string());
    }
    let slug = sanitize_slug(&name);
    let tools = draft
        .new_agent_tools
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let doc = AgentProfileDoc {
        id: slug.clone(),
        name,
        description: draft.new_agent_description.trim().to_string(),
        model: non_empty_trimmed(&draft.new_agent_model),
        permission: draft.new_agent_permission,
        tools,
        prompt: if draft.new_agent_prompt.trim().is_empty() {
            "Follow workspace conventions and verify changes cleanly.".to_string()
        } else {
            draft.new_agent_prompt.trim().to_string()
        },
    };
    let dir = if draft.new_agent_project_scope {
        let root =
            project_root.ok_or_else(|| "No workspace folder open for project scope".to_string())?;
        Settings::project_agents_dir(root)
    } else {
        Settings::user_agents_dir()
            .ok_or_else(|| "Unable to resolve user config dir".to_string())?
    };
    let path = write_agent_file(&dir, &slug, &doc.to_markdown()).map_err(|e| e.to_string())?;
    draft.new_agent_name.clear();
    draft.new_agent_description.clear();
    draft.new_agent_prompt.clear();
    Ok(path)
}

/// Creates a `SKILL.md` document on disk (`<scope>/skills/<slug>/SKILL.md`).
pub fn create_skill_from_draft(
    draft: &mut SettingsOverlayState,
    project_root: Option<&Path>,
) -> Result<PathBuf, String> {
    let name = draft.new_skill_name.trim().to_string();
    if name.is_empty() {
        return Err("Skill name must not be empty".to_string());
    }
    let slug = sanitize_slug(&name);
    let doc = SkillDoc {
        id: slug.clone(),
        name,
        description: draft.new_skill_description.trim().to_string(),
        instructions: if draft.new_skill_instructions.trim().is_empty() {
            "Describe step-by-step instructions for this skill.".to_string()
        } else {
            draft.new_skill_instructions.trim().to_string()
        },
    };
    let dir = if draft.new_skill_project_scope {
        let root =
            project_root.ok_or_else(|| "No workspace folder open for project scope".to_string())?;
        Settings::project_skills_dir(root)
    } else {
        Settings::user_skills_dir()
            .ok_or_else(|| "Unable to resolve user config dir".to_string())?
    };
    let path = write_skill_file(&dir, &slug, &doc.to_markdown()).map_err(|e| e.to_string())?;
    draft.new_skill_name.clear();
    draft.new_skill_description.clear();
    draft.new_skill_instructions.clear();
    Ok(path)
}

/// Validates and inserts an MCP server draft into `settings.mcp.servers`.
pub fn add_mcp_server_from_draft(
    settings: &mut Settings,
    draft: &mut SettingsOverlayState,
) -> Result<String, String> {
    let id = sanitize_slug(&draft.mcp_server_id);
    if draft.mcp_server_id.trim().is_empty() {
        return Err("MCP server ID must not be empty".to_string());
    }
    let env_keys: Vec<String> = draft
        .mcp_env_keys
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let cfg = match draft.mcp_transport {
        McpTransport::Stdio => {
            let cmd = non_empty_trimmed(&draft.mcp_command)
                .ok_or_else(|| "Stdio MCP server requires a command (e.g. npx)".to_string())?;
            let args = draft
                .mcp_args
                .split_whitespace()
                .map(ToOwned::to_owned)
                .collect();
            McpServerConfig {
                enabled: true,
                transport: McpTransport::Stdio,
                command: Some(cmd),
                args,
                url: None,
                env_keys,
            }
        }
        McpTransport::Http => {
            let url = non_empty_trimmed(&draft.mcp_url)
                .ok_or_else(|| "HTTP MCP server requires a URL".to_string())?;
            McpServerConfig {
                enabled: true,
                transport: McpTransport::Http,
                command: None,
                args: Vec::new(),
                url: Some(url),
                env_keys,
            }
        }
    };
    settings.mcp.servers.insert(id.clone(), cfg);
    draft.mcp_server_id.clear();
    draft.mcp_command.clear();
    draft.mcp_args.clear();
    draft.mcp_url.clear();
    draft.mcp_env_keys.clear();
    Ok(format!("Added MCP server `{id}`"))
}

/// Deletes an agent or skill Markdown file on disk via `openide_fs::remove_catalog_file`.
pub fn delete_catalog_entry(path: &Path) -> Result<(), String> {
    remove_catalog_file(path).map_err(|err| err.to_string())
}

/// Validates and upserts a custom keybinding from draft fields into `settings.keybindings`.
pub fn add_keybinding_from_draft(
    settings: &mut Settings,
    draft: &mut SettingsOverlayState,
) -> Result<String, String> {
    let key = draft.keybind_key.trim().to_string();
    let command = draft.keybind_command.trim().to_string();
    if key.is_empty() || command.is_empty() {
        return Err("Both keystroke and command ID are required".to_string());
    }
    if let Some(existing) = settings
        .keybindings
        .iter_mut()
        .find(|b| b.key.eq_ignore_ascii_case(&key))
    {
        existing.command = command.clone();
    } else {
        settings.keybindings.push(KeybindingEntry {
            key: key.clone(),
            command: command.clone(),
        });
    }
    draft.keybind_key.clear();
    draft.keybind_command.clear();
    Ok(format!("Bound `{key}` -> `{command}`"))
}

/// Clickable pill toggle or action chip.
pub fn render_pill<V: 'static>(
    theme: Theme,
    label: impl Into<String>,
    active: bool,
    cx: &mut Context<V>,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl IntoElement {
    let text: String = label.into();
    div()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(if active {
            rgb(theme.accent)
        } else {
            rgb(theme.element)
        })
        .text_size(px(11.0))
        .text_color(if active {
            rgb(theme.bg)
        } else {
            rgb(theme.text)
        })
        .hover(|s| s.cursor_pointer())
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                on_click(this, window, cx);
            }),
        )
        .child(text)
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_provider_model_keybinding_and_mcp_drafts() {
        let mut settings = Settings::default();
        let mut draft = SettingsOverlayState::new(&settings, None);

        draft.provider_id = "Local vLLM".to_string();
        draft.provider_base_url = "http://localhost:8000/v1".to_string();
        assert!(add_provider_from_draft(&mut settings, &mut draft).is_ok());
        assert!(settings.providers.contains_key("local-vllm"));

        draft.model_provider = "local-vllm".to_string();
        draft.model_id = "qwen3-coder".to_string();
        draft.model_context_window = "65536".to_string();
        assert!(add_model_from_draft(&mut settings, &mut draft).is_ok());
        assert_eq!(settings.models.len(), 1);
        assert_eq!(settings.models[0].context_window, Some(65536));

        draft.keybind_key = "ctrl-d".to_string();
        draft.keybind_command = "add_cursor_below".to_string();
        assert!(add_keybinding_from_draft(&mut settings, &mut draft).is_ok());
        assert_eq!(settings.keybindings.len(), 1);

        draft.mcp_server_id = "github".to_string();
        draft.mcp_transport = McpTransport::Http;
        draft.mcp_url = "http://127.0.0.1:9000/mcp".to_string();
        draft.mcp_env_keys = "GITHUB_TOKEN".to_string();
        assert!(add_mcp_server_from_draft(&mut settings, &mut draft).is_ok());
        assert_eq!(settings.mcp.servers["github"].transport, McpTransport::Http);
    }
}
