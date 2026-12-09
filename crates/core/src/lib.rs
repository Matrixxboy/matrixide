//! Headless core editing engine for OpenIDE.
//!
//! All buffer mutations from humans, agents, extensions, and external MCP
//! clients flow through [`Buffer::apply_edit`].

pub mod actor;
pub mod buffer;
pub mod catalog;
pub mod config;
pub mod edit;
pub mod selection;

pub use actor::{Actor, Checkpoint, CheckpointId, OpId, Revision};
pub use buffer::{Buffer, BufferId};
pub use catalog::{AgentProfileDoc, SkillDoc, sanitize_slug};
pub use config::{
    AgentConfig, CustomModelEntry, DEFAULT_CONFIG_TOML, KeybindingEntry, McpConfig,
    McpServerConfig, McpTransport, PermissionLevel, ProviderConfigEntry, RoleConfigEntry,
    RoleFallbackEntry, Settings, SkillsConfig, SyntaxPalette, Theme,
};
pub use edit::{CoreError, EditOperation, EditReceipt, EditRequest, TextEdit};
pub use selection::{Selection, SelectionSet};

/// Build-time product edition for OpenIDE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edition {
    /// Human editor, LSP, terminal, and git without agent or network features.
    Lite,
    /// Lite features plus model providers, agent loop, and MCP support.
    Standard,
    /// Standard features plus WASM extension host and extras.
    Full,
}

impl Edition {
    /// Resolves the [`Edition`] from Cargo feature flags.
    #[must_use]
    pub const fn from_flags(standard: bool, full: bool) -> Self {
        if full {
            Self::Full
        } else if standard {
            Self::Standard
        } else {
            Self::Lite
        }
    }

    /// Returns the human-readable lowercase edition identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lite => "lite",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }

    /// Returns the non-core workspace subsystem crate names expected for this edition.
    #[must_use]
    pub const fn expected_subsystems(self) -> &'static [&'static str] {
        match self {
            Self::Lite => &["openide-fs", "openide-lang"],
            Self::Standard => &[
                "openide-fs",
                "openide-lang",
                "openide-providers",
                "openide-agent",
                "openide-mcp",
            ],
            Self::Full => &[
                "openide-fs",
                "openide-lang",
                "openide-providers",
                "openide-agent",
                "openide-mcp",
                "openide-ext-host",
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Edition;

    #[test]
    fn edition_names_and_flags_match() {
        assert_eq!(Edition::from_flags(false, false), Edition::Lite);
        assert_eq!(Edition::from_flags(true, false), Edition::Standard);
        assert_eq!(Edition::from_flags(false, true), Edition::Full);
        assert_eq!(Edition::from_flags(true, true), Edition::Full);

        assert_eq!(Edition::Lite.as_str(), "lite");
        assert_eq!(Edition::Standard.as_str(), "standard");
        assert_eq!(Edition::Full.as_str(), "full");
    }
}
