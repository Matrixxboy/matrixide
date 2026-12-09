//! Schema and Markdown frontmatter helpers for user-defined Agents and Skills.

use crate::config::PermissionLevel;
use crate::edit::CoreError;

/// Parsed agent profile definition stored as `.openide/agents/<slug>.md` or global config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentProfileDoc {
    /// Slug/identifier derived from filename or frontmatter.
    pub id: String,
    /// Human-readable agent name.
    pub name: String,
    /// Short description of when to use this agent.
    pub description: String,
    /// Optional explicit `"provider/model"` or role override.
    pub model: Option<String>,
    /// Default permission level requested by this agent.
    pub permission: PermissionLevel,
    /// Allowed tool names (empty means default toolset).
    pub tools: Vec<String>,
    /// System prompt / instructions body in Markdown.
    pub prompt: String,
}

impl AgentProfileDoc {
    /// Serializes this agent profile as Markdown with YAML frontmatter.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut lines = vec![
            "---".to_string(),
            format!("name: {}", self.name.trim()),
            format!("description: {}", self.description.trim()),
            format!("permission: {}", permission_as_str(self.permission)),
        ];
        if let Some(model) = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            lines.push(format!("model: {model}"));
        }
        if !self.tools.is_empty() {
            lines.push(format!("tools: {}", self.tools.join(", ")));
        }
        lines.push("---".to_string());
        lines.push(String::new());
        lines.push(self.prompt.trim().to_string());
        lines.push(String::new());
        lines.join("\n")
    }

    /// Parses an agent Markdown file with optional YAML frontmatter (`--- ... ---`).
    pub fn from_markdown(fallback_id: &str, markdown: &str) -> Result<Self, CoreError> {
        let (frontmatter, body) = split_frontmatter(markdown);
        let id = sanitize_slug(fallback_id);
        let mut name = fallback_id.to_string();
        let mut description = String::new();
        let mut model = None;
        let mut permission = PermissionLevel::AskFirst;
        let mut tools = Vec::new();

        for (key, value) in frontmatter {
            match key.as_str() {
                "name" if !value.is_empty() => name = value,
                "description" => description = value,
                "model" if !value.is_empty() => model = Some(value),
                "permission" => {
                    if let Some(parsed) = parse_permission(&value) {
                        permission = parsed;
                    }
                }
                "tools" => {
                    tools = value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .collect();
                }
                _ => {}
            }
        }

        if name.trim().is_empty() {
            return Err(CoreError::Config(
                "agent profile name must not be empty".to_string(),
            ));
        }

        Ok(Self {
            id,
            name,
            description,
            model,
            permission,
            tools,
            prompt: body.trim().to_string(),
        })
    }
}

/// Parsed skill document stored as `.openide/skills/<slug>/SKILL.md` or global config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDoc {
    /// Slug/identifier derived from directory/file or frontmatter.
    pub id: String,
    /// Human-readable skill name.
    pub name: String,
    /// Short description telling agents when this skill applies.
    pub description: String,
    /// Markdown instructions body.
    pub instructions: String,
}

impl SkillDoc {
    /// Serializes this skill as `SKILL.md` with YAML frontmatter.
    #[must_use]
    pub fn to_markdown(&self) -> String {
        [
            "---".to_string(),
            format!("name: {}", self.name.trim()),
            format!("description: {}", self.description.trim()),
            "---".to_string(),
            String::new(),
            self.instructions.trim().to_string(),
            String::new(),
        ]
        .join("\n")
    }

    /// Parses a `SKILL.md` file with optional YAML frontmatter.
    pub fn from_markdown(fallback_id: &str, markdown: &str) -> Result<Self, CoreError> {
        let (frontmatter, body) = split_frontmatter(markdown);
        let id = sanitize_slug(fallback_id);
        let mut name = fallback_id.to_string();
        let mut description = String::new();

        for (key, value) in frontmatter {
            match key.as_str() {
                "name" if !value.is_empty() => name = value,
                "description" => description = value,
                _ => {}
            }
        }

        if name.trim().is_empty() {
            return Err(CoreError::Config(
                "skill name must not be empty".to_string(),
            ));
        }

        Ok(Self {
            id,
            name,
            description,
            instructions: body.trim().to_string(),
        })
    }
}

/// Converts a free-form title into a safe lowercase filename/directory slug.
#[must_use]
pub fn sanitize_slug(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "custom".to_string()
    } else {
        trimmed
    }
}

fn split_frontmatter(input: &str) -> (Vec<(String, String)>, &str) {
    let normalized = input.trim_start_matches('\u{feff}');
    let Some(rest) = normalized
        .strip_prefix("---\r\n")
        .or_else(|| normalized.strip_prefix("---\n"))
    else {
        return (Vec::new(), normalized);
    };

    let Some(end_idx) = rest.find("\n---").or_else(|| rest.find("\r\n---")) else {
        return (Vec::new(), normalized);
    };
    let header = &rest[..end_idx];
    let after_marker = &rest[end_idx..];
    let body = after_marker
        .strip_prefix("\r\n---")
        .or_else(|| after_marker.strip_prefix("\n---"))
        .unwrap_or(after_marker)
        .trim_start_matches(['\r', '\n']);

    let mut pairs = Vec::new();
    for line in header.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            pairs.push((key, val));
        }
    }
    (pairs, body)
}

fn permission_as_str(level: PermissionLevel) -> &'static str {
    match level {
        PermissionLevel::ReadOnly => "read_only",
        PermissionLevel::AskFirst => "ask_first",
        PermissionLevel::Autonomous => "autonomous",
    }
}

fn parse_permission(value: &str) -> Option<PermissionLevel> {
    match value.trim().to_ascii_lowercase().as_str() {
        "read_only" | "readonly" | "read-only" => Some(PermissionLevel::ReadOnly),
        "ask_first" | "ask" | "ask-first" => Some(PermissionLevel::AskFirst),
        "autonomous" | "auto" => Some(PermissionLevel::Autonomous),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_agent_and_skill_markdown() {
        let agent = AgentProfileDoc {
            id: "rust-reviewer".to_string(),
            name: "Rust Reviewer".to_string(),
            description: "Reviews Rust code for safety".to_string(),
            model: Some("anthropic/claude-sonnet-4-20250514".to_string()),
            permission: PermissionLevel::ReadOnly,
            tools: vec!["read_file".to_string(), "search".to_string()],
            prompt: "Inspect diffs carefully.".to_string(),
        };
        let md = agent.to_markdown();
        let Ok(parsed) = AgentProfileDoc::from_markdown("rust-reviewer", &md) else {
            panic!("expected valid agent markdown");
        };
        assert_eq!(parsed, agent);

        let skill = SkillDoc {
            id: "cargo-verify".to_string(),
            name: "Cargo Verify".to_string(),
            description: "Run fmt, clippy, and tests".to_string(),
            instructions: "Run cargo test --workspace".to_string(),
        };
        let skill_md = skill.to_markdown();
        let Ok(parsed_skill) = SkillDoc::from_markdown("cargo-verify", &skill_md) else {
            panic!("expected valid skill markdown");
        };
        assert_eq!(parsed_skill, skill);
    }
}
