//! Settings, keybinding overrides, and UI-agnostic theme palettes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::edit::CoreError;

/// Default user config template written when opening settings for the first time.
pub const DEFAULT_CONFIG_TOML: &str = r#"# OpenIDE configuration (secrets must never be stored in this file)

theme = "openide-dark"
font_size = 14.0
line_height = 22.0
tab_size = 4
insert_spaces = true
show_line_numbers = true

# Example custom keybindings:
# [[keybindings]]
# key = "ctrl-d"
# command = "add_cursor_below"

# Example model provider & role assignments (API keys live in the OS keychain):
# [providers.openai]
# kind = "openai_compat"
# base_url = "https://api.openai.com/v1"
# api_key_env = "OPENAI_API_KEY"
#
# [providers.ollama]
# kind = "openai_compat"
# base_url = "http://localhost:11434/v1"
#
# [roles.agent]
# provider = "openai"
# model = "gpt-4.1"
# temperature = 0.2
"#;

/// User-facing keybinding override mapping a keystroke string to a command ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingEntry {
    /// GPUI-style keystroke pattern (for example, `"ctrl-s"` or `"cmd-shift-p"`).
    pub key: String,
    /// Command identifier (for example, `"save_file"`, `"command_palette"`).
    pub command: String,
}

/// Generic TOML configuration for a configured model provider (`[providers.<id>]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfigEntry {
    /// Whether this provider is active in the UI and agent workflows.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Wire protocol family (`"openai_compat"`, `"anthropic"`, `"gemini"`, or preset alias).
    pub kind: Option<String>,
    /// Endpoint base URL override or custom OpenAI-compatible URL.
    pub base_url: Option<String>,
    /// Optional environment variable fallback name for API key lookup.
    pub api_key_env: Option<String>,
}

impl Default for ProviderConfigEntry {
    fn default() -> Self {
        Self {
            enabled: true,
            kind: None,
            base_url: None,
            api_key_env: None,
        }
    }
}

/// User-defined model definition (`[[models]]`) registered alongside provider presets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomModelEntry {
    /// Model identifier sent to the provider API.
    pub id: String,
    /// Provider identifier (`"openai"`, `"ollama"`, custom provider ID, etc.).
    pub provider: String,
    /// Optional friendly label shown in UI pickers.
    pub display_name: Option<String>,
    /// Optional context window token count.
    pub context_window: Option<u32>,
    /// Optional max output tokens.
    pub max_output: Option<u32>,
    /// Supports tool / function calling.
    #[serde(default = "default_true")]
    pub tools: bool,
    /// Supports reasoning / extended thinking tokens.
    #[serde(default)]
    pub reasoning: bool,
    /// Supports image / vision inputs.
    #[serde(default)]
    pub vision: bool,
}

/// Fallback `(provider, model)` target inside a [`RoleConfigEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleFallbackEntry {
    /// Fallback provider identifier.
    pub provider: String,
    /// Fallback model identifier.
    pub model: String,
}

/// Model assignment and decoding preferences for a logical role (`[roles.<name>]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleConfigEntry {
    /// Primary provider identifier (for example, `"openai"`, `"anthropic"`, `"ollama"`).
    pub provider: String,
    /// Primary model identifier.
    pub model: String,
    /// Optional sampling temperature override.
    pub temperature: Option<f32>,
    /// Optional maximum output tokens override.
    pub max_tokens: Option<u32>,
    /// Ordered fallback targets used if the primary model fails or rate-limits.
    #[serde(default)]
    pub fallbacks: Vec<RoleFallbackEntry>,
}

/// Agent safety permission tier (`[agent].default_permission`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    /// Read files/search only; never edit or run shell commands without manual intervention.
    ReadOnly,
    /// Default: buffer edits become reviewable proposals; shell/MCP calls require approval.
    #[default]
    AskFirst,
    /// Auto-apply edits and run allowlisted commands/tools automatically.
    Autonomous,
}

/// Agent behavior, safety, and default profile settings (`[agent]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// Default permission policy applied to new agent runs.
    pub default_permission: PermissionLevel,
    /// Active default agent profile slug (built-in `"default"` or `.openide/agents/<id>.md`).
    pub default_agent: String,
    /// Maximum tool-call iterations per agent run.
    pub max_steps: u32,
    /// Optional per-run USD spend limit.
    pub max_cost_usd: Option<f64>,
    /// Automatically create a buffer checkpoint before agent runs and applied proposals.
    pub auto_checkpoint: bool,
    /// Command prefixes automatically allowed in autonomous mode.
    pub allow_commands: Vec<String>,
    /// Command prefixes unconditionally blocked.
    pub deny_commands: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            default_permission: PermissionLevel::AskFirst,
            default_agent: "default".to_string(),
            max_steps: 24,
            max_cost_usd: None,
            auto_checkpoint: true,
            allow_commands: Vec::new(),
            deny_commands: Vec::new(),
        }
    }
}

/// Skills discovery and enable/disable configuration (`[skills]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkillsConfig {
    /// Skill slugs disabled by the user.
    pub disabled: Vec<String>,
    /// Additional directories scanned for `SKILL.md` skills.
    pub extra_paths: Vec<String>,
}

/// Transport protocol used by an external MCP server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTransport {
    /// Local child process speaking MCP over stdin/stdout.
    #[default]
    Stdio,
    /// Streamable HTTP / SSE MCP server URL.
    Http,
}

/// External MCP server entry (`[mcp.servers.<id>]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    /// Whether this MCP server is enabled.
    pub enabled: bool,
    /// Server transport kind (`"stdio"` or `"http"`).
    pub transport: McpTransport,
    /// Executable command for `stdio` servers (for example, `"npx"`).
    pub command: Option<String>,
    /// Arguments passed to `command`.
    pub args: Vec<String>,
    /// Endpoint URL for `http` servers.
    pub url: Option<String>,
    /// Environment variable **names** forwarded to the server (never raw secret values).
    pub env_keys: Vec<String>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            transport: McpTransport::Stdio,
            command: None,
            args: Vec::new(),
            url: None,
            env_keys: Vec::new(),
        }
    }
}

/// Model Context Protocol configuration (`[mcp]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpConfig {
    /// Expose OpenIDE's editor buffers and diagnostics as an MCP server.
    pub enable_editor_server: bool,
    /// Require interactive approval before executing external MCP tool calls.
    pub require_tool_approval: bool,
    /// Configured external MCP servers keyed by server ID.
    pub servers: BTreeMap<String, McpServerConfig>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enable_editor_server: false,
            require_tool_approval: true,
            servers: BTreeMap::new(),
        }
    }
}

/// Resolved editor settings after merging defaults, user config, and project config.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    /// Active theme name (`"openide-dark"`, `"openide-light"`, or `"nord-dark"`).
    pub theme: String,
    /// Editor font size in logical pixels.
    pub font_size: f32,
    /// Editor line height in logical pixels.
    pub line_height: f32,
    /// Number of spaces per tab stop.
    pub tab_size: usize,
    /// Insert spaces when pressing `Tab`.
    pub insert_spaces: bool,
    /// Render the line-number gutter.
    pub show_line_numbers: bool,
    /// Custom keybinding overrides applied on top of defaults.
    pub keybindings: Vec<KeybindingEntry>,
    /// Configured model providers keyed by provider ID (`[providers.<id>]`).
    pub providers: BTreeMap<String, ProviderConfigEntry>,
    /// User-registered custom models (`[[models]]`).
    pub models: Vec<CustomModelEntry>,
    /// Configured model assignments keyed by logical role (`[roles.<name>]`).
    pub roles: BTreeMap<String, RoleConfigEntry>,
    /// Agent permissions, defaults, and safety caps (`[agent]`).
    pub agent: AgentConfig,
    /// Skills toggles and custom directories (`[skills]`).
    pub skills: SkillsConfig,
    /// MCP server and tool approval configuration (`[mcp]`).
    pub mcp: McpConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "openide-dark".to_string(),
            font_size: 14.0,
            line_height: 22.0,
            tab_size: 4,
            insert_spaces: true,
            show_line_numbers: true,
            keybindings: Vec::new(),
            providers: BTreeMap::new(),
            models: Vec::new(),
            roles: BTreeMap::new(),
            agent: AgentConfig::default(),
            skills: SkillsConfig::default(),
            mcp: McpConfig::default(),
        }
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialProviderConfigEntry {
    enabled: Option<bool>,
    kind: Option<String>,
    base_url: Option<String>,
    api_key_env: Option<String>,
    api_key: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialAgentConfig {
    default_permission: Option<PermissionLevel>,
    default_agent: Option<String>,
    max_steps: Option<u32>,
    max_cost_usd: Option<f64>,
    auto_checkpoint: Option<bool>,
    #[serde(default)]
    allow_commands: Vec<String>,
    #[serde(default)]
    deny_commands: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialSkillsConfig {
    #[serde(default)]
    disabled: Vec<String>,
    #[serde(default)]
    extra_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialMcpServerConfig {
    enabled: Option<bool>,
    transport: Option<McpTransport>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    url: Option<String>,
    #[serde(default)]
    env_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialMcpConfig {
    enable_editor_server: Option<bool>,
    require_tool_approval: Option<bool>,
    #[serde(default)]
    servers: BTreeMap<String, PartialMcpServerConfig>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialRoleConfigEntry {
    provider: Option<String>,
    model: Option<String>,
    temperature: Option<f32>,
    max_tokens: Option<u32>,
    #[serde(default)]
    fallbacks: Vec<RoleFallbackEntry>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct PartialSettings {
    theme: Option<String>,
    font_size: Option<f32>,
    line_height: Option<f32>,
    tab_size: Option<usize>,
    insert_spaces: Option<bool>,
    show_line_numbers: Option<bool>,
    #[serde(default)]
    keybindings: Vec<KeybindingEntry>,
    #[serde(default)]
    providers: BTreeMap<String, PartialProviderConfigEntry>,
    #[serde(default)]
    models: Vec<CustomModelEntry>,
    #[serde(default)]
    roles: BTreeMap<String, PartialRoleConfigEntry>,
    agent: Option<PartialAgentConfig>,
    skills: Option<PartialSkillsConfig>,
    mcp: Option<PartialMcpConfig>,
}

impl Settings {
    /// Returns the canonical user configuration path (`~/.config/openide/config.toml`).
    #[must_use]
    pub fn user_config_path() -> Option<PathBuf> {
        if let Some(home) = dirs::home_dir() {
            let dot_config = home.join(".config").join("openide").join("config.toml");
            if dot_config.exists() {
                return Some(dot_config);
            }
            return Some(dot_config);
        }
        dirs::config_dir().map(|dir| dir.join("openide").join("config.toml"))
    }

    /// Returns the project-local configuration path (`<root>/.openide/config.toml`).
    #[must_use]
    pub fn project_config_path(project_root: &Path) -> PathBuf {
        project_root.join(".openide").join("config.toml")
    }

    /// Returns the global user agents directory (`~/.config/openide/agents`).
    #[must_use]
    pub fn user_agents_dir() -> Option<PathBuf> {
        Self::user_config_path().and_then(|p| p.parent().map(|dir| dir.join("agents")))
    }

    /// Returns the project-local agents directory (`<root>/.openide/agents`).
    #[must_use]
    pub fn project_agents_dir(project_root: &Path) -> PathBuf {
        project_root.join(".openide").join("agents")
    }

    /// Returns the global user skills directory (`~/.config/openide/skills`).
    #[must_use]
    pub fn user_skills_dir() -> Option<PathBuf> {
        Self::user_config_path().and_then(|p| p.parent().map(|dir| dir.join("skills")))
    }

    /// Returns the project-local skills directory (`<root>/.openide/skills`).
    #[must_use]
    pub fn project_skills_dir(project_root: &Path) -> PathBuf {
        project_root.join(".openide").join("skills")
    }

    /// Serializes `self` into TOML with a secret-safety header comment.
    pub fn to_toml_string(&self) -> Result<String, CoreError> {
        let body = toml::to_string_pretty(self)
            .map_err(|err| CoreError::Config(format!("failed to serialize settings: {err}")))?;
        Ok(format!(
            "# OpenIDE configuration (secrets must never be stored in this file)\n\n{body}"
        ))
    }

    /// Saves `self` cleanly to `path`, creating parent directories if necessary.
    pub fn save_to_path(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                CoreError::Config(format!("failed to create {}: {err}", parent.display()))
            })?;
        }
        let toml_text = self.to_toml_string()?;
        fs::write(path, toml_text).map_err(|err| {
            CoreError::Config(format!("failed to write {}: {err}", path.display()))
        })?;
        Ok(())
    }

    /// Loads defaults merged with optional user config and optional project config.
    pub fn load(project_root: Option<&Path>) -> Result<Self, CoreError> {
        let mut settings = Self::default();

        if let Some(user_path) = Self::user_config_path()
            && user_path.exists()
        {
            let content = fs::read_to_string(&user_path).map_err(|err| {
                CoreError::Config(format!("failed to read {}: {err}", user_path.display()))
            })?;
            settings.apply_toml(&content)?;
        }

        if let Some(root) = project_root {
            let project_path = Self::project_config_path(root);
            if project_path.exists() {
                let content = fs::read_to_string(&project_path).map_err(|err| {
                    CoreError::Config(format!("failed to read {}: {err}", project_path.display()))
                })?;
                settings.apply_toml(&content)?;
            }
        }

        Ok(settings)
    }

    /// Parses `toml_source` and merges present fields into `self`.
    pub fn apply_toml(&mut self, toml_source: &str) -> Result<(), CoreError> {
        let partial: PartialSettings = toml::from_str(toml_source)
            .map_err(|err| CoreError::Config(format!("invalid config.toml: {err}")))?;

        if let Some(theme) = partial.theme {
            self.theme = theme;
        }
        if let Some(font_size) = partial.font_size {
            self.font_size = font_size.clamp(8.0, 48.0);
        }
        if let Some(line_height) = partial.line_height {
            self.line_height = line_height.clamp(12.0, 72.0);
        }
        if let Some(tab_size) = partial.tab_size {
            self.tab_size = tab_size.clamp(1, 16);
        }
        if let Some(insert_spaces) = partial.insert_spaces {
            self.insert_spaces = insert_spaces;
        }
        if let Some(show_line_numbers) = partial.show_line_numbers {
            self.show_line_numbers = show_line_numbers;
        }
        for binding in partial.keybindings {
            if let Some(existing) = self
                .keybindings
                .iter_mut()
                .find(|b| b.key.eq_ignore_ascii_case(&binding.key))
            {
                existing.command = binding.command;
            } else {
                self.keybindings.push(binding);
            }
        }
        for (id, entry) in partial.providers {
            if entry.api_key.is_some() {
                return Err(CoreError::Config(format!(
                    "providers.{id}.api_key is forbidden in config.toml; store secrets in OS keychain or set api_key_env"
                )));
            }
            let target = self.providers.entry(id).or_default();
            if let Some(enabled) = entry.enabled {
                target.enabled = enabled;
            }
            if let Some(kind) = entry.kind {
                target.kind = Some(kind);
            }
            if let Some(base_url) = entry.base_url {
                target.base_url = Some(base_url);
            }
            if let Some(api_key_env) = entry.api_key_env {
                target.api_key_env = Some(api_key_env);
            }
        }
        for model in partial.models {
            if let Some(existing) = self
                .models
                .iter_mut()
                .find(|m| m.provider == model.provider && m.id == model.id)
            {
                *existing = model;
            } else {
                self.models.push(model);
            }
        }
        if let Some(agent_partial) = partial.agent {
            if let Some(perm) = agent_partial.default_permission {
                self.agent.default_permission = perm;
            }
            if let Some(name) = agent_partial.default_agent
                && !name.trim().is_empty()
            {
                self.agent.default_agent = name;
            }
            if let Some(steps) = agent_partial.max_steps {
                self.agent.max_steps = steps.clamp(1, 200);
            }
            if let Some(cost) = agent_partial.max_cost_usd {
                self.agent.max_cost_usd = Some(cost.max(0.0));
            }
            if let Some(cp) = agent_partial.auto_checkpoint {
                self.agent.auto_checkpoint = cp;
            }
            if !agent_partial.allow_commands.is_empty() {
                self.agent.allow_commands = agent_partial.allow_commands;
            }
            if !agent_partial.deny_commands.is_empty() {
                self.agent.deny_commands = agent_partial.deny_commands;
            }
        }
        if let Some(skills_partial) = partial.skills {
            for disabled in skills_partial.disabled {
                if !self.skills.disabled.contains(&disabled) {
                    self.skills.disabled.push(disabled);
                }
            }
            for extra in skills_partial.extra_paths {
                if !self.skills.extra_paths.contains(&extra) {
                    self.skills.extra_paths.push(extra);
                }
            }
        }
        if let Some(mcp_partial) = partial.mcp {
            if let Some(editor_srv) = mcp_partial.enable_editor_server {
                self.mcp.enable_editor_server = editor_srv;
            }
            if let Some(approval) = mcp_partial.require_tool_approval {
                self.mcp.require_tool_approval = approval;
            }
            for (server_id, srv_partial) in mcp_partial.servers {
                let target = self.mcp.servers.entry(server_id).or_default();
                if let Some(enabled) = srv_partial.enabled {
                    target.enabled = enabled;
                }
                if let Some(transport) = srv_partial.transport {
                    target.transport = transport;
                } else if srv_partial.url.is_some() && srv_partial.command.is_none() {
                    target.transport = McpTransport::Http;
                }
                if let Some(cmd) = srv_partial.command {
                    target.command = Some(cmd);
                }
                if !srv_partial.args.is_empty() {
                    target.args = srv_partial.args;
                }
                if let Some(url) = srv_partial.url {
                    target.url = Some(url);
                }
                if !srv_partial.env_keys.is_empty() {
                    target.env_keys = srv_partial.env_keys;
                }
            }
        }
        for (role_name, entry) in partial.roles {
            let key = role_name.to_ascii_lowercase();
            let existing = self.roles.get(&key).cloned();
            let provider = entry
                .provider
                .or_else(|| existing.as_ref().map(|r| r.provider.clone()))
                .ok_or_else(|| {
                    CoreError::Config(format!("roles.{role_name} must specify `provider`"))
                })?;
            let model = entry
                .model
                .or_else(|| existing.as_ref().map(|r| r.model.clone()))
                .ok_or_else(|| {
                    CoreError::Config(format!("roles.{role_name} must specify `model`"))
                })?;
            let temperature = entry
                .temperature
                .or_else(|| existing.as_ref().and_then(|r| r.temperature));
            let max_tokens = entry
                .max_tokens
                .or_else(|| existing.as_ref().and_then(|r| r.max_tokens));
            let fallbacks = if entry.fallbacks.is_empty() {
                existing.map(|r| r.fallbacks).unwrap_or_default()
            } else {
                entry.fallbacks
            };
            self.roles.insert(
                key,
                RoleConfigEntry {
                    provider,
                    model,
                    temperature,
                    max_tokens,
                    fallbacks,
                },
            );
        }
        Ok(())
    }

    /// Returns the indentation string used for the `Tab` key.
    #[must_use]
    pub fn tab_string(&self) -> String {
        if self.insert_spaces {
            " ".repeat(self.tab_size)
        } else {
            "\t".to_string()
        }
    }

    /// Resolves the active [`Theme`] from `self.theme`, falling back to `openide-dark`.
    #[must_use]
    pub fn active_theme(&self) -> Theme {
        Theme::by_name(&self.theme).unwrap_or_else(Theme::openide_dark)
    }
}

/// UI-agnostic syntax highlighting color palette (`0xRRGGBB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxPalette {
    /// Keywords (`fn`, `let`, `return`).
    pub keyword: u32,
    /// Functions and methods.
    pub function: u32,
    /// Types and structs.
    pub type_name: u32,
    /// String and char literals.
    pub string: u32,
    /// Numeric literals.
    pub number: u32,
    /// Comments.
    pub comment: u32,
    /// Operators.
    pub operator: u32,
    /// Punctuation and brackets.
    pub punctuation: u32,
    /// Properties and fields.
    pub property: u32,
    /// Constants and booleans.
    pub constant: u32,
    /// Variables and parameters.
    pub variable: u32,
    /// Attributes and decorators.
    pub attribute: u32,
    /// Modules and namespaces.
    pub module: u32,
}

/// UI-agnostic color theme (`0xRRGGBB` / `0xRRGGBBAA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Theme identifier.
    pub name: &'static str,
    /// Main editor background (`0xRRGGBB`).
    pub bg: u32,
    /// Sidebar, header, and status-bar surface (`0xRRGGBB`).
    pub surface: u32,
    /// Elevated interactive element background (`0xRRGGBB`).
    pub element: u32,
    /// Hover background (`0xRRGGBB`).
    pub element_hover: u32,
    /// Divider / border color (`0xRRGGBB`).
    pub border: u32,
    /// Primary foreground text (`0xRRGGBB`).
    pub text: u32,
    /// Muted foreground text (`0xRRGGBB`).
    pub muted: u32,
    /// Accent color for active tabs, primary cursor, and badges (`0xRRGGBB`).
    pub accent: u32,
    /// Secondary cursor color (`0xRRGGBB`).
    pub secondary_cursor: u32,
    /// Selection highlight (`0xRRGGBBAA`).
    pub selection: u32,
    /// Active line highlight (`0xRRGGBBAA`).
    pub active_line: u32,
    /// Syntax token colors.
    pub syntax: SyntaxPalette,
}

impl Theme {
    /// Lists all built-in theme names.
    #[must_use]
    pub const fn available_names() -> &'static [&'static str] {
        &["openide-dark", "openide-light", "nord-dark"]
    }

    /// Looks up a built-in theme by name (case-insensitive).
    #[must_use]
    pub fn by_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "openide-dark" => Some(Self::openide_dark()),
            "openide-light" => Some(Self::openide_light()),
            "nord-dark" => Some(Self::nord_dark()),
            _ => None,
        }
    }

    /// Default dark theme inspired by Catppuccin Mocha.
    #[must_use]
    pub const fn openide_dark() -> Self {
        Self {
            name: "openide-dark",
            bg: 0x1e1e2e,
            surface: 0x181825,
            element: 0x313244,
            element_hover: 0x45475a,
            border: 0x313244,
            text: 0xcdd6f4,
            muted: 0x6c7086,
            accent: 0x89b4fa,
            secondary_cursor: 0xa6e3a1,
            selection: 0x89b4fa44,
            active_line: 0xffffff0a,
            syntax: SyntaxPalette {
                keyword: 0xcba6f7,
                function: 0x89b4fa,
                type_name: 0xf9e2af,
                string: 0xa6e3a1,
                number: 0xfab387,
                comment: 0x6c7086,
                operator: 0x89dceb,
                punctuation: 0x9399b2,
                property: 0xb4befe,
                constant: 0xfab387,
                variable: 0xcdd6f4,
                attribute: 0xf9e2af,
                module: 0x74c7ec,
            },
        }
    }

    /// High-contrast light theme.
    #[must_use]
    pub const fn openide_light() -> Self {
        Self {
            name: "openide-light",
            bg: 0xeff1f5,
            surface: 0xe6e9ef,
            element: 0xdce0e8,
            element_hover: 0xccd0da,
            border: 0xbcc0cc,
            text: 0x4c4f69,
            muted: 0x7c7f93,
            accent: 0x1e66f5,
            secondary_cursor: 0x40a02b,
            selection: 0x1e66f533,
            active_line: 0x0000000a,
            syntax: SyntaxPalette {
                keyword: 0x8839ef,
                function: 0x1e66f5,
                type_name: 0xdf8e1d,
                string: 0x40a02b,
                number: 0xfe640b,
                comment: 0x8c8fa1,
                operator: 0x04a5e5,
                punctuation: 0x6c6f85,
                property: 0x7287fd,
                constant: 0xfe640b,
                variable: 0x4c4f69,
                attribute: 0xdf8e1d,
                module: 0x209fb5,
            },
        }
    }

    /// Cool-toned Nord-inspired dark theme.
    #[must_use]
    pub const fn nord_dark() -> Self {
        Self {
            name: "nord-dark",
            bg: 0x2e3440,
            surface: 0x272c36,
            element: 0x3b4252,
            element_hover: 0x434c5e,
            border: 0x3b4252,
            text: 0xeceff4,
            muted: 0x7b88a1,
            accent: 0x88c0d0,
            secondary_cursor: 0xa3be8c,
            selection: 0x88c0d044,
            active_line: 0xffffff0a,
            syntax: SyntaxPalette {
                keyword: 0x81a1c1,
                function: 0x88c0d0,
                type_name: 0x8fbcbb,
                string: 0xa3be8c,
                number: 0xb48ead,
                comment: 0x616e88,
                operator: 0x81a1c1,
                punctuation: 0xd8dee9,
                property: 0x88c0d0,
                constant: 0xd08770,
                variable: 0xeceff4,
                attribute: 0xebcb8b,
                module: 0x8fbcbb,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Settings, Theme};

    #[test]
    fn merges_user_and_project_settings_and_keybindings() {
        let mut settings = Settings::default();
        settings
            .apply_toml(
                r#"
theme = "nord-dark"
font_size = 15.0

[[keybindings]]
key = "ctrl-d"
command = "add_cursor_below"
"#,
            )
            .unwrap();
        settings
            .apply_toml(
                r#"
tab_size = 2

[[keybindings]]
key = "ctrl-d"
command = "save_file"
"#,
            )
            .unwrap();

        assert_eq!(settings.theme, "nord-dark");
        assert_eq!(settings.font_size, 15.0);
        assert_eq!(settings.tab_size, 2);
        assert_eq!(settings.tab_string(), "  ");
        assert_eq!(settings.keybindings.len(), 1);
        assert_eq!(settings.keybindings[0].command, "save_file");
        assert_eq!(settings.active_theme().name, "nord-dark");
    }

    #[test]
    fn resolves_builtin_themes_with_fallback() {
        assert_eq!(
            Theme::by_name("openide-light").unwrap().name,
            "openide-light"
        );
        assert!(Theme::by_name("unknown").is_none());
        let settings = Settings {
            theme: "unknown".to_string(),
            ..Default::default()
        };
        assert_eq!(settings.active_theme().name, "openide-dark");
    }

    #[test]
    fn merges_providers_and_roles_and_rejects_inline_api_keys() {
        let mut settings = Settings::default();
        settings
            .apply_toml(
                r#"
[providers.openai]
kind = "openai_compat"
api_key_env = "OPENAI_API_KEY"

[providers.custom]
kind = "openai_compat"
base_url = "http://localhost:8000/v1"

[roles.agent]
provider = "openai"
model = "gpt-4.1"
temperature = 0.2

[[roles.agent.fallbacks]]
provider = "anthropic"
model = "claude-sonnet-4-5"
"#,
            )
            .unwrap();

        settings
            .apply_toml(
                r#"
[roles.agent]
model = "gpt-4.1-mini"
"#,
            )
            .unwrap();

        assert_eq!(
            settings.providers["custom"].base_url.as_deref(),
            Some("http://localhost:8000/v1")
        );
        let agent = &settings.roles["agent"];
        assert_eq!(agent.provider, "openai");
        assert_eq!(agent.model, "gpt-4.1-mini");
        assert_eq!(agent.temperature, Some(0.2));
        assert_eq!(agent.fallbacks.len(), 1);
        assert_eq!(agent.fallbacks[0].provider, "anthropic");

        let rejected = settings.apply_toml(
            r#"
[providers.openai]
api_key = "sk-should-fail"
"#,
        );
        assert!(rejected.is_err());
    }

    #[test]
    fn roundtrips_models_agent_skills_and_mcp_settings_toml() {
        let mut settings = Settings::default();
        let res = settings.apply_toml(
            r#"
[[models]]
id = "qwen3-coder:30b"
provider = "ollama"
display_name = "Qwen 3 Coder"
context_window = 65536
tools = true
reasoning = true

[agent]
default_permission = "autonomous"
default_agent = "rust-reviewer"
max_steps = 40
max_cost_usd = 2.5

[skills]
disabled = ["legacy-skill"]
extra_paths = ["./team-skills"]

[mcp]
enable_editor_server = true
require_tool_approval = false

[mcp.servers.filesystem]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
"#,
        );
        assert!(res.is_ok());

        let Ok(encoded) = settings.to_toml_string() else {
            panic!("failed to serialize settings");
        };
        let mut reloaded = Settings::default();
        assert!(reloaded.apply_toml(&encoded).is_ok());
        assert_eq!(reloaded.models.len(), 1);
        assert_eq!(reloaded.agent.default_agent, "rust-reviewer");
        assert_eq!(reloaded.agent.max_steps, 40);
        assert_eq!(reloaded.skills.disabled, vec!["legacy-skill".to_string()]);
        assert!(reloaded.mcp.enable_editor_server);
        assert_eq!(
            reloaded.mcp.servers["filesystem"].command.as_deref(),
            Some("npx")
        );
    }
}
