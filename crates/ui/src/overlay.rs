//! Command palette and project search overlay state.

use openide_fs::SearchMatch;
use openide_lang::CompletionCandidate;

use crate::settings_panel::SettingsOverlayState;

/// Metadata for an executable command shown in the command palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandEntry {
    /// Stable command identifier (also usable in `config.toml` keybindings).
    pub id: &'static str,
    /// Human-readable title displayed in the command palette.
    pub title: &'static str,
    /// Hint text for default shortcut.
    pub shortcut: &'static str,
}

/// Built-in commands exposed via the command palette and config keybindings.
pub const BUILTIN_COMMANDS: &[CommandEntry] = &[
    CommandEntry {
        id: "new_file",
        title: "File: New Untitled Tab",
        shortcut: "Ctrl/Cmd+N",
    },
    CommandEntry {
        id: "open_file",
        title: "File: Open File...",
        shortcut: "Ctrl/Cmd+O",
    },
    CommandEntry {
        id: "open_folder",
        title: "Workspace: Open Folder...",
        shortcut: "Ctrl/Cmd+Shift+O",
    },
    CommandEntry {
        id: "save_file",
        title: "File: Save",
        shortcut: "Ctrl/Cmd+S",
    },
    CommandEntry {
        id: "save_file_as",
        title: "File: Save As...",
        shortcut: "Ctrl/Cmd+Shift+S",
    },
    CommandEntry {
        id: "close_tab",
        title: "Tab: Close Active Tab",
        shortcut: "Ctrl/Cmd+W",
    },
    CommandEntry {
        id: "next_tab",
        title: "Tab: Next Tab",
        shortcut: "Ctrl/Cmd+PageDown",
    },
    CommandEntry {
        id: "prev_tab",
        title: "Tab: Previous Tab",
        shortcut: "Ctrl/Cmd+PageUp",
    },
    CommandEntry {
        id: "project_search",
        title: "Search: Find in Project",
        shortcut: "Ctrl/Cmd+Shift+F",
    },
    CommandEntry {
        id: "toggle_sidebar",
        title: "View: Toggle File Explorer Sidebar",
        shortcut: "Ctrl/Cmd+B",
    },
    CommandEntry {
        id: "toggle_git_panel",
        title: "Git: Toggle Source Control Panel",
        shortcut: "Ctrl/Cmd+Shift+G",
    },
    CommandEntry {
        id: "toggle_terminal",
        title: "Terminal: Toggle Integrated Terminal",
        shortcut: "Ctrl+`",
    },
    CommandEntry {
        id: "toggle_diagnostics",
        title: "LSP: Toggle Problems / Diagnostics Panel",
        shortcut: "Ctrl/Cmd+Shift+M",
    },
    CommandEntry {
        id: "trigger_completion",
        title: "LSP: Trigger Code Completion",
        shortcut: "Ctrl+Space",
    },
    CommandEntry {
        id: "goto_definition",
        title: "LSP: Go to Definition",
        shortcut: "F12",
    },
    CommandEntry {
        id: "rename_symbol",
        title: "LSP: Rename Symbol",
        shortcut: "F2",
    },
    CommandEntry {
        id: "open_settings",
        title: "Preferences: Open Settings UI",
        shortcut: "Ctrl/Cmd+,",
    },
    CommandEntry {
        id: "open_raw_settings",
        title: "Preferences: Open Raw config.toml",
        shortcut: "",
    },
    #[cfg(feature = "standard")]
    CommandEntry {
        id: "model_picker",
        title: "Models: Select Provider, Role & API Key...",
        shortcut: "Ctrl/Cmd+Shift+L",
    },
    CommandEntry {
        id: "theme_dark",
        title: "Theme: OpenIDE Dark",
        shortcut: "",
    },
    CommandEntry {
        id: "theme_light",
        title: "Theme: OpenIDE Light",
        shortcut: "",
    },
    CommandEntry {
        id: "theme_nord",
        title: "Theme: Nord Dark",
        shortcut: "",
    },
    CommandEntry {
        id: "undo",
        title: "Edit: Undo",
        shortcut: "Ctrl/Cmd+Z",
    },
    CommandEntry {
        id: "redo",
        title: "Edit: Redo",
        shortcut: "Ctrl/Cmd+Y",
    },
    CommandEntry {
        id: "add_cursor_above",
        title: "Edit: Add Cursor Above",
        shortcut: "Ctrl/Cmd+Alt+Up",
    },
    CommandEntry {
        id: "add_cursor_below",
        title: "Edit: Add Cursor Below",
        shortcut: "Ctrl/Cmd+Alt+Down",
    },
    CommandEntry {
        id: "clear_secondary_cursors",
        title: "Edit: Collapse to Single Cursor",
        shortcut: "Escape",
    },
];

/// Active modal overlay in the editor window.
#[derive(Debug, Clone, Default)]
pub enum OverlayMode {
    /// Normal editing mode (no modal overlay open).
    #[default]
    None,
    /// Quick-command palette (`Ctrl/Cmd+Shift+P` or `F1`).
    CommandPalette {
        /// Current filter query typed by the user.
        query: String,
        /// Highlighted index in the filtered command list.
        selected: usize,
    },
    /// Project-wide ripgrep search (`Ctrl/Cmd+Shift+F`).
    ProjectSearch {
        /// Search query string.
        query: String,
        /// Highlighted index in `results`.
        selected: usize,
        /// Whether a background ripgrep search is currently running.
        searching: bool,
        /// Latest ripgrep results.
        results: Vec<SearchMatch>,
    },
    /// LSP autocomplete suggestions popup (`Ctrl+Space`).
    Completion {
        /// Request generation ID.
        generation: u64,
        /// Returned completion items.
        items: Vec<CompletionCandidate>,
        /// Highlighted item index.
        selected: usize,
    },
    /// LSP symbol rename input prompt (`F2`).
    RenameSymbol {
        /// Proposed new identifier name.
        new_name: String,
    },
    /// Model provider, role assignment, and OS keychain credential picker.
    #[cfg(feature = "standard")]
    ModelPicker {
        /// Active role index into `ModelRole::all()`.
        role_index: usize,
        /// Highlighted row index in the model list.
        selected: usize,
        /// When `Some`, captures masked API key entry for `api_key_provider`.
        api_key_input: Option<String>,
        /// Provider ID receiving a secret stored in the OS keychain.
        api_key_provider: Option<String>,
        /// Whether a background `list_models` connection test is running.
        testing: bool,
        /// Latest status or error message displayed in the modal header.
        status_note: Option<String>,
    },
    /// Tabbed Settings overlay covering General, Providers/Models, Agents, Skills, and MCP.
    Settings(Box<SettingsOverlayState>),
}

/// Filters [`BUILTIN_COMMANDS`] by case-insensitive substring or subsequence match.
#[must_use]
pub fn filter_commands(query: &str) -> Vec<CommandEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return BUILTIN_COMMANDS.to_vec();
    }

    let needle = trimmed.to_ascii_lowercase();
    let mut scored: Vec<(u8, CommandEntry)> = BUILTIN_COMMANDS
        .iter()
        .filter_map(|&cmd| {
            let title = cmd.title.to_ascii_lowercase();
            let id = cmd.id.to_ascii_lowercase();
            if title.contains(&needle) || id.contains(&needle) {
                Some((0, cmd))
            } else if is_subsequence(&needle, &title) || is_subsequence(&needle, &id) {
                Some((1, cmd))
            } else {
                None
            }
        })
        .collect();

    scored.sort_by_key(|(rank, _)| *rank);
    scored.into_iter().map(|(_, cmd)| cmd).collect()
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut needle_chars = needle.chars();
    let Some(mut target) = needle_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            if let Some(next) = needle_chars.next() {
                target = next;
            } else {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::filter_commands;

    #[test]
    fn filters_commands_by_substring_and_subsequence() {
        let all = filter_commands("");
        assert!(!all.is_empty());

        let theme_cmds = filter_commands("nord");
        assert!(!theme_cmds.is_empty());
        assert_eq!(theme_cmds[0].id, "theme_nord");

        let fuzzy = filter_commands("psearch");
        assert!(fuzzy.iter().any(|c| c.id == "project_search"));
    }
}
