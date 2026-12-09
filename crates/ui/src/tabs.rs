//! Multi-tab document state management for `openide-ui`.

use std::path::{Path, PathBuf};

use openide_core::{Buffer, BufferId, Revision};
use openide_lang::{HighlightSpan, LanguageId};

/// A single open editor tab with its buffer, scroll state, and cached syntax spans.
pub struct TabDocument {
    /// Backing rope buffer and op-log.
    pub buffer: Buffer,
    /// First visible line index (0-based).
    pub scroll_top_line: usize,
    /// Detected language for Tree-sitter highlighting.
    pub language: Option<LanguageId>,
    /// Buffer revision corresponding to `highlights`.
    pub highlight_revision: Option<Revision>,
    /// Cached syntax spans across the full buffer.
    pub highlights: Vec<HighlightSpan>,
}

impl TabDocument {
    /// Creates a tab document from an optional file path and initial text.
    #[must_use]
    pub fn new(id: BufferId, path: Option<PathBuf>, text: &str) -> Self {
        let language = path.as_deref().and_then(LanguageId::from_path);
        Self {
            buffer: Buffer::from_text(id, path, text),
            scroll_top_line: 0,
            language,
            highlight_revision: None,
            highlights: Vec::new(),
        }
    }

    /// Returns the short tab title (`[untitled]` if unsaved with no path).
    #[must_use]
    pub fn title(&self) -> String {
        self.buffer
            .path()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| "[untitled]".to_string())
    }

    /// Updates detected language from the buffer's current path.
    pub fn refresh_language(&mut self) {
        let next_lang = self.buffer.path().and_then(LanguageId::from_path);
        if next_lang != self.language {
            self.language = next_lang;
            self.highlight_revision = None;
            self.highlights.clear();
        }
    }
}

/// Manages open editor tabs and active tab selection.
pub struct TabManager {
    tabs: Vec<TabDocument>,
    active: usize,
    next_id: u64,
}

impl TabManager {
    /// Creates a tab manager with one initial tab.
    #[must_use]
    pub fn new(initial_path: Option<PathBuf>, initial_text: &str) -> Self {
        Self {
            tabs: vec![TabDocument::new(BufferId(1), initial_path, initial_text)],
            active: 0,
            next_id: 2,
        }
    }

    /// Returns all open tabs.
    #[must_use]
    pub fn tabs(&self) -> &[TabDocument] {
        &self.tabs
    }

    /// Returns the index of the active tab.
    #[must_use]
    pub const fn active_index(&self) -> usize {
        self.active
    }

    /// Returns the active [`TabDocument`].
    #[must_use]
    pub fn active(&self) -> &TabDocument {
        &self.tabs[self.active]
    }

    /// Returns a mutable reference to the active [`TabDocument`].
    #[must_use]
    pub fn active_mut(&mut self) -> &mut TabDocument {
        &mut self.tabs[self.active]
    }

    /// Returns a mutable slice of all open tabs.
    pub fn tabs_mut(&mut self) -> &mut [TabDocument] {
        &mut self.tabs
    }

    /// Selects tab at `index` if valid.
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    /// Cycles to the next tab (wrapping around).
    pub fn select_next(&mut self) {
        if !self.tabs.is_empty() {
            self.active = (self.active + 1) % self.tabs.len();
        }
    }

    /// Cycles to the previous tab (wrapping around).
    pub fn select_prev(&mut self) {
        if !self.tabs.is_empty() {
            self.active = if self.active == 0 {
                self.tabs.len() - 1
            } else {
                self.active - 1
            };
        }
    }

    /// Opens a new empty untitled tab and activates it.
    pub fn new_untitled(&mut self) -> usize {
        let id = BufferId(self.next_id);
        self.next_id += 1;
        self.tabs.push(TabDocument::new(id, None, ""));
        self.active = self.tabs.len() - 1;
        self.active
    }

    /// Focuses an existing tab matching `path`, or opens a new tab with `text`.
    ///
    /// If the sole existing tab is an unmodified empty untitled buffer, replaces it cleanly.
    pub fn open_or_focus(&mut self, path: PathBuf, text: &str) -> usize {
        if let Some(existing) = self.find_index_by_path(&path) {
            self.active = existing;
            return existing;
        }

        if self.tabs.len() == 1
            && self.tabs[0].buffer.path().is_none()
            && !self.tabs[0].buffer.is_dirty()
            && self.tabs[0].buffer.is_empty()
        {
            let id = BufferId(self.next_id);
            self.next_id += 1;
            self.tabs[0] = TabDocument::new(id, Some(path), text);
            self.active = 0;
            return 0;
        }

        let id = BufferId(self.next_id);
        self.next_id += 1;
        self.tabs.push(TabDocument::new(id, Some(path), text));
        self.active = self.tabs.len() - 1;
        self.active
    }

    /// Closes tab at `index`. Always preserves at least one untitled tab.
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        if self.tabs.len() == 1 {
            let id = BufferId(self.next_id);
            self.next_id += 1;
            self.tabs[0] = TabDocument::new(id, None, "");
            self.active = 0;
            return;
        }

        self.tabs.remove(index);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        } else if index < self.active {
            self.active -= 1;
        }
    }

    /// Finds the index of an open tab with `path`.
    #[must_use]
    pub fn find_index_by_path(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|t| t.buffer.path() == Some(path))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::TabManager;

    #[test]
    fn opens_focuses_cycles_and_closes_tabs() {
        let mut mgr = TabManager::new(None, "");
        assert_eq!(mgr.tabs().len(), 1);

        // Replacing initial clean untitled tab
        let idx = mgr.open_or_focus(PathBuf::from("a.rs"), "fn a() {}");
        assert_eq!(idx, 0);
        assert_eq!(mgr.tabs().len(), 1);
        assert_eq!(mgr.active().title(), "a.rs");

        // Opening second file adds tab
        let idx2 = mgr.open_or_focus(PathBuf::from("b.json"), "{}");
        assert_eq!(idx2, 1);
        assert_eq!(mgr.tabs().len(), 2);

        // Re-opening a.rs focuses existing tab 0
        assert_eq!(mgr.open_or_focus(PathBuf::from("a.rs"), "ignored"), 0);
        assert_eq!(mgr.tabs().len(), 2);

        mgr.select_next();
        assert_eq!(mgr.active_index(), 1);
        mgr.select_prev();
        assert_eq!(mgr.active_index(), 0);

        mgr.close_tab(0);
        assert_eq!(mgr.tabs().len(), 1);
        assert_eq!(mgr.active().title(), "b.json");

        // Closing last tab resets to clean untitled
        mgr.close_tab(0);
        assert_eq!(mgr.tabs().len(), 1);
        assert_eq!(mgr.active().title(), "[untitled]");
    }
}
