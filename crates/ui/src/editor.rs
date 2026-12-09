//! GPUI editor view: tabs, file tree, syntax highlighting, LSP, integrated terminal, and Git.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad,
    PathPromptOptions, Pixels, Point, ScrollDelta, ScrollWheelEvent, ShapedLine, SharedString,
    Style, TextRun, Timer, UTF16Selection, Window, div, fill, point, prelude::*, px, relative, rgb,
    size,
};
#[cfg(feature = "standard")]
use openide_core::RoleConfigEntry;
use openide_core::{
    Actor, Buffer, DEFAULT_CONFIG_TOML, EditRequest, KeybindingEntry, Selection, SelectionSet,
    Settings, TextEdit, Theme,
};
use openide_fs::{
    FileTreeNode, GitStatusSummary, ProjectWatcher, SearchMatch, SearchOptions, WatchEvent,
};
use openide_lang::{DiagnosticSeverity, LspDiagnostic, RenameTextEdit, SyntaxHighlighter};

use crate::lsp_bridge::{LspBridge, LspUiMessage};
#[cfg(feature = "standard")]
use crate::models_panel::ModelHubState;
use crate::overlay::{OverlayMode, filter_commands};
use crate::settings_panel::SettingsTab;
use crate::tabs::TabManager;
use crate::terminal::TerminalSession;
use crate::theme::build_line_text_runs;

#[allow(missing_docs)]
mod editor_actions {
    gpui::actions!(
        openide_editor,
        [
            Backspace,
            Delete,
            Enter,
            Tab,
            Left,
            Right,
            Up,
            Down,
            SelectLeft,
            SelectRight,
            SelectUp,
            SelectDown,
            Home,
            End,
            SelectHome,
            SelectEnd,
            SelectAll,
            Undo,
            Redo,
            Copy,
            Cut,
            Paste,
            NewFile,
            OpenFile,
            OpenFolder,
            SaveFile,
            SaveFileAs,
            CloseTab,
            NextTab,
            PrevTab,
            ToggleSidebar,
            ToggleGitPanel,
            ToggleTerminal,
            ToggleDiagnostics,
            TriggerCompletion,
            GotoDefinition,
            RenameSymbol,
            CommandPalette,
            ProjectSearch,
            OpenSettings,
            ThemeDark,
            ThemeLight,
            ThemeNord,
            AddCursorAbove,
            AddCursorBelow,
            ClearSecondaryCursors,
            Quit,
        ]
    );
}

pub use editor_actions::Quit;
#[cfg(feature = "standard")]
#[allow(missing_docs)]
mod standard_actions {
    gpui::actions!(openide_editor, [ModelPicker]);
}
use editor_actions::{
    AddCursorAbove, AddCursorBelow, Backspace, ClearSecondaryCursors, CloseTab, CommandPalette,
    Copy, Cut, Delete, Down, End, Enter, GotoDefinition, Home, Left, NewFile, NextTab, OpenFile,
    OpenFolder, OpenSettings, Paste, PrevTab, ProjectSearch, Redo, RenameSymbol, Right, SaveFile,
    SaveFileAs, SelectAll, SelectDown, SelectEnd, SelectHome, SelectLeft, SelectRight, SelectUp,
    Tab, ThemeDark, ThemeLight, ThemeNord, ToggleDiagnostics, ToggleGitPanel, ToggleSidebar,
    ToggleTerminal, TriggerCompletion, Undo, Up,
};
#[cfg(feature = "standard")]
use openide_providers::ModelRole;
#[cfg(feature = "standard")]
pub(crate) use standard_actions::ModelPicker;

const EDITOR_PADDING_X: f32 = 12.0;
const EDITOR_PADDING_Y: f32 = 10.0;
const GUTTER_WIDTH: f32 = 56.0;
const SIDEBAR_WIDTH: f32 = 264.0;
const BOTTOM_PANEL_HEIGHT: f32 = 210.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Files,
    Git,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BottomPanel {
    None,
    Terminal,
    Diagnostics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputTarget {
    Editor,
    Terminal,
    GitCommitMessage,
}

/// Registers default and user-configured keybindings on the GPUI application.
pub fn bind_editor_keys(cx: &mut App, custom_bindings: &[KeybindingEntry]) {
    let mod_key = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };

    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, None),
        KeyBinding::new("delete", Delete, None),
        KeyBinding::new("enter", Enter, None),
        KeyBinding::new("tab", Tab, None),
        KeyBinding::new("left", Left, None),
        KeyBinding::new("right", Right, None),
        KeyBinding::new("up", Up, None),
        KeyBinding::new("down", Down, None),
        KeyBinding::new("shift-left", SelectLeft, None),
        KeyBinding::new("shift-right", SelectRight, None),
        KeyBinding::new("shift-up", SelectUp, None),
        KeyBinding::new("shift-down", SelectDown, None),
        KeyBinding::new("home", Home, None),
        KeyBinding::new("end", End, None),
        KeyBinding::new("shift-home", SelectHome, None),
        KeyBinding::new("shift-end", SelectEnd, None),
        KeyBinding::new("escape", ClearSecondaryCursors, None),
        KeyBinding::new("f1", CommandPalette, None),
        KeyBinding::new("f2", RenameSymbol, None),
        KeyBinding::new("f12", GotoDefinition, None),
        KeyBinding::new("ctrl-space", TriggerCompletion, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new(&format!("{mod_key}-j"), ToggleTerminal, None),
        KeyBinding::new(&format!("{mod_key}-a"), SelectAll, None),
        KeyBinding::new(&format!("{mod_key}-z"), Undo, None),
        KeyBinding::new(&format!("{mod_key}-y"), Redo, None),
        KeyBinding::new(&format!("{mod_key}-shift-z"), Redo, None),
        KeyBinding::new(&format!("{mod_key}-c"), Copy, None),
        KeyBinding::new(&format!("{mod_key}-x"), Cut, None),
        KeyBinding::new(&format!("{mod_key}-v"), Paste, None),
        KeyBinding::new(&format!("{mod_key}-n"), NewFile, None),
        KeyBinding::new(&format!("{mod_key}-o"), OpenFile, None),
        KeyBinding::new(&format!("{mod_key}-shift-o"), OpenFolder, None),
        KeyBinding::new(&format!("{mod_key}-s"), SaveFile, None),
        KeyBinding::new(&format!("{mod_key}-shift-s"), SaveFileAs, None),
        KeyBinding::new(&format!("{mod_key}-w"), CloseTab, None),
        KeyBinding::new(&format!("{mod_key}-pagedown"), NextTab, None),
        KeyBinding::new(&format!("{mod_key}-pageup"), PrevTab, None),
        KeyBinding::new(&format!("{mod_key}-b"), ToggleSidebar, None),
        KeyBinding::new(&format!("{mod_key}-shift-g"), ToggleGitPanel, None),
        KeyBinding::new(&format!("{mod_key}-shift-m"), ToggleDiagnostics, None),
        KeyBinding::new(&format!("{mod_key}-shift-p"), CommandPalette, None),
        KeyBinding::new(&format!("{mod_key}-shift-f"), ProjectSearch, None),
        KeyBinding::new(&format!("{mod_key}-,"), OpenSettings, None),
        KeyBinding::new(&format!("{mod_key}-alt-up"), AddCursorAbove, None),
        KeyBinding::new(&format!("{mod_key}-alt-down"), AddCursorBelow, None),
        KeyBinding::new(&format!("{mod_key}-q"), Quit, None),
    ]);

    #[cfg(feature = "standard")]
    cx.bind_keys([KeyBinding::new(
        &format!("{mod_key}-shift-l"),
        ModelPicker,
        None,
    )]);

    for entry in custom_bindings {
        bind_custom_command(cx, &entry.key, &entry.command);
    }
}

fn bind_custom_command(cx: &mut App, key: &str, command: &str) {
    let binding = match command {
        "new_file" => Some(KeyBinding::new(key, NewFile, None)),
        "open_file" => Some(KeyBinding::new(key, OpenFile, None)),
        "open_folder" => Some(KeyBinding::new(key, OpenFolder, None)),
        "save_file" => Some(KeyBinding::new(key, SaveFile, None)),
        "save_file_as" => Some(KeyBinding::new(key, SaveFileAs, None)),
        "close_tab" => Some(KeyBinding::new(key, CloseTab, None)),
        "next_tab" => Some(KeyBinding::new(key, NextTab, None)),
        "prev_tab" => Some(KeyBinding::new(key, PrevTab, None)),
        "toggle_sidebar" => Some(KeyBinding::new(key, ToggleSidebar, None)),
        "toggle_git_panel" => Some(KeyBinding::new(key, ToggleGitPanel, None)),
        "toggle_terminal" => Some(KeyBinding::new(key, ToggleTerminal, None)),
        "toggle_diagnostics" => Some(KeyBinding::new(key, ToggleDiagnostics, None)),
        "trigger_completion" => Some(KeyBinding::new(key, TriggerCompletion, None)),
        "goto_definition" => Some(KeyBinding::new(key, GotoDefinition, None)),
        "rename_symbol" => Some(KeyBinding::new(key, RenameSymbol, None)),
        "command_palette" => Some(KeyBinding::new(key, CommandPalette, None)),
        "project_search" => Some(KeyBinding::new(key, ProjectSearch, None)),
        "open_settings" => Some(KeyBinding::new(key, OpenSettings, None)),
        "theme_dark" => Some(KeyBinding::new(key, ThemeDark, None)),
        "theme_light" => Some(KeyBinding::new(key, ThemeLight, None)),
        "theme_nord" => Some(KeyBinding::new(key, ThemeNord, None)),
        "undo" => Some(KeyBinding::new(key, Undo, None)),
        "redo" => Some(KeyBinding::new(key, Redo, None)),
        "add_cursor_above" => Some(KeyBinding::new(key, AddCursorAbove, None)),
        "add_cursor_below" => Some(KeyBinding::new(key, AddCursorBelow, None)),
        "clear_secondary_cursors" => Some(KeyBinding::new(key, ClearSecondaryCursors, None)),
        #[cfg(feature = "standard")]
        "model_picker" => Some(KeyBinding::new(key, ModelPicker, None)),
        _ => None,
    };
    if let Some(binding) = binding {
        cx.bind_keys([binding]);
    }
}

/// Interactive GPUI workspace editor view supporting tabs, file tree, LSP, terminal, and Git.
pub struct EditorView {
    pub(crate) focus_handle: FocusHandle,
    tabs: TabManager,
    edition_label: &'static str,
    pub(crate) settings: Settings,
    pub(crate) theme: Theme,
    highlighter: SyntaxHighlighter,
    lsp: LspBridge,
    diagnostics: HashMap<PathBuf, Vec<LspDiagnostic>>,
    lsp_versions: HashMap<PathBuf, i32>,
    completion_generation: u64,
    pub(crate) project_root: Option<PathBuf>,
    file_tree: Vec<FileTreeNode>,
    expanded_dirs: HashSet<PathBuf>,
    sidebar_visible: bool,
    sidebar_tab: SidebarTab,
    git_status: Option<GitStatusSummary>,
    git_diff_path: Option<String>,
    git_diff_text: String,
    git_commit_message: String,
    bottom_panel: BottomPanel,
    terminal: Option<TerminalSession>,
    input_target: InputTarget,
    watcher: Option<ProjectWatcher>,
    pub(crate) overlay: OverlayMode,
    search_generation: u64,
    visible_lines: usize,
    line_layouts: Vec<(usize, ShapedLine)>,
    content_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    marked_range: Option<Range<usize>>,
    #[cfg(feature = "standard")]
    pub(crate) models: ModelHubState,
    pub(crate) status_message: String,
}

impl EditorView {
    /// Creates an editor view initialized with settings, project root, and an optional initial file.
    #[must_use]
    pub fn new(
        cx: &mut Context<Self>,
        edition_label: &'static str,
        settings: Settings,
        project_root: Option<PathBuf>,
        initial_path: Option<PathBuf>,
        initial_text: String,
        status_message: String,
    ) -> Self {
        let theme = settings.active_theme();
        let sidebar_visible = project_root.is_some();
        #[cfg(feature = "standard")]
        let models = ModelHubState::new(&settings);
        let mut view = Self {
            focus_handle: cx.focus_handle(),
            tabs: TabManager::new(initial_path, &initial_text),
            edition_label,
            settings,
            theme,
            highlighter: SyntaxHighlighter::new(),
            lsp: LspBridge::new(),
            diagnostics: HashMap::new(),
            lsp_versions: HashMap::new(),
            completion_generation: 0,
            project_root: project_root.clone(),
            file_tree: Vec::new(),
            expanded_dirs: HashSet::new(),
            sidebar_visible,
            sidebar_tab: SidebarTab::Files,
            git_status: None,
            git_diff_path: None,
            git_diff_text: String::new(),
            git_commit_message: String::new(),
            bottom_panel: BottomPanel::None,
            terminal: None,
            input_target: InputTarget::Editor,
            watcher: None,
            overlay: OverlayMode::None,
            search_generation: 0,
            visible_lines: 30,
            line_layouts: Vec::new(),
            content_bounds: None,
            is_selecting: false,
            marked_range: None,
            #[cfg(feature = "standard")]
            models,
            status_message,
        };

        if let Some(root) = project_root {
            view.set_project_root(root, cx);
        }
        view.notify_active_lsp_open();
        view.spawn_runtime_poll(cx);
        view
    }

    /// Returns the window title reflecting the active tab and dirty indicator.
    #[must_use]
    pub fn window_title(&self) -> String {
        let tab = self.tabs.active();
        let dirty = if tab.buffer.is_dirty() { " *" } else { "" };
        format!("OpenIDE ({}) — {}{dirty}", self.edition_label, tab.title())
    }

    fn active_buffer(&self) -> &Buffer {
        &self.tabs.active().buffer
    }

    fn active_buffer_mut(&mut self) -> &mut Buffer {
        &mut self.tabs.active_mut().buffer
    }

    fn sync_window_title(&self, window: &mut Window) {
        window.set_window_title(&self.window_title());
    }

    fn workspace_root_or_file_dir(&self, file_path: &Path) -> PathBuf {
        self.project_root
            .clone()
            .or_else(|| file_path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    fn notify_active_lsp_open(&mut self) {
        let tab = self.tabs.active();
        let Some(lang) = tab.language else {
            return;
        };
        let Some(path) = tab.buffer.path().map(Path::to_path_buf) else {
            return;
        };
        let version = self
            .lsp_versions
            .entry(path.clone())
            .and_modify(|v| *v += 1)
            .or_insert(1);
        let version_num = *version;
        let text = tab.buffer.text();
        let root = self.workspace_root_or_file_dir(&path);
        self.lsp.open_document(lang, root, path, version_num, text);
    }

    fn notify_active_lsp_change(&mut self) {
        let tab = self.tabs.active();
        let Some(lang) = tab.language else {
            return;
        };
        let Some(path) = tab.buffer.path().map(Path::to_path_buf) else {
            return;
        };
        let version = self
            .lsp_versions
            .entry(path.clone())
            .and_modify(|v| *v += 1)
            .or_insert(1);
        self.lsp
            .change_document(lang, path, *version, tab.buffer.text());
    }

    fn spawn_runtime_poll(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(80)).await;
                let updated = this.update(cx, |editor, cx| {
                    let mut dirty = false;
                    if let Some(term) = &mut editor.terminal
                        && term.poll_output()
                    {
                        dirty = true;
                    }

                    let lsp_msgs = editor.lsp.drain_messages();
                    if !lsp_msgs.is_empty() {
                        dirty = true;
                        for msg in lsp_msgs {
                            editor.handle_lsp_message(msg, cx);
                        }
                    }

                    if dirty {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_lsp_message(&mut self, msg: LspUiMessage, cx: &mut Context<Self>) {
        match msg {
            LspUiMessage::Diagnostics { path, diagnostics } => {
                if diagnostics.is_empty() {
                    self.diagnostics.remove(&path);
                } else {
                    self.diagnostics.insert(path, diagnostics);
                }
            }
            LspUiMessage::Status(text) => {
                self.status_message = text;
            }
            LspUiMessage::Completions { generation, items } => {
                if generation != self.completion_generation {
                    return;
                }
                if items.is_empty() {
                    self.status_message = "No completion suggestions".to_string();
                } else {
                    self.overlay = OverlayMode::Completion {
                        generation,
                        items,
                        selected: 0,
                    };
                }
            }
            LspUiMessage::Definitions { locations } => {
                if let Some(loc) = locations.into_iter().next() {
                    let line = loc.line as usize;
                    let col = loc.character as usize;
                    if self.tabs.find_index_by_path(&loc.path).is_some() {
                        self.tabs.open_or_focus(loc.path, "");
                        self.jump_to_line_col(Some(line), Some(col));
                    } else {
                        let path = loc.path;
                        let read_path = path.clone();
                        let bg = cx.background_executor().clone();
                        cx.spawn(async move |this, cx| {
                            if let Ok(contents) = bg
                                .spawn(async move { openide_fs::read_text_file(&read_path) })
                                .await
                            {
                                let _ = this.update(cx, |editor, cx| {
                                    editor
                                        .tabs
                                        .open_or_focus(path, &contents.replace("\r\n", "\n"));
                                    editor.jump_to_line_col(Some(line), Some(col));
                                    editor.notify_active_lsp_open();
                                    cx.notify();
                                });
                            }
                        })
                        .detach();
                    }
                } else {
                    self.status_message = "No definition found".to_string();
                }
            }
            LspUiMessage::RenameEdits { edits } => {
                self.apply_lsp_rename_edits(edits);
            }
        }
    }

    fn apply_lsp_rename_edits(&mut self, edits: Vec<RenameTextEdit>) {
        if edits.is_empty() {
            self.status_message = "Rename produced no workspace edits".to_string();
            return;
        }
        let mut by_path: HashMap<PathBuf, Vec<RenameTextEdit>> = HashMap::new();
        for edit in edits {
            by_path.entry(edit.path.clone()).or_default().push(edit);
        }

        let mut applied_count = 0usize;
        for (path, file_edits) in by_path {
            if let Some(idx) = self.tabs.find_index_by_path(&path) {
                let buf = &mut self.tabs.tabs_mut()[idx].buffer;
                let core_edits: Vec<TextEdit> = file_edits
                    .iter()
                    .map(|e| {
                        let start =
                            lsp_pos_to_char(buf, e.range.start.line, e.range.start.character);
                        let end = lsp_pos_to_char(buf, e.range.end.line, e.range.end.character);
                        TextEdit::replace(start.min(end)..start.max(end), e.new_text.clone())
                    })
                    .collect();
                if buf
                    .apply_edit(EditRequest::new(Actor::Human, core_edits))
                    .is_ok()
                {
                    applied_count += file_edits.len();
                }
            }
        }

        self.notify_active_lsp_change();
        self.status_message = format!("Applied {applied_count} rename edit(s)");
    }

    fn ensure_active_highlights(&mut self) {
        let tab = self.tabs.active_mut();
        let rev = tab.buffer.revision();
        if tab.highlight_revision == Some(rev) {
            return;
        }
        let Some(language) = tab.language else {
            tab.highlights.clear();
            tab.highlight_revision = Some(rev);
            return;
        };
        let text = tab.buffer.text();
        if let Ok(spans) = self.highlighter.highlight(language, &text) {
            tab.highlights = spans;
            tab.highlight_revision = Some(rev);
        }
    }

    fn ensure_primary_cursor_visible(&mut self) {
        let visible = self.visible_lines.max(1);
        let tab = self.tabs.active_mut();
        let (line, _) = tab.buffer.line_col(tab.buffer.selections().primary().head);
        if line < tab.scroll_top_line {
            tab.scroll_top_line = line;
        } else if line >= tab.scroll_top_line + visible {
            tab.scroll_top_line = line + 1 - visible;
        }
    }

    fn apply_human_insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self
            .active_buffer_mut()
            .insert_at_cursors(Actor::Human, text)
        {
            Ok(_) => {
                self.status_message.clear();
                self.ensure_primary_cursor_visible();
                self.notify_active_lsp_change();
                self.sync_window_title(window);
            }
            Err(err) => self.status_message = format!("Edit error: {err}"),
        }
        cx.notify();
    }

    fn set_project_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.project_root = Some(root.clone());
        self.sidebar_visible = true;
        self.expanded_dirs.clear();
        self.refresh_file_tree(cx);
        self.refresh_git_status(cx);

        match ProjectWatcher::new(&root) {
            Ok((watcher, rx)) => {
                self.watcher = Some(watcher);
                self.spawn_watcher_poll(rx, cx);
            }
            Err(err) => {
                self.watcher = None;
                self.status_message = format!("Watcher unavailable: {err}");
            }
        }
        self.reload_settings(cx);
    }

    fn refresh_file_tree(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let tree_res = bg
                .spawn(async move { openide_fs::build_file_tree(&root, 2000) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                if let Ok(tree) = tree_res {
                    editor.file_tree = tree;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_git_status(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            self.git_status = None;
            return;
        };
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg.spawn(async move { openide_fs::git_status(&root) }).await;
            let _ = this.update(cx, |editor, cx| {
                editor.git_status = res.ok();
                cx.notify();
            });
        })
        .detach();
    }

    fn load_git_diff(&mut self, rela_path: String, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        self.git_diff_path = Some(rela_path.clone());
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let path_for_diff = rela_path.clone();
            let res = bg
                .spawn(async move { openide_fs::git_diff_file(&root, &path_for_diff) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                match res {
                    Ok(diff_text) => {
                        editor.git_diff_text = if diff_text.is_empty() {
                            format!("(no diff for {rela_path})")
                        } else {
                            diff_text
                        };
                    }
                    Err(err) => editor.git_diff_text = format!("Diff failed: {err}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn commit_git_changes(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            self.status_message = "Open a folder before committing".to_string();
            return;
        };
        let message = self.git_commit_message.trim().to_string();
        if message.is_empty() {
            self.status_message = "Enter a commit message first".to_string();
            cx.notify();
            return;
        }
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let res = bg
                .spawn(async move { openide_fs::git_commit(&root, &[], &message, None) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                match res {
                    Ok(hash) => {
                        editor.git_commit_message.clear();
                        editor.git_diff_path = None;
                        editor.git_diff_text.clear();
                        editor.input_target = InputTarget::Editor;
                        editor.status_message = format!("Committed {hash}");
                        editor.refresh_git_status(cx);
                    }
                    Err(err) => editor.status_message = format!("Commit failed: {err}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn spawn_watcher_poll(&self, rx: Receiver<WatchEvent>, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(350)).await;
                let mut events = Vec::new();
                while let Ok(ev) = rx.try_recv() {
                    events.push(ev);
                }
                if events.is_empty() {
                    continue;
                }

                let mut tree_dirty = false;
                let mut modified_paths = Vec::new();
                for ev in events {
                    match ev {
                        WatchEvent::Created(_) | WatchEvent::Removed(_) => {
                            tree_dirty = true;
                        }
                        WatchEvent::Modified(path) => {
                            if !modified_paths.contains(&path) {
                                modified_paths.push(path);
                            }
                        }
                    }
                }

                let mut reloads = Vec::new();
                for path in modified_paths {
                    let p = path.clone();
                    if let Ok(text) = bg
                        .spawn(async move { openide_fs::read_text_file(&p) })
                        .await
                    {
                        reloads.push((path, text.replace("\r\n", "\n")));
                    }
                }

                let updated = this.update(cx, |editor, cx| {
                    if tree_dirty {
                        editor.refresh_file_tree(cx);
                    }
                    editor.refresh_git_status(cx);
                    for (path, new_text) in reloads {
                        if let Some(idx) = editor.tabs.find_index_by_path(&path) {
                            let tab = &mut editor.tabs.tabs_mut()[idx];
                            if tab.buffer.is_dirty() {
                                editor.status_message = format!(
                                    "Disk change detected for {} (unsaved edits preserved)",
                                    path.display()
                                );
                            } else if tab.buffer.text() != new_text {
                                let id = tab.buffer.id();
                                tab.buffer = Buffer::from_text(id, Some(path), &new_text);
                                tab.highlight_revision = None;
                            }
                        }
                    }
                    cx.notify();
                });

                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn reload_settings(&mut self, cx: &mut Context<Self>) {
        match Settings::load(self.project_root.as_deref()) {
            Ok(settings) => {
                self.theme = settings.active_theme();
                #[cfg(feature = "standard")]
                self.models.sync_from_settings(&settings);
                self.settings = settings;
                cx.notify();
            }
            Err(err) => {
                self.status_message = format!("Settings error: {err}");
                cx.notify();
            }
        }
    }

    pub(crate) fn open_path_in_tab(
        &mut self,
        path: PathBuf,
        target_line: Option<usize>,
        target_col: Option<usize>,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if let Some(existing_idx) = self.tabs.find_index_by_path(&path) {
            self.tabs.select(existing_idx);
            self.jump_to_line_col(target_line, target_col);
            self.input_target = InputTarget::Editor;
            let title = self.window_title();
            let _ = window_handle.update(cx, |_, window, _| {
                window.set_window_title(&title);
            });
            cx.notify();
            return;
        }

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let read_path = path.clone();
            let result = bg
                .spawn(async move { openide_fs::read_text_file(&read_path) })
                .await;

            let _ = this.update(cx, |editor, cx| {
                match result {
                    Ok(contents) => {
                        let normalized = contents.replace("\r\n", "\n");
                        editor.tabs.open_or_focus(path.clone(), &normalized);
                        editor.jump_to_line_col(target_line, target_col);
                        editor.marked_range = None;
                        editor.input_target = InputTarget::Editor;
                        editor.notify_active_lsp_open();
                        editor.status_message = format!("Opened {}", path.display());
                        let title = editor.window_title();
                        let _ = window_handle.update(cx, |_, window, _| {
                            window.set_window_title(&title);
                        });
                    }
                    Err(err) => {
                        editor.status_message = format!("Open failed: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn jump_to_line_col(&mut self, target_line: Option<usize>, target_col: Option<usize>) {
        if let Some(line) = target_line {
            let col = target_col.unwrap_or(0);
            let char_idx = self.active_buffer().line_col_to_char(line, col);
            self.active_buffer_mut()
                .set_selections(SelectionSet::single(char_idx));
            self.ensure_primary_cursor_visible();
        }
    }

    fn trigger_project_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_generation += 1;
        let generation = self.search_generation;

        if query.trim().is_empty() {
            self.overlay = OverlayMode::ProjectSearch {
                query,
                selected: 0,
                searching: false,
                results: Vec::new(),
            };
            cx.notify();
            return;
        }

        let Some(root) = self.project_root.clone() else {
            self.overlay = OverlayMode::ProjectSearch {
                query,
                selected: 0,
                searching: false,
                results: Vec::new(),
            };
            self.status_message = "Open a folder first to search across project files".to_string();
            cx.notify();
            return;
        };

        self.overlay = OverlayMode::ProjectSearch {
            query: query.clone(),
            selected: 0,
            searching: true,
            results: Vec::new(),
        };
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let search_query = query.clone();
            let result = bg
                .spawn(async move {
                    openide_fs::search_project(&root, &search_query, &SearchOptions::default())
                })
                .await;

            let _ = this.update(cx, |editor, cx| {
                if editor.search_generation != generation {
                    return;
                }
                if let OverlayMode::ProjectSearch {
                    searching, results, ..
                } = &mut editor.overlay
                {
                    *searching = false;
                    match result {
                        Ok(matches) => *results = matches,
                        Err(err) => editor.status_message = format!("Search error: {err}"),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn execute_command_id(
        &mut self,
        command_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.overlay = OverlayMode::None;
        match command_id {
            "new_file" => self.new_file(&NewFile, window, cx),
            "open_file" => self.open_file(&OpenFile, window, cx),
            "open_folder" => self.open_folder(&OpenFolder, window, cx),
            "save_file" => self.save_file(&SaveFile, window, cx),
            "save_file_as" => self.save_file_as(&SaveFileAs, window, cx),
            "close_tab" => self.close_tab(&CloseTab, window, cx),
            "next_tab" => self.next_tab(&NextTab, window, cx),
            "prev_tab" => self.prev_tab(&PrevTab, window, cx),
            "project_search" => self.open_project_search(&ProjectSearch, window, cx),
            "toggle_sidebar" => self.toggle_sidebar(&ToggleSidebar, window, cx),
            "toggle_git_panel" => self.toggle_git_panel(&ToggleGitPanel, window, cx),
            "toggle_terminal" => self.toggle_terminal(&ToggleTerminal, window, cx),
            "toggle_diagnostics" => self.toggle_diagnostics(&ToggleDiagnostics, window, cx),
            "trigger_completion" => self.trigger_completion(&TriggerCompletion, window, cx),
            "goto_definition" => self.goto_definition(&GotoDefinition, window, cx),
            "rename_symbol" => self.open_rename_symbol(&RenameSymbol, window, cx),
            "open_settings" => self.open_settings(&OpenSettings, window, cx),
            "open_raw_settings" => self.open_raw_settings(window, cx),
            #[cfg(feature = "standard")]
            "model_picker" => self.open_model_picker(&ModelPicker, window, cx),
            "theme_dark" => self.apply_theme("openide-dark", cx),
            "theme_light" => self.apply_theme("openide-light", cx),
            "theme_nord" => self.apply_theme("nord-dark", cx),
            "undo" => self.undo(&Undo, window, cx),
            "redo" => self.redo(&Redo, window, cx),
            "add_cursor_above" => self.add_cursor_above(&AddCursorAbove, window, cx),
            "add_cursor_below" => self.add_cursor_below(&AddCursorBelow, window, cx),
            "clear_secondary_cursors" => {
                self.clear_secondary_cursors(&ClearSecondaryCursors, window, cx);
            }
            _ => {}
        }
    }

    pub(crate) fn apply_theme(&mut self, theme_name: &str, cx: &mut Context<Self>) {
        if let Some(theme) = Theme::by_name(theme_name) {
            self.theme = theme;
            self.settings.theme = theme.name.to_string();
            self.status_message = format!("Theme: {}", theme.name);
            cx.notify();
        }
    }

    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.new_untitled();
        self.input_target = InputTarget::Editor;
        self.sync_window_title(window);
        cx.notify();
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.tabs.active_index();
        self.tabs.close_tab(active);
        self.sync_window_title(window);
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.select_next();
        self.sync_window_title(window);
        cx.notify();
    }

    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.tabs.select_prev();
        self.sync_window_title(window);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.sidebar_tab == SidebarTab::Files {
            self.sidebar_visible = false;
        } else {
            self.sidebar_visible = true;
            self.sidebar_tab = SidebarTab::Files;
        }
        cx.notify();
    }

    fn toggle_git_panel(&mut self, _: &ToggleGitPanel, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_visible && self.sidebar_tab == SidebarTab::Git {
            self.sidebar_visible = false;
        } else {
            self.sidebar_visible = true;
            self.sidebar_tab = SidebarTab::Git;
            self.refresh_git_status(cx);
        }
        cx.notify();
    }

    fn toggle_terminal(&mut self, _: &ToggleTerminal, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        if self.bottom_panel == BottomPanel::Terminal {
            self.bottom_panel = BottomPanel::None;
            self.input_target = InputTarget::Editor;
        } else {
            if self.terminal.is_none() {
                match TerminalSession::spawn(self.project_root.as_deref(), 14, 100) {
                    Ok(session) => self.terminal = Some(session),
                    Err(err) => {
                        self.status_message = format!("Terminal launch failed: {err}");
                        cx.notify();
                        return;
                    }
                }
            }
            self.bottom_panel = BottomPanel::Terminal;
            self.input_target = InputTarget::Terminal;
        }
        cx.notify();
    }

    fn toggle_diagnostics(
        &mut self,
        _: &ToggleDiagnostics,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bottom_panel == BottomPanel::Diagnostics {
            self.bottom_panel = BottomPanel::None;
        } else {
            self.bottom_panel = BottomPanel::Diagnostics;
        }
        self.input_target = InputTarget::Editor;
        cx.notify();
    }

    fn trigger_completion(
        &mut self,
        _: &TriggerCompletion,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = self.tabs.active();
        let Some(lang) = tab.language else {
            self.status_message = "LSP completion requires a supported language file".to_string();
            cx.notify();
            return;
        };
        let Some(path) = tab.buffer.path().map(Path::to_path_buf) else {
            self.status_message = "Save file first to request LSP completions".to_string();
            cx.notify();
            return;
        };
        let (line, char_col) = tab.buffer.line_col(tab.buffer.selections().primary().head);
        let utf16_col = char_col_to_lsp_utf16(&tab.buffer, line, char_col);
        let root = self.workspace_root_or_file_dir(&path);

        self.completion_generation += 1;
        let gen_id = self.completion_generation;
        self.lsp
            .request_completion(gen_id, lang, root, path, line as u32, utf16_col);
        self.status_message = "Requesting completions...".to_string();
        cx.notify();
    }

    fn goto_definition(&mut self, _: &GotoDefinition, _: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tabs.active();
        let (Some(lang), Some(path)) = (tab.language, tab.buffer.path().map(Path::to_path_buf))
        else {
            self.status_message = "Go-to-definition requires a saved supported file".to_string();
            cx.notify();
            return;
        };
        let (line, char_col) = tab.buffer.line_col(tab.buffer.selections().primary().head);
        let utf16_col = char_col_to_lsp_utf16(&tab.buffer, line, char_col);
        let root = self.workspace_root_or_file_dir(&path);
        self.lsp
            .request_definition(lang, root, path, line as u32, utf16_col);
        self.status_message = "Resolving definition...".to_string();
        cx.notify();
    }

    fn open_rename_symbol(
        &mut self,
        _: &RenameSymbol,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.active().language.is_none() || self.tabs.active().buffer.path().is_none() {
            self.status_message = "Rename requires a saved supported language file".to_string();
            cx.notify();
            return;
        }
        window.focus(&self.focus_handle);
        self.overlay = OverlayMode::RenameSymbol {
            new_name: String::new(),
        };
        cx.notify();
    }

    fn open_command_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.overlay = OverlayMode::CommandPalette {
            query: String::new(),
            selected: 0,
        };
        cx.notify();
    }

    fn open_project_search(
        &mut self,
        _: &ProjectSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.overlay = OverlayMode::ProjectSearch {
            query: String::new(),
            selected: 0,
            searching: false,
            results: Vec::new(),
        };
        cx.notify();
    }

    fn open_settings(&mut self, _: &OpenSettings, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings_overlay(SettingsTab::General, window, cx);
    }

    pub(crate) fn open_raw_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config_path) = Settings::user_config_path() else {
            self.status_message = "Unable to locate user config directory".to_string();
            cx.notify();
            return;
        };
        let window_handle = window.window_handle();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let ensure_path = config_path.clone();
            let ensure_res = bg
                .spawn(async move {
                    if !ensure_path.exists() {
                        openide_fs::write_text_file(&ensure_path, DEFAULT_CONFIG_TOML)?;
                    }
                    Ok::<_, openide_fs::FsError>(())
                })
                .await;

            let _ = this.update(cx, |editor, cx| match ensure_res {
                Ok(()) => editor.open_path_in_tab(config_path, None, None, window_handle, cx),
                Err(err) => {
                    editor.status_message = format!("Failed to create config.toml: {err}");
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[cfg(feature = "standard")]
    pub(crate) fn open_model_picker(
        &mut self,
        _: &ModelPicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.models.refresh_credential_flags();
        self.overlay = OverlayMode::ModelPicker {
            role_index: 0,
            selected: 0,
            api_key_input: None,
            api_key_provider: None,
            testing: false,
            status_note: None,
        };
        cx.notify();
    }

    #[cfg(feature = "standard")]
    fn apply_model_selection(
        &mut self,
        role_index: usize,
        provider: &str,
        model: &str,
        close_overlay: bool,
        cx: &mut Context<Self>,
    ) {
        let role = ModelHubState::role_at(role_index);
        self.models.select_model(role, provider, model);
        let entry = self
            .settings
            .roles
            .entry(role.as_str().to_string())
            .or_insert_with(|| RoleConfigEntry {
                provider: provider.to_string(),
                model: model.to_string(),
                temperature: None,
                max_tokens: None,
                fallbacks: Vec::new(),
            });
        entry.provider = provider.to_string();
        entry.model = model.to_string();
        let note = format!("Assigned {}: {}/{}", role.as_str(), provider, model);
        self.status_message = note.clone();
        if close_overlay {
            self.overlay = OverlayMode::None;
        } else if let OverlayMode::ModelPicker { status_note, .. } = &mut self.overlay {
            *status_note = Some(note);
        }
        cx.notify();
    }

    #[cfg(feature = "standard")]
    fn trigger_provider_refresh(&mut self, provider_id: String, cx: &mut Context<Self>) {
        let Some(task) = self.models.prepare_refresh_task(&provider_id) else {
            if let OverlayMode::ModelPicker { status_note, .. } = &mut self.overlay {
                *status_note = Some(format!("Unknown provider `{provider_id}`"));
            }
            cx.notify();
            return;
        };

        if let OverlayMode::ModelPicker {
            testing,
            status_note,
            ..
        } = &mut self.overlay
        {
            *testing = true;
            *status_note = Some(format!("Connecting to {provider_id}..."));
        }
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = bg.spawn(async move { task() }).await;
            let _ = this.update(cx, |editor, cx| {
                let message = match result {
                    Ok(models) => {
                        let count = editor.models.apply_discovered_models(models);
                        format!("Connected to {provider_id}: loaded {count} models")
                    }
                    Err(err) => format!("{provider_id} connection failed: {err}"),
                };
                editor.status_message = message.clone();
                if let OverlayMode::ModelPicker {
                    testing,
                    status_note,
                    ..
                } = &mut editor.overlay
                {
                    *testing = false;
                    *status_note = Some(message);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn theme_dark(&mut self, _: &ThemeDark, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_theme("openide-dark", cx);
    }

    fn theme_light(&mut self, _: &ThemeLight, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_theme("openide-light", cx);
    }

    fn theme_nord(&mut self, _: &ThemeNord, _: &mut Window, cx: &mut Context<Self>) {
        self.apply_theme("nord-dark", cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.overlay {
            OverlayMode::CommandPalette { query, selected } => {
                query.pop();
                *selected = 0;
                cx.notify();
                return;
            }
            OverlayMode::ProjectSearch { query, .. } => {
                let mut next_query = query.clone();
                next_query.pop();
                self.trigger_project_search(next_query, cx);
                return;
            }
            OverlayMode::RenameSymbol { new_name } => {
                new_name.pop();
                cx.notify();
                return;
            }
            OverlayMode::Completion { .. } => {
                self.overlay = OverlayMode::None;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker {
                api_key_input: Some(buf),
                ..
            } => {
                buf.pop();
                cx.notify();
                return;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker { .. } => return,
            OverlayMode::Settings(state) => {
                if state.pop_char() {
                    cx.notify();
                }
                return;
            }
            OverlayMode::None => {}
        }

        match self.input_target {
            InputTarget::Terminal => {
                if let Some(term) = &mut self.terminal {
                    let _ = term.write_input("\x08");
                }
                return;
            }
            InputTarget::GitCommitMessage => {
                self.git_commit_message.pop();
                cx.notify();
                return;
            }
            InputTarget::Editor => {}
        }

        if let Err(err) = self.active_buffer_mut().backspace_at_cursors(Actor::Human) {
            self.status_message = format!("Edit error: {err}");
        } else {
            self.status_message.clear();
            self.ensure_primary_cursor_visible();
            self.notify_active_lsp_change();
            self.sync_window_title(window);
        }
        cx.notify();
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, OverlayMode::None) || self.input_target != InputTarget::Editor {
            return;
        }
        if let Err(err) = self
            .active_buffer_mut()
            .delete_forward_at_cursors(Actor::Human)
        {
            self.status_message = format!("Edit error: {err}");
        } else {
            self.status_message.clear();
            self.ensure_primary_cursor_visible();
            self.notify_active_lsp_change();
            self.sync_window_title(window);
        }
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        match &self.overlay {
            OverlayMode::CommandPalette { query, selected } => {
                let commands = filter_commands(query);
                if let Some(cmd) = commands.get(*selected) {
                    let cmd_id = cmd.id;
                    self.execute_command_id(cmd_id, window, cx);
                }
                return;
            }
            OverlayMode::ProjectSearch {
                selected, results, ..
            } => {
                if let Some(m) = results.get(*selected).cloned() {
                    self.overlay = OverlayMode::None;
                    self.open_path_in_tab(
                        m.path,
                        Some(m.line_number.saturating_sub(1) as usize),
                        Some(m.column.saturating_sub(1)),
                        window.window_handle(),
                        cx,
                    );
                }
                return;
            }
            OverlayMode::Completion {
                items, selected, ..
            } => {
                if let Some(item) = items.get(*selected).cloned() {
                    self.overlay = OverlayMode::None;
                    self.apply_human_insert(&item.insert_text, window, cx);
                }
                return;
            }
            OverlayMode::RenameSymbol { new_name } => {
                let target_name = new_name.trim().to_string();
                self.overlay = OverlayMode::None;
                if !target_name.is_empty() {
                    let tab = self.tabs.active();
                    if let (Some(lang), Some(path)) =
                        (tab.language, tab.buffer.path().map(Path::to_path_buf))
                    {
                        let (line, char_col) =
                            tab.buffer.line_col(tab.buffer.selections().primary().head);
                        let utf16_col = char_col_to_lsp_utf16(&tab.buffer, line, char_col);
                        let root = self.workspace_root_or_file_dir(&path);
                        self.lsp.request_rename(
                            lang,
                            root,
                            path,
                            line as u32,
                            utf16_col,
                            target_name,
                        );
                    }
                }
                cx.notify();
                return;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker {
                role_index,
                selected,
                api_key_input,
                api_key_provider,
                ..
            } => {
                if let Some(raw_key) = api_key_input.clone() {
                    let provider_id = api_key_provider.clone().unwrap_or_default();
                    let note = if provider_id.is_empty() {
                        "No provider selected".to_string()
                    } else {
                        match self.models.store_api_key(&provider_id, &raw_key) {
                            Ok(()) => {
                                if raw_key.trim().is_empty() {
                                    format!("Cleared OS keychain key for {provider_id}")
                                } else {
                                    format!("Saved API key for {provider_id} in OS keychain")
                                }
                            }
                            Err(err) => format!("Keychain error for {provider_id}: {err}"),
                        }
                    };
                    self.status_message = note.clone();
                    if let OverlayMode::ModelPicker {
                        api_key_input: inp,
                        api_key_provider: prov,
                        status_note,
                        ..
                    } = &mut self.overlay
                    {
                        *inp = None;
                        *prov = None;
                        *status_note = Some(note);
                    }
                    cx.notify();
                    return;
                }

                let role = ModelHubState::role_at(*role_index);
                let rows = self.models.model_rows(role);
                if let Some(row) = rows.get(*selected) {
                    let role_idx = *role_index;
                    let provider = row.provider.clone();
                    let model = row.id.clone();
                    self.apply_model_selection(role_idx, &provider, &model, true, cx);
                }
                return;
            }
            OverlayMode::Settings(_) => {
                if let OverlayMode::Settings(state) = &mut self.overlay {
                    state.handle_enter();
                }
                cx.notify();
                return;
            }
            OverlayMode::None => {}
        }

        match self.input_target {
            InputTarget::Terminal => {
                if let Some(term) = &mut self.terminal {
                    let eol = if cfg!(windows) { "\r\n" } else { "\n" };
                    let _ = term.write_input(eol);
                }
                return;
            }
            InputTarget::GitCommitMessage => {
                self.commit_git_changes(cx);
                return;
            }
            InputTarget::Editor => {}
        }

        self.apply_human_insert("\n", window, cx);
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if let OverlayMode::Settings(state) = &mut self.overlay {
            state.cycle_tab();
            cx.notify();
            return;
        }
        #[cfg(feature = "standard")]
        if let OverlayMode::ModelPicker {
            role_index,
            selected,
            api_key_input: None,
            ..
        } = &mut self.overlay
        {
            *role_index = (*role_index + 1) % ModelRole::all().len();
            *selected = 0;
            cx.notify();
            return;
        }
        if !matches!(self.overlay, OverlayMode::None) {
            return;
        }
        match self.input_target {
            InputTarget::Terminal => {
                if let Some(term) = &mut self.terminal {
                    let _ = term.write_input("\t");
                }
            }
            InputTarget::GitCommitMessage => {}
            InputTarget::Editor => {
                let tab_str = self.settings.tab_string();
                self.apply_human_insert(&tab_str, window, cx);
            }
        }
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, OverlayMode::None) || self.input_target != InputTarget::Editor {
            return;
        }
        self.active_buffer_mut().move_left(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.overlay, OverlayMode::None) || self.input_target != InputTarget::Editor {
            return;
        }
        self.active_buffer_mut().move_right(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        match &mut self.overlay {
            OverlayMode::CommandPalette { selected, .. }
            | OverlayMode::ProjectSearch { selected, .. }
            | OverlayMode::Completion { selected, .. } => {
                *selected = selected.saturating_sub(1);
                cx.notify();
                return;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker { selected, .. } => {
                *selected = selected.saturating_sub(1);
                cx.notify();
                return;
            }
            OverlayMode::RenameSymbol { .. } | OverlayMode::Settings(_) => return,
            OverlayMode::None => {}
        }
        if self.input_target != InputTarget::Editor {
            return;
        }
        self.active_buffer_mut().move_up(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        match &mut self.overlay {
            OverlayMode::CommandPalette { query, selected } => {
                let len = filter_commands(query).len();
                if len > 0 {
                    *selected = (*selected + 1).min(len - 1);
                }
                cx.notify();
                return;
            }
            OverlayMode::ProjectSearch {
                selected, results, ..
            } => {
                if !results.is_empty() {
                    *selected = (*selected + 1).min(results.len() - 1);
                }
                cx.notify();
                return;
            }
            OverlayMode::Completion {
                items, selected, ..
            } => {
                if !items.is_empty() {
                    *selected = (*selected + 1).min(items.len() - 1);
                }
                cx.notify();
                return;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker {
                role_index,
                selected,
                ..
            } => {
                let role = ModelHubState::role_at(*role_index);
                let len = self.models.model_rows(role).len();
                if len > 0 {
                    *selected = (*selected + 1).min(len - 1);
                }
                cx.notify();
                return;
            }
            OverlayMode::RenameSymbol { .. } | OverlayMode::Settings(_) => return,
            OverlayMode::None => {}
        }
        if self.input_target != InputTarget::Editor {
            return;
        }
        self.active_buffer_mut().move_down(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_left(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_right(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_up(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_down(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_line_start(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_line_end(false);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_line_start(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().move_line_end(true);
        self.ensure_primary_cursor_visible();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.active_buffer_mut().select_all();
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_buffer_mut().undo() {
            Ok(true) => {
                self.status_message = "Undid last edit".to_string();
                self.ensure_primary_cursor_visible();
                self.notify_active_lsp_change();
                self.sync_window_title(window);
            }
            Ok(false) => self.status_message = "Nothing to undo".to_string(),
            Err(err) => self.status_message = format!("Undo failed: {err}"),
        }
        cx.notify();
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_buffer_mut().redo() {
            Ok(true) => {
                self.status_message = "Redid edit".to_string();
                self.ensure_primary_cursor_visible();
                self.notify_active_lsp_change();
                self.sync_window_title(window);
            }
            Ok(false) => self.status_message = "Nothing to redo".to_string(),
            Err(err) => self.status_message = format!("Redo failed: {err}"),
        }
        cx.notify();
    }

    fn selected_text_joined(&self) -> Option<String> {
        let buf = self.active_buffer();
        let full = buf.text();
        let chars: Vec<char> = full.chars().collect();
        let chunks: Vec<String> = buf
            .selections()
            .all()
            .iter()
            .filter(|sel| !sel.is_collapsed())
            .map(|sel| chars[sel.start()..sel.end()].iter().collect())
            .collect();
        if chunks.is_empty() {
            None
        } else {
            Some(chunks.join("\n"))
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.input_target == InputTarget::Terminal
            && self.bottom_panel == BottomPanel::Terminal
            && matches!(self.overlay, OverlayMode::None)
        {
            if let Some(term) = &mut self.terminal {
                let _ = term.write_input("\x03");
            }
            return;
        }
        if let Some(selected) = self.selected_text_joined() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected_text_joined() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
            self.apply_human_insert("", window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let normalized = text.replace("\r\n", "\n");
            match &self.overlay {
                OverlayMode::CommandPalette { query, .. } => {
                    let mut next = query.clone();
                    next.push_str(&normalized);
                    self.overlay = OverlayMode::CommandPalette {
                        query: next,
                        selected: 0,
                    };
                    cx.notify();
                }
                OverlayMode::ProjectSearch { query, .. } => {
                    let mut next = query.clone();
                    next.push_str(&normalized);
                    self.trigger_project_search(next, cx);
                }
                OverlayMode::RenameSymbol { new_name } => {
                    let mut next = new_name.clone();
                    next.push_str(&normalized);
                    self.overlay = OverlayMode::RenameSymbol { new_name: next };
                    cx.notify();
                }
                OverlayMode::Completion { .. } => {}
                #[cfg(feature = "standard")]
                OverlayMode::ModelPicker {
                    api_key_input: Some(buf),
                    ..
                } => {
                    let mut next = buf.clone();
                    next.push_str(normalized.trim());
                    if let OverlayMode::ModelPicker {
                        api_key_input: Some(target),
                        ..
                    } = &mut self.overlay
                    {
                        *target = next;
                    }
                    cx.notify();
                }
                #[cfg(feature = "standard")]
                OverlayMode::ModelPicker { .. } => {}
                OverlayMode::Settings(_) => {
                    if let OverlayMode::Settings(state) = &mut self.overlay
                        && state.push_text(&normalized)
                    {
                        cx.notify();
                    }
                }
                OverlayMode::None => match self.input_target {
                    InputTarget::Terminal => {
                        if let Some(term) = &mut self.terminal {
                            let _ = term.write_input(&normalized);
                        }
                    }
                    InputTarget::GitCommitMessage => {
                        self.git_commit_message.push_str(&normalized);
                        cx.notify();
                    }
                    InputTarget::Editor => self.apply_human_insert(&normalized, window, cx),
                },
            }
        }
    }

    fn add_cursor_above(&mut self, _: &AddCursorAbove, _: &mut Window, cx: &mut Context<Self>) {
        self.add_vertical_cursor(-1);
        cx.notify();
    }

    fn add_cursor_below(&mut self, _: &AddCursorBelow, _: &mut Window, cx: &mut Context<Self>) {
        self.add_vertical_cursor(1);
        cx.notify();
    }

    fn add_vertical_cursor(&mut self, delta: isize) {
        let buf = self.active_buffer_mut();
        let primary = buf.selections().primary();
        let (base_line, base_col) = buf.line_col(primary.head);
        let max_line = buf.len_lines().saturating_sub(1);
        let target_line = (base_line as isize + delta).clamp(0, max_line as isize) as usize;
        if target_line != base_line {
            let pos = buf.line_col_to_char(target_line, base_col);
            buf.add_cursor(pos);
        }
    }

    fn clear_secondary_cursors(
        &mut self,
        _: &ClearSecondaryCursors,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.overlay, OverlayMode::None) {
            self.overlay = OverlayMode::None;
            cx.notify();
            return;
        }
        self.active_buffer_mut().clear_secondary_cursors();
        cx.notify();
    }

    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open File".into()),
        });
        let window_handle = window.window_handle();

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |editor, cx| {
                editor.open_path_in_tab(path, None, None, window_handle, cx);
            });
        })
        .detach();
    }

    fn open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder".into()),
        });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let Some(folder) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |editor, cx| {
                editor.status_message = format!("Opened folder {}", folder.display());
                editor.set_project_root(folder, cx);
            });
        })
        .detach();
    }

    fn save_file(&mut self, _: &SaveFile, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.active_buffer().path().map(Path::to_path_buf) {
            self.write_buffer_to_path(path, window.window_handle(), cx);
        } else {
            self.save_file_as(&SaveFileAs, window, cx);
        }
    }

    fn save_file_as(&mut self, _: &SaveFileAs, window: &mut Window, cx: &mut Context<Self>) {
        let default_dir = self
            .active_buffer()
            .path()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .or_else(|| self.project_root.clone())
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = self
            .active_buffer()
            .path()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .or_else(|| Some("untitled.txt".to_string()));

        let receiver = cx.prompt_for_new_path(&default_dir, suggested.as_deref());
        let window_handle = window.window_handle();

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let _ = this.update(cx, |editor, cx| {
                editor.write_buffer_to_path(path, window_handle, cx);
            });
        })
        .detach();
    }

    fn write_buffer_to_path(
        &mut self,
        path: PathBuf,
        window_handle: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let tab_id = self.active_buffer().id();
        let contents = self.active_buffer().text();
        let expected_rev = self.active_buffer().revision();
        let bg = cx.background_executor().clone();

        self.status_message = format!("Saving {}...", path.display());
        cx.notify();

        cx.spawn(async move |this, cx| {
            let write_path = path.clone();
            let saved_contents = contents.clone();
            let result = bg
                .spawn(async move { openide_fs::write_text_file(&write_path, &contents) })
                .await;

            let _ = this.update(cx, |editor, cx| {
                match result {
                    Ok(()) => {
                        let mut saved_lang = None;
                        if let Some(tab) = editor
                            .tabs
                            .tabs_mut()
                            .iter_mut()
                            .find(|t| t.buffer.id() == tab_id)
                        {
                            if tab.buffer.revision() == expected_rev {
                                tab.buffer.mark_saved(Some(path.clone()));
                                tab.refresh_language();
                            }
                            saved_lang = tab.language;
                        }
                        if let Some(lang) = saved_lang {
                            editor.lsp.save_document(lang, path.clone(), saved_contents);
                        }
                        editor.status_message = format!("Saved {}", path.display());
                        editor.refresh_git_status(cx);

                        let is_user_cfg =
                            Settings::user_config_path().is_some_and(|cfg| cfg == path);
                        let is_project_cfg = editor
                            .project_root
                            .as_deref()
                            .is_some_and(|root| Settings::project_config_path(root) == path);
                        if is_user_cfg || is_project_cfg {
                            editor.reload_settings(cx);
                        }

                        let title = editor.window_title();
                        let _ = window_handle.update(cx, |_, window, _| {
                            window.set_window_title(&title);
                        });
                    }
                    Err(err) => {
                        editor.status_message = format!("Save failed: {err}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn char_index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.content_bounds else {
            return self.active_buffer().selections().primary().head;
        };

        let line_height = self.settings.line_height;
        let tab = self.tabs.active();
        let rel_y = (position.y - bounds.top()).max(px(0.0));
        let row_offset = (rel_y / px(line_height)).floor() as usize;
        let max_line = tab.buffer.len_lines().saturating_sub(1);
        let target_line = (tab.scroll_top_line + row_offset).min(max_line);

        let line_text = tab.buffer.line_trimmed(target_line).unwrap_or_default();
        let rel_x = (position.x - bounds.left()).max(px(0.0));

        let byte_col = self
            .line_layouts
            .iter()
            .find(|(idx, _)| *idx == target_line)
            .map(|(_, shaped)| shaped.closest_index_for_x(rel_x))
            .unwrap_or(0)
            .min(line_text.len());

        let char_col = line_text[..byte_col].chars().count();
        tab.buffer.line_col_to_char(target_line, char_col)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        self.input_target = InputTarget::Editor;
        if !matches!(self.overlay, OverlayMode::None) {
            self.overlay = OverlayMode::None;
        }
        let clicked_char = self.char_index_for_mouse_position(event.position);
        self.is_selecting = true;

        if event.modifiers.alt {
            self.active_buffer_mut().add_cursor(clicked_char);
        } else if event.modifiers.shift {
            let primary = self.active_buffer().selections().primary();
            self.active_buffer_mut()
                .set_selections(SelectionSet::from_selection(Selection::new(
                    primary.anchor,
                    clicked_char,
                )));
        } else {
            self.active_buffer_mut()
                .set_selections(SelectionSet::single(clicked_char));
        }
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        let target_char = self.char_index_for_mouse_position(event.position);
        let primary = self.active_buffer().selections().primary();
        self.active_buffer_mut()
            .set_selections(SelectionSet::from_selection(Selection::new(
                primary.anchor,
                target_char,
            )));
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_height = self.settings.line_height;
        let delta_lines = match event.delta {
            ScrollDelta::Lines(pt) => (-pt.y * 3.0).round() as isize,
            ScrollDelta::Pixels(pt) => (-f32::from(pt.y) / line_height).round() as isize,
        };
        if delta_lines == 0 {
            return;
        }
        let tab = self.tabs.active_mut();
        let max_top = tab.buffer.len_lines().saturating_sub(1);
        tab.scroll_top_line =
            (tab.scroll_top_line as isize + delta_lines).clamp(0, max_top as isize) as usize;
        cx.notify();
    }

    fn char_offset_from_utf16_in_line(line: &str, utf16_offset: usize) -> usize {
        let mut utf16_seen = 0;
        let mut char_count = 0;
        for ch in line.chars() {
            if utf16_seen >= utf16_offset {
                break;
            }
            utf16_seen += ch.len_utf16();
            char_count += 1;
        }
        char_count
    }

    fn char_offset_to_utf16_in_text(text: &str, char_offset: usize) -> usize {
        text.chars().take(char_offset).map(char::len_utf16).sum()
    }

    fn char_offset_from_utf16_in_text(text: &str, utf16_offset: usize) -> usize {
        let mut utf16_seen = 0;
        let mut char_count = 0;
        for ch in text.chars() {
            if utf16_seen >= utf16_offset {
                break;
            }
            utf16_seen += ch.len_utf16();
            char_count += 1;
        }
        char_count
    }

    fn resolve_input_range_chars(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        if let Some(utf16) = range_utf16 {
            let text = self.active_buffer().text();
            let start = Self::char_offset_from_utf16_in_text(&text, utf16.start);
            let end = Self::char_offset_from_utf16_in_text(&text, utf16.end);
            start.min(end)..start.max(end)
        } else if let Some(marked) = self.marked_range.clone() {
            marked
        } else {
            self.active_buffer().selections().primary().range()
        }
    }

    fn diagnostic_counts(&self) -> (usize, usize) {
        let mut errors = 0usize;
        let mut warnings = 0usize;
        for diags in self.diagnostics.values() {
            for d in diags {
                match d.severity {
                    Some(DiagnosticSeverity::ERROR) => errors += 1,
                    Some(DiagnosticSeverity::WARNING) => warnings += 1,
                    _ => {}
                }
            }
        }
        (errors, warnings)
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_tab = self.sidebar_tab;

        let mut panel = div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .bg(rgb(theme.surface))
            .border_r_1()
            .border_color(rgb(theme.border))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(34.0))
                    .px(px(8.0))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .child(sidebar_tab_button(
                                theme,
                                "Files",
                                active_tab == SidebarTab::Files,
                                cx.listener(|this, _, _, cx| {
                                    this.sidebar_tab = SidebarTab::Files;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_tab_button(
                                theme,
                                "Git",
                                active_tab == SidebarTab::Git,
                                cx.listener(|this, _, _, cx| {
                                    this.sidebar_tab = SidebarTab::Git;
                                    this.refresh_git_status(cx);
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(toolbar_button(
                        theme,
                        "Folder",
                        cx.listener(|this, _, window, cx| {
                            this.open_folder(&OpenFolder, window, cx);
                        }),
                    )),
            );

        match active_tab {
            SidebarTab::Files => {
                let mut rows: Vec<(usize, bool, bool, String, PathBuf)> = Vec::new();
                collect_visible_tree_rows(&self.file_tree, &self.expanded_dirs, 0, &mut rows, 400);
                let active_path = self.active_buffer().path().map(Path::to_path_buf);

                panel =
                    panel.child(
                        div().flex_1().overflow_hidden().py(px(4.0)).children(
                            rows.into_iter()
                                .map(|(depth, is_dir, expanded, name, path)| {
                                    let is_active = active_path.as_ref() == Some(&path);
                                    let indent = (depth as f32) * 14.0 + 10.0;
                                    let prefix = if is_dir {
                                        if expanded { "▾ " } else { "▸ " }
                                    } else {
                                        "  "
                                    };
                                    let click_path = path.clone();

                                    div()
                                        .px(px(8.0))
                                        .pl(px(indent))
                                        .py(px(3.0))
                                        .text_size(px(12.0))
                                        .bg(if is_active {
                                            rgb(theme.element)
                                        } else {
                                            rgb(theme.surface)
                                        })
                                        .text_color(if is_active {
                                            rgb(theme.accent)
                                        } else if is_dir {
                                            rgb(theme.text)
                                        } else {
                                            rgb(theme.muted)
                                        })
                                        .hover(|style| {
                                            style.bg(rgb(theme.element_hover)).cursor_pointer()
                                        })
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                if is_dir {
                                                    if this.expanded_dirs.contains(&click_path) {
                                                        this.expanded_dirs.remove(&click_path);
                                                    } else {
                                                        this.expanded_dirs
                                                            .insert(click_path.clone());
                                                    }
                                                    cx.notify();
                                                } else {
                                                    this.open_path_in_tab(
                                                        click_path.clone(),
                                                        None,
                                                        None,
                                                        window.window_handle(),
                                                        cx,
                                                    );
                                                }
                                            }),
                                        )
                                        .child(format!("{prefix}{name}"))
                                }),
                        ),
                    );
            }
            SidebarTab::Git => {
                let branch = self
                    .git_status
                    .as_ref()
                    .and_then(|s| s.branch.as_deref())
                    .unwrap_or("no repo");
                let entries = self
                    .git_status
                    .as_ref()
                    .map(|s| s.entries.clone())
                    .unwrap_or_default();
                let commit_focused = self.input_target == InputTarget::GitCommitMessage;
                let commit_display = if self.git_commit_message.is_empty() {
                    "Commit message (Enter to commit)...".to_string()
                } else {
                    self.git_commit_message.clone()
                };
                let diff_preview: Vec<String> = self
                    .git_diff_text
                    .lines()
                    .take(18)
                    .map(str::to_owned)
                    .collect();

                panel = panel.child(
                    div()
                        .flex_1()
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.0))
                                .child(
                                    div()
                                        .text_color(rgb(theme.accent))
                                        .child(format!("branch: {branch}")),
                                )
                                .child(toolbar_button(
                                    theme,
                                    "Refresh",
                                    cx.listener(|this, _, _, cx| {
                                        this.refresh_git_status(cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(6.0))
                                .rounded(px(4.0))
                                .bg(rgb(theme.bg))
                                .border_1()
                                .border_color(if commit_focused {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.border)
                                })
                                .text_size(px(12.0))
                                .text_color(if self.git_commit_message.is_empty() {
                                    rgb(theme.muted)
                                } else {
                                    rgb(theme.text)
                                })
                                .hover(|style| style.cursor_text())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        window.focus(&this.focus_handle);
                                        this.input_target = InputTarget::GitCommitMessage;
                                        cx.notify();
                                    }),
                                )
                                .child(commit_display),
                        )
                        .child(toolbar_button(
                            theme,
                            "Commit All",
                            cx.listener(|this, _, _, cx| {
                                this.commit_git_changes(cx);
                            }),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(entries.into_iter().take(25).map(|entry| {
                                    let click_rel = entry.path.clone();
                                    let is_selected =
                                        self.git_diff_path.as_deref() == Some(&entry.path);
                                    div()
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(3.0))
                                        .bg(if is_selected {
                                            rgb(theme.element)
                                        } else {
                                            rgb(theme.surface)
                                        })
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .hover(|style| {
                                            style.bg(rgb(theme.element_hover)).cursor_pointer()
                                        })
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.load_git_diff(click_rel.clone(), cx);
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_color(rgb(theme.accent))
                                                .child(entry.kind.badge()),
                                        )
                                        .child(div().text_color(rgb(theme.text)).child(entry.path))
                                })),
                        )
                        .children((!diff_preview.is_empty()).then(|| {
                            div()
                                .p(px(6.0))
                                .rounded(px(4.0))
                                .bg(rgb(theme.bg))
                                .border_1()
                                .border_color(rgb(theme.border))
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .children(diff_preview.into_iter().map(|line| {
                                    let color = if line.starts_with('+') && !line.starts_with("+++")
                                    {
                                        rgb(theme.syntax.string)
                                    } else if line.starts_with('-') && !line.starts_with("---") {
                                        rgb(0xf38ba8)
                                    } else if line.starts_with("@@") {
                                        rgb(theme.accent)
                                    } else {
                                        rgb(theme.muted)
                                    };
                                    div().text_size(px(11.0)).text_color(color).child(line)
                                }))
                        })),
                );
            }
        }

        panel
    }

    fn render_bottom_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.bottom_panel == BottomPanel::None {
            return None;
        }
        let theme = self.theme;
        let (errors, warnings) = self.diagnostic_counts();
        let problems_label = format!("Problems ({})", errors + warnings);

        let mut drawer = div()
            .h(px(BOTTOM_PANEL_HEIGHT))
            .w_full()
            .bg(rgb(theme.surface))
            .border_t_1()
            .border_color(rgb(theme.border))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(30.0))
                    .px(px(10.0))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(sidebar_tab_button(
                                theme,
                                "Terminal",
                                self.bottom_panel == BottomPanel::Terminal,
                                cx.listener(|this, _, window, cx| {
                                    if this.terminal.is_none() {
                                        if let Ok(term) = TerminalSession::spawn(
                                            this.project_root.as_deref(),
                                            14,
                                            100,
                                        ) {
                                            this.terminal = Some(term);
                                        }
                                    }
                                    window.focus(&this.focus_handle);
                                    this.bottom_panel = BottomPanel::Terminal;
                                    this.input_target = InputTarget::Terminal;
                                    cx.notify();
                                }),
                            ))
                            .child(sidebar_tab_button(
                                theme,
                                &problems_label,
                                self.bottom_panel == BottomPanel::Diagnostics,
                                cx.listener(|this, _, _, cx| {
                                    this.bottom_panel = BottomPanel::Diagnostics;
                                    this.input_target = InputTarget::Editor;
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(toolbar_button(
                        theme,
                        "Close",
                        cx.listener(|this, _, _, cx| {
                            this.bottom_panel = BottomPanel::None;
                            this.input_target = InputTarget::Editor;
                            cx.notify();
                        }),
                    )),
            );

        match self.bottom_panel {
            BottomPanel::Terminal => {
                let lines = self
                    .terminal
                    .as_ref()
                    .map(|t| t.visible_lines(11))
                    .unwrap_or_else(|| vec!["Terminal not started".to_string()]);
                let focused = self.input_target == InputTarget::Terminal;

                drawer = drawer.child(
                    div()
                        .flex_1()
                        .p(px(8.0))
                        .bg(rgb(theme.bg))
                        .border_1()
                        .border_color(if focused {
                            rgb(theme.accent)
                        } else {
                            rgb(theme.bg)
                        })
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .overflow_hidden()
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                window.focus(&this.focus_handle);
                                this.input_target = InputTarget::Terminal;
                                cx.notify();
                            }),
                        )
                        .children(lines.into_iter().map(|line| {
                            div().text_size(px(12.0)).text_color(rgb(theme.text)).child(
                                if line.is_empty() {
                                    " ".to_string()
                                } else {
                                    line
                                },
                            )
                        })),
                );
            }
            BottomPanel::Diagnostics => {
                let mut rows = Vec::new();
                for (path, diags) in &self.diagnostics {
                    for d in diags {
                        rows.push((path.clone(), d.clone()));
                    }
                }
                let root = self.project_root.clone();

                drawer = drawer.child(
                    div()
                        .flex_1()
                        .p(px(8.0))
                        .bg(rgb(theme.bg))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .overflow_hidden()
                        .children(if rows.is_empty() {
                            vec![
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme.muted))
                                    .child("No LSP diagnostics")
                                    .into_any_element(),
                            ]
                        } else {
                            rows.into_iter()
                                .take(10)
                                .map(|(path, diag)| {
                                    let rel = root
                                        .as_deref()
                                        .and_then(|r| path.strip_prefix(r).ok())
                                        .unwrap_or(&path)
                                        .display()
                                        .to_string();
                                    let badge = match diag.severity {
                                        Some(DiagnosticSeverity::ERROR) => "E",
                                        Some(DiagnosticSeverity::WARNING) => "W",
                                        _ => "I",
                                    };
                                    let line = diag.range.start.line as usize;
                                    let col = diag.range.start.character as usize;
                                    let click_path = path.clone();

                                    div()
                                        .px(px(6.0))
                                        .py(px(3.0))
                                        .rounded(px(3.0))
                                        .flex()
                                        .flex_row()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .hover(|style| {
                                            style.bg(rgb(theme.element_hover)).cursor_pointer()
                                        })
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_path_in_tab(
                                                    click_path.clone(),
                                                    Some(line),
                                                    Some(col),
                                                    window.window_handle(),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(
                                            div()
                                                .text_color(if badge == "E" {
                                                    rgb(0xf38ba8)
                                                } else {
                                                    rgb(0xf9e2af)
                                                })
                                                .child(badge),
                                        )
                                        .child(div().text_color(rgb(theme.accent)).child(format!(
                                            "{rel}:{}:{}",
                                            line + 1,
                                            col + 1
                                        )))
                                        .child(
                                            div().text_color(rgb(theme.text)).child(diag.message),
                                        )
                                        .into_any_element()
                                })
                                .collect()
                        }),
                );
            }
            BottomPanel::None => {}
        }

        Some(drawer)
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let active_idx = self.tabs.active_index();

        div()
            .h(px(34.0))
            .bg(rgb(theme.surface))
            .border_b_1()
            .border_color(rgb(theme.border))
            .flex()
            .flex_row()
            .items_center()
            .overflow_hidden()
            .children(self.tabs.tabs().iter().enumerate().map(|(idx, tab)| {
                let is_active = idx == active_idx;
                let dirty = if tab.buffer.is_dirty() { " ●" } else { "" };
                let title = format!("{}{dirty}", tab.title());

                div()
                    .h_full()
                    .px(px(10.0))
                    .border_r_1()
                    .border_color(rgb(theme.border))
                    .bg(if is_active {
                        rgb(theme.bg)
                    } else {
                        rgb(theme.surface)
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(if is_active {
                        rgb(theme.text)
                    } else {
                        rgb(theme.muted)
                    })
                    .hover(|style| style.bg(rgb(theme.element_hover)).cursor_pointer())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.tabs.select(idx);
                            this.input_target = InputTarget::Editor;
                            this.sync_window_title(window);
                            cx.notify();
                        }),
                    )
                    .child(title)
                    .child(
                        div()
                            .px(px(4.0))
                            .rounded(px(3.0))
                            .text_color(rgb(theme.muted))
                            .hover(|style| style.bg(rgb(theme.element)).text_color(rgb(theme.text)))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.tabs.close_tab(idx);
                                    this.sync_window_title(window);
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                    )
            }))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(13.0))
                    .text_color(rgb(theme.muted))
                    .hover(|style| style.text_color(rgb(theme.text)).cursor_pointer())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.new_file(&NewFile, window, cx);
                        }),
                    )
                    .child("+"),
            )
    }

    fn render_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = self.theme;
        match &self.overlay {
            OverlayMode::None => None,
            OverlayMode::CommandPalette { query, selected } => {
                let commands = filter_commands(query);
                let visible_cmds: Vec<_> = commands.into_iter().take(12).collect();
                let selected_idx = *selected;

                Some(
                    div()
                        .absolute()
                        .top(px(56.0))
                        .left(px(SIDEBAR_WIDTH / 2.0 + 120.0))
                        .w(px(560.0))
                        .bg(rgb(theme.surface))
                        .border_1()
                        .border_color(rgb(theme.accent))
                        .rounded(px(8.0))
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(5.0))
                                .bg(rgb(theme.bg))
                                .border_1()
                                .border_color(rgb(theme.border))
                                .text_size(px(13.0))
                                .text_color(if query.is_empty() {
                                    rgb(theme.muted)
                                } else {
                                    rgb(theme.text)
                                })
                                .child(if query.is_empty() {
                                    "Type a command (e.g. theme, search, git, terminal)..."
                                        .to_string()
                                } else {
                                    format!("> {query}")
                                }),
                        )
                        .children(visible_cmds.into_iter().enumerate().map(|(idx, cmd)| {
                            let is_selected = idx == selected_idx;
                            let cmd_id = cmd.id;
                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(4.0))
                                .bg(if is_selected {
                                    rgb(theme.element)
                                } else {
                                    rgb(theme.surface)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.0))
                                .text_color(if is_selected {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.text)
                                })
                                .hover(|style| style.bg(rgb(theme.element_hover)).cursor_pointer())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.execute_command_id(cmd_id, window, cx);
                                    }),
                                )
                                .child(cmd.title)
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(theme.muted))
                                        .child(cmd.shortcut),
                                )
                        })),
                )
            }
            OverlayMode::ProjectSearch {
                query,
                selected,
                searching,
                results,
            } => {
                let selected_idx = *selected;
                let root = self.project_root.clone();
                let header_hint = if *searching {
                    "Searching..."
                } else if query.is_empty() {
                    "Type to search across project files (ripgrep)"
                } else {
                    ""
                };
                let result_count = results.len();
                let visible_results: Vec<SearchMatch> = results.iter().take(12).cloned().collect();

                Some(
                    div()
                        .absolute()
                        .top(px(56.0))
                        .left(px(SIDEBAR_WIDTH / 2.0 + 80.0))
                        .w(px(640.0))
                        .bg(rgb(theme.surface))
                        .border_1()
                        .border_color(rgb(theme.accent))
                        .rounded(px(8.0))
                        .p(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(5.0))
                                .bg(rgb(theme.bg))
                                .border_1()
                                .border_color(rgb(theme.border))
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(13.0))
                                .child(
                                    div()
                                        .text_color(if query.is_empty() {
                                            rgb(theme.muted)
                                        } else {
                                            rgb(theme.text)
                                        })
                                        .child(if query.is_empty() {
                                            header_hint.to_string()
                                        } else {
                                            format!("Find: {query}")
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(theme.muted))
                                        .child(if *searching {
                                            "searching...".to_string()
                                        } else {
                                            format!("{result_count} matches")
                                        }),
                                ),
                        )
                        .children(visible_results.into_iter().enumerate().map(|(idx, m)| {
                            let is_selected = idx == selected_idx;
                            let display_path = root
                                .as_deref()
                                .and_then(|r| m.path.strip_prefix(r).ok())
                                .unwrap_or(&m.path)
                                .display()
                                .to_string();
                            let preview: String = m.line_text.trim().chars().take(72).collect();
                            let target = m.clone();

                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(4.0))
                                .bg(if is_selected {
                                    rgb(theme.element)
                                } else {
                                    rgb(theme.surface)
                                })
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .hover(|style| style.bg(rgb(theme.element_hover)).cursor_pointer())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.overlay = OverlayMode::None;
                                        this.open_path_in_tab(
                                            target.path.clone(),
                                            Some(target.line_number.saturating_sub(1) as usize),
                                            Some(target.column.saturating_sub(1)),
                                            window.window_handle(),
                                            cx,
                                        );
                                    }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(theme.accent))
                                        .child(format!("{display_path}:{}", m.line_number)),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(theme.text))
                                        .child(preview),
                                )
                        })),
                )
            }
            OverlayMode::Completion {
                items, selected, ..
            } => {
                let selected_idx = *selected;
                let visible_items: Vec<_> = items.iter().take(10).cloned().collect();

                Some(
                    div()
                        .absolute()
                        .top(px(110.0))
                        .left(px(SIDEBAR_WIDTH + 90.0))
                        .w(px(420.0))
                        .bg(rgb(theme.surface))
                        .border_1()
                        .border_color(rgb(theme.accent))
                        .rounded(px(6.0))
                        .p(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(visible_items.into_iter().enumerate().map(|(idx, item)| {
                            let is_selected = idx == selected_idx;
                            let insert_text = item.insert_text.clone();
                            div()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(if is_selected {
                                    rgb(theme.element)
                                } else {
                                    rgb(theme.surface)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.0))
                                .text_color(if is_selected {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.text)
                                })
                                .hover(|style| style.bg(rgb(theme.element_hover)).cursor_pointer())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.overlay = OverlayMode::None;
                                        this.apply_human_insert(&insert_text, window, cx);
                                    }),
                                )
                                .child(item.label)
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(theme.muted))
                                        .child(item.detail.unwrap_or_default()),
                                )
                        })),
                )
            }
            OverlayMode::RenameSymbol { new_name } => Some(
                div()
                    .absolute()
                    .top(px(80.0))
                    .left(px(SIDEBAR_WIDTH + 120.0))
                    .w(px(360.0))
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.accent))
                    .rounded(px(8.0))
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.muted))
                            .child("Rename symbol (Enter to apply, Esc to cancel)"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(4.0))
                            .bg(rgb(theme.bg))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .text_size(px(13.0))
                            .text_color(if new_name.is_empty() {
                                rgb(theme.muted)
                            } else {
                                rgb(theme.text)
                            })
                            .child(if new_name.is_empty() {
                                "New identifier name...".to_string()
                            } else {
                                new_name.clone()
                            }),
                    ),
            ),
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker {
                role_index,
                selected,
                api_key_input,
                api_key_provider,
                testing,
                status_note,
            } => {
                let active_role = ModelHubState::role_at(*role_index);
                let active_role_idx = *role_index;
                let rows = self.models.model_rows(active_role);
                let selected_idx = *selected;
                let highlighted_provider = rows
                    .get(selected_idx)
                    .map(|r| r.provider.clone())
                    .unwrap_or_else(|| "openai".to_string());
                let window_start = selected_idx.saturating_sub(5);
                let visible_rows: Vec<_> = rows
                    .iter()
                    .enumerate()
                    .skip(window_start)
                    .take(12)
                    .collect();
                let current_assignment = self
                    .models
                    .role_selection(active_role)
                    .map(|sel| format!("{}/{}", sel.provider, sel.model))
                    .unwrap_or_else(|| "unset".to_string());
                let refresh_provider = highlighted_provider.clone();
                let key_provider = highlighted_provider.clone();
                let is_testing = *testing;

                Some(
                    div()
                        .absolute()
                        .top(px(56.0))
                        .left(px(SIDEBAR_WIDTH / 2.0 + 60.0))
                        .w(px(680.0))
                        .bg(rgb(theme.surface))
                        .border_1()
                        .border_color(rgb(theme.accent))
                        .rounded(px(8.0))
                        .p(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(rgb(theme.text))
                                        .child(format!(
                                            "Models · {} = {} (Tab switches role)",
                                            active_role.as_str(),
                                            current_assignment
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(toolbar_button(
                                            theme,
                                            if is_testing {
                                                "Testing..."
                                            } else {
                                                "Test & Refresh"
                                            },
                                            cx.listener(move |this, _, _, cx| {
                                                this.trigger_provider_refresh(
                                                    refresh_provider.clone(),
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(toolbar_button(
                                            theme,
                                            "Set API Key",
                                            cx.listener(move |this, _, _, cx| {
                                                if let OverlayMode::ModelPicker {
                                                    api_key_input,
                                                    api_key_provider,
                                                    status_note,
                                                    ..
                                                } = &mut this.overlay
                                                {
                                                    *api_key_input = Some(String::new());
                                                    *api_key_provider = Some(key_provider.clone());
                                                    *status_note = Some(format!(
                                                        "Type key for {key_provider} & press Enter (empty clears)"
                                                    ));
                                                }
                                                cx.notify();
                                            }),
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .children(ModelRole::all().iter().enumerate().map(|(idx, role)| {
                                    let is_role = idx == active_role_idx;
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .bg(if is_role {
                                            rgb(theme.accent)
                                        } else {
                                            rgb(theme.element)
                                        })
                                        .text_size(px(11.0))
                                        .text_color(if is_role {
                                            rgb(theme.bg)
                                        } else {
                                            rgb(theme.text)
                                        })
                                        .hover(|s| s.cursor_pointer())
                                        .on_mouse_up(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                if let OverlayMode::ModelPicker {
                                                    role_index,
                                                    selected,
                                                    ..
                                                } = &mut this.overlay
                                                {
                                                    *role_index = idx;
                                                    *selected = 0;
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(role.as_str())
                                })),
                        )
                        .children(api_key_input.as_ref().map(|buf| {
                            let target_name = api_key_provider.as_deref().unwrap_or("provider");
                            let masked = "*".repeat(buf.chars().count());
                            div()
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(5.0))
                                .bg(rgb(theme.bg))
                                .border_1()
                                .border_color(rgb(theme.accent))
                                .text_size(px(12.0))
                                .text_color(rgb(theme.text))
                                .child(if masked.is_empty() {
                                    format!(
                                        "Keychain key for {target_name}: (type/paste secret, Enter saves)"
                                    )
                                } else {
                                    format!("Keychain key for {target_name}: {masked}")
                                })
                        }))
                        .children(status_note.as_ref().map(|note| {
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(theme.muted))
                                .child(note.clone())
                        }))
                        .children(visible_rows.into_iter().map(|(idx, row)| {
                            let is_selected = idx == selected_idx;
                            let provider = row.provider.clone();
                            let model = row.id.clone();
                            let caps = match (row.supports_tools, row.supports_reasoning) {
                                (true, true) => "tools · reasoning",
                                (true, false) => "tools",
                                (false, true) => "reasoning",
                                (false, false) => "chat",
                            };
                            let ctx_label = row
                                .context_window
                                .map(|c| format!("{}k", c / 1000))
                                .unwrap_or_else(|| "-".to_string());
                            div()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(4.0))
                                .bg(if is_selected {
                                    rgb(theme.element)
                                } else {
                                    rgb(theme.surface)
                                })
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .text_size(px(12.0))
                                .text_color(if row.is_active_for_role {
                                    rgb(theme.accent)
                                } else {
                                    rgb(theme.text)
                                })
                                .hover(|s| s.bg(rgb(theme.element_hover)).cursor_pointer())
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.apply_model_selection(
                                            active_role_idx,
                                            &provider,
                                            &model,
                                            false,
                                            cx,
                                        );
                                    }),
                                )
                                .child(format!(
                                    "{}[{}] {} ({})",
                                    if row.is_active_for_role { "✓ " } else { "" },
                                    row.provider,
                                    row.display_name,
                                    row.id
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(rgb(theme.muted))
                                        .child(format!(
                                            "{ctx_label} · {caps} · {}",
                                            row.credential_badge
                                        )),
                                )
                        })),
                )
            }
            OverlayMode::Settings(state) => {
                Some(div().child(self.render_settings_overlay(state, cx)))
            }
        }
    }
}

fn lsp_pos_to_char(buffer: &Buffer, line: u32, utf16_col: u32) -> usize {
    let line_idx = line as usize;
    let line_text = buffer.line_trimmed(line_idx).unwrap_or_default();
    let char_col = EditorView::char_offset_from_utf16_in_line(&line_text, utf16_col as usize);
    buffer.line_col_to_char(line_idx, char_col)
}

fn char_col_to_lsp_utf16(buffer: &Buffer, line_idx: usize, char_col: usize) -> u32 {
    let line_text = buffer.line_trimmed(line_idx).unwrap_or_default();
    EditorView::char_offset_to_utf16_in_text(&line_text, char_col) as u32
}

fn collect_visible_tree_rows(
    nodes: &[FileTreeNode],
    expanded: &HashSet<PathBuf>,
    depth: usize,
    out: &mut Vec<(usize, bool, bool, String, PathBuf)>,
    limit: usize,
) {
    for node in nodes {
        if out.len() >= limit {
            return;
        }
        let is_expanded = node.is_dir && expanded.contains(&node.path);
        out.push((
            depth,
            node.is_dir,
            is_expanded,
            node.name.clone(),
            node.path.clone(),
        ));
        if is_expanded {
            collect_visible_tree_rows(&node.children, expanded, depth + 1, out, limit);
        }
    }
}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.active_buffer().text();
        let start_char = Self::char_offset_from_utf16_in_text(&text, range_utf16.start);
        let end_char = Self::char_offset_from_utf16_in_text(&text, range_utf16.end);
        let clamped_start = start_char.min(end_char);
        let clamped_end = start_char.max(end_char);

        actual_range.replace(
            Self::char_offset_to_utf16_in_text(&text, clamped_start)
                ..Self::char_offset_to_utf16_in_text(&text, clamped_end),
        );
        Some(
            text.chars()
                .skip(clamped_start)
                .take(clamped_end - clamped_start)
                .collect(),
        )
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = self.active_buffer().text();
        let primary = self.active_buffer().selections().primary();
        let start = Self::char_offset_to_utf16_in_text(&text, primary.start());
        let end = Self::char_offset_to_utf16_in_text(&text, primary.end());
        Some(UTF16Selection {
            range: start..end,
            reversed: primary.head < primary.anchor,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let marked = self.marked_range.as_ref()?;
        let text = self.active_buffer().text();
        Some(
            Self::char_offset_to_utf16_in_text(&text, marked.start)
                ..Self::char_offset_to_utf16_in_text(&text, marked.end),
        )
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let normalized = new_text.replace("\r\n", "\n");
        match &mut self.overlay {
            OverlayMode::CommandPalette { query, selected } => {
                query.push_str(&normalized);
                *selected = 0;
                cx.notify();
                return;
            }
            OverlayMode::ProjectSearch { query, .. } => {
                let mut next = query.clone();
                next.push_str(&normalized);
                self.trigger_project_search(next, cx);
                return;
            }
            OverlayMode::RenameSymbol { new_name } => {
                new_name.push_str(&normalized);
                cx.notify();
                return;
            }
            OverlayMode::Completion { .. } => {
                self.overlay = OverlayMode::None;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker {
                api_key_input: Some(buf),
                ..
            } => {
                buf.push_str(&normalized);
                cx.notify();
                return;
            }
            #[cfg(feature = "standard")]
            OverlayMode::ModelPicker { .. } => return,
            OverlayMode::Settings(state) => {
                if state.push_text(&normalized) {
                    cx.notify();
                }
                return;
            }
            OverlayMode::None => {}
        }

        match self.input_target {
            InputTarget::Terminal => {
                if let Some(term) = &mut self.terminal {
                    let _ = term.write_input(&normalized);
                }
                return;
            }
            InputTarget::GitCommitMessage => {
                self.git_commit_message.push_str(&normalized);
                cx.notify();
                return;
            }
            InputTarget::Editor => {}
        }

        if range_utf16.is_none() && self.marked_range.is_none() {
            self.apply_human_insert(&normalized, window, cx);
            return;
        }

        let range_chars = self.resolve_input_range_chars(range_utf16);
        let new_chars = normalized.chars().count();
        let next_cursor = range_chars.start + new_chars;
        let _ = self.active_buffer_mut().apply_edit(
            EditRequest::new(
                Actor::Human,
                vec![TextEdit::replace(range_chars, normalized)],
            )
            .with_next_selections(SelectionSet::single(next_cursor)),
        );
        self.marked_range = None;
        self.ensure_primary_cursor_visible();
        self.notify_active_lsp_change();
        self.sync_window_title(window);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.overlay, OverlayMode::None) || self.input_target != InputTarget::Editor {
            return;
        }
        let normalized = new_text.replace("\r\n", "\n");
        let range_chars = self.resolve_input_range_chars(range_utf16);

        let new_chars = normalized.chars().count();
        let next_selection = if let Some(sel_utf16) = new_selected_range_utf16 {
            let rel_start = Self::char_offset_from_utf16_in_line(&normalized, sel_utf16.start);
            let rel_end = Self::char_offset_from_utf16_in_line(&normalized, sel_utf16.end);
            Selection::new(range_chars.start + rel_start, range_chars.start + rel_end)
        } else {
            Selection::cursor(range_chars.start + new_chars)
        };

        let marked =
            (!normalized.is_empty()).then_some(range_chars.start..(range_chars.start + new_chars));
        let _ = self.active_buffer_mut().apply_edit(
            EditRequest::new(
                Actor::Human,
                vec![TextEdit::replace(range_chars, normalized)],
            )
            .with_next_selections(SelectionSet::from_selection(next_selection)),
        );
        self.marked_range = marked;
        self.ensure_primary_cursor_visible();
        self.notify_active_lsp_change();
        self.sync_window_title(window);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line_height_f = self.settings.line_height;
        let tab = self.tabs.active();
        let text = tab.buffer.text();
        let start_char = Self::char_offset_from_utf16_in_text(&text, range_utf16.start);
        let (line_idx, col) = tab.buffer.line_col(start_char);
        let line_text = tab.buffer.line_trimmed(line_idx).unwrap_or_default();
        let byte_col: usize = line_text.chars().take(col).map(char::len_utf8).sum();
        let (_, shaped) = self.line_layouts.iter().find(|(idx, _)| *idx == line_idx)?;
        let row = line_idx.checked_sub(tab.scroll_top_line)?;
        let y = bounds.top() + px(row as f32 * line_height_f);
        let x = bounds.left() + shaped.x_for_index(byte_col);
        Some(Bounds::new(point(x, y), size(px(2.0), px(line_height_f))))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let char_idx = self.char_index_for_mouse_position(point);
        let text = self.active_buffer().text();
        Some(Self::char_offset_to_utf16_in_text(&text, char_idx))
    }
}

struct EditorElement {
    editor: Entity<EditorView>,
}

struct EditorPrepaintState {
    visible_lines: usize,
    gutter_width: f32,
    line_height_f: f32,
    theme: Theme,
    lines: Vec<(usize, Option<ShapedLine>, ShapedLine)>,
    selection_quads: Vec<PaintQuad>,
    cursor_quads: Vec<PaintQuad>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let editor = self.editor.read(cx);
        let theme = editor.theme;
        let line_height_f = editor.settings.line_height;
        let font_size = px(editor.settings.font_size);
        let show_gutter = editor.settings.show_line_numbers;
        let gutter_width = if show_gutter { GUTTER_WIDTH } else { 0.0 };
        let line_height = px(line_height_f);
        let style = window.text_style();
        let font = style.font();

        let tab = editor.tabs.active();
        let active_diags = tab
            .buffer
            .path()
            .and_then(|p| editor.diagnostics.get(p))
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let content_top = bounds.top() + px(EDITOR_PADDING_Y);
        let content_left = bounds.left() + px(gutter_width + EDITOR_PADDING_X);
        let content_height =
            (bounds.bottom() - content_top - px(EDITOR_PADDING_Y)).max(line_height);
        let visible_lines = ((content_height / line_height).floor() as usize).max(1);

        let total_lines = tab.buffer.len_lines();
        let start_line = tab.scroll_top_line.min(total_lines.saturating_sub(1));
        let end_line = (start_line + visible_lines + 1).min(total_lines);

        let selections = tab.buffer.selections().all().to_vec();
        let primary_index = tab.buffer.selections().primary_index();
        let primary_line = tab
            .buffer
            .line_col(tab.buffer.selections().primary().head)
            .0;

        let mut lines = Vec::with_capacity(end_line.saturating_sub(start_line));
        let mut selection_quads = Vec::new();
        let mut cursor_quads = Vec::new();

        for line_idx in start_line..end_line {
            let line_text = tab.buffer.line_trimmed(line_idx).unwrap_or_default();
            let line_char_start = tab.buffer.line_col_to_char(line_idx, 0);
            let line_char_len = line_text.chars().count();
            let line_char_end = line_char_start + line_char_len;
            let row = line_idx - start_line;
            let row_y = content_top + px(row as f32 * line_height_f);

            if line_idx == primary_line {
                selection_quads.push(fill(
                    Bounds::new(
                        point(bounds.left() + px(gutter_width), row_y),
                        size(
                            (bounds.right() - bounds.left() - px(gutter_width)).max(px(0.0)),
                            line_height,
                        ),
                    ),
                    gpui::rgba(theme.active_line),
                ));
            }

            let line_diag_severity = active_diags
                .iter()
                .filter(|d| {
                    let s = d.range.start.line as usize;
                    let e = d.range.end.line as usize;
                    line_idx >= s && line_idx <= e
                })
                .map(|d| d.severity)
                .next();

            if show_gutter && let Some(sev) = line_diag_severity {
                let marker_color = if sev == Some(DiagnosticSeverity::ERROR) {
                    rgb(0xf38ba8)
                } else {
                    rgb(0xf9e2af)
                };
                selection_quads.push(fill(
                    Bounds::new(
                        point(bounds.left() + px(2.0), row_y + px(3.0)),
                        size(px(3.0), line_height - px(6.0)),
                    ),
                    marker_color,
                ));
            }

            let shaped_gutter = if show_gutter {
                let gutter_text: SharedString = format!("{:>4}", line_idx + 1).into();
                let gutter_color = if line_idx == primary_line {
                    rgb(theme.text)
                } else {
                    rgb(theme.muted)
                };
                let gutter_run = TextRun {
                    len: gutter_text.len(),
                    font: font.clone(),
                    color: gutter_color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                Some(
                    window
                        .text_system()
                        .shape_line(gutter_text, font_size, &[gutter_run], None),
                )
            } else {
                None
            };

            let display_text: SharedString = if line_text.is_empty() {
                " ".into()
            } else {
                line_text.clone().into()
            };
            let byte_range = tab.buffer.line_byte_range(line_idx).unwrap_or(0..0);
            let underline_marked = editor
                .marked_range
                .as_ref()
                .is_some_and(|mr| mr.start < line_char_end && mr.end > line_char_start);
            let runs =
                build_line_text_runs(byte_range, &tab.highlights, &theme, &font, underline_marked);
            let shaped_line = window
                .text_system()
                .shape_line(display_text, font_size, &runs, None);

            let char_to_byte = |char_col: usize| -> usize {
                line_text.chars().take(char_col).map(char::len_utf8).sum()
            };

            for (sel_idx, sel) in selections.iter().enumerate() {
                if !sel.is_collapsed()
                    && sel.end() > line_char_start
                    && sel.start() <= line_char_end
                {
                    let sel_start_col = sel
                        .start()
                        .saturating_sub(line_char_start)
                        .min(line_char_len);
                    let sel_end_col = sel.end().saturating_sub(line_char_start).min(line_char_len);
                    let x0 = content_left + shaped_line.x_for_index(char_to_byte(sel_start_col));
                    let mut x1 = content_left + shaped_line.x_for_index(char_to_byte(sel_end_col));
                    if sel.end() > line_char_end {
                        x1 += px(8.0);
                    }
                    if x1 > x0 {
                        selection_quads.push(fill(
                            Bounds::from_corners(point(x0, row_y), point(x1, row_y + line_height)),
                            gpui::rgba(theme.selection),
                        ));
                    }
                }

                let (cursor_line, cursor_col) = tab.buffer.line_col(sel.head);
                if cursor_line == line_idx {
                    let cx_pos = content_left + shaped_line.x_for_index(char_to_byte(cursor_col));
                    let cursor_color = if sel_idx == primary_index {
                        rgb(theme.accent)
                    } else {
                        rgb(theme.secondary_cursor)
                    };
                    cursor_quads.push(fill(
                        Bounds::new(
                            point(cx_pos, row_y + px(2.0)),
                            size(px(2.0), line_height - px(4.0)),
                        ),
                        cursor_color,
                    ));
                }
            }

            lines.push((line_idx, shaped_gutter, shaped_line));
        }

        EditorPrepaintState {
            visible_lines,
            gutter_width,
            line_height_f,
            theme,
            lines,
            selection_quads,
            cursor_quads,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let theme = prepaint.theme;
        let gutter_width = prepaint.gutter_width;
        let line_height_f = prepaint.line_height_f;
        let content_bounds = Bounds::from_corners(
            point(
                bounds.left() + px(gutter_width + EDITOR_PADDING_X),
                bounds.top() + px(EDITOR_PADDING_Y),
            ),
            bounds.bottom_right(),
        );

        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(content_bounds, self.editor.clone()),
            cx,
        );

        if gutter_width > 0.0 {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin,
                    size(
                        px(gutter_width),
                        (bounds.bottom() - bounds.top()).max(px(0.0)),
                    ),
                ),
                rgb(theme.surface),
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left() + px(gutter_width), bounds.top()),
                    size(px(1.0), (bounds.bottom() - bounds.top()).max(px(0.0))),
                ),
                rgb(theme.border),
            ));
        }

        for quad in prepaint.selection_quads.drain(..) {
            window.paint_quad(quad);
        }

        let line_height = px(line_height_f);
        let content_top = bounds.top() + px(EDITOR_PADDING_Y);
        let content_left = bounds.left() + px(gutter_width + EDITOR_PADDING_X);
        let gutter_left = bounds.left() + px(8.0);
        let start_line = self.editor.read(cx).tabs.active().scroll_top_line;

        let mut cached_layouts = Vec::with_capacity(prepaint.lines.len());
        for (line_idx, shaped_gutter, shaped_line) in prepaint.lines.drain(..) {
            let row = line_idx.saturating_sub(start_line);
            let row_y = content_top + px(row as f32 * line_height_f);
            if let Some(gutter) = shaped_gutter {
                let _ = gutter.paint(point(gutter_left, row_y), line_height, window, cx);
            }
            let _ = shaped_line.paint(point(content_left, row_y), line_height, window, cx);
            cached_layouts.push((line_idx, shaped_line));
        }

        if focus_handle.is_focused(window)
            && matches!(self.editor.read(cx).overlay, OverlayMode::None)
            && self.editor.read(cx).input_target == InputTarget::Editor
        {
            for cursor in prepaint.cursor_quads.drain(..) {
                window.paint_quad(cursor);
            }
        }

        let visible_lines = prepaint.visible_lines;
        self.editor.update(cx, |editor, _| {
            editor.visible_lines = visible_lines;
            editor.line_layouts = cached_layouts;
            editor.content_bounds = Some(content_bounds);
        });
    }
}

impl Render for EditorView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_active_highlights();

        let theme = self.theme;
        let active_tab = self.tabs.active();
        let primary = active_tab.buffer.selections().primary();
        let (line, col) = active_tab.buffer.line_col(primary.head);
        let cursor_count = active_tab.buffer.selections().len();
        let rev = active_tab.buffer.revision().0;
        let lang_label = active_tab.language.map_or("plain", |l| l.name());
        let (errors, warnings) = self.diagnostic_counts();

        let mut root = div()
            .key_context("Editor")
            .track_focus(&self.focus_handle(cx))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.bg))
            .text_color(rgb(theme.text))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::open_folder))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::save_file_as))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_git_panel))
            .on_action(cx.listener(Self::toggle_terminal))
            .on_action(cx.listener(Self::toggle_diagnostics))
            .on_action(cx.listener(Self::trigger_completion))
            .on_action(cx.listener(Self::goto_definition))
            .on_action(cx.listener(Self::open_rename_symbol))
            .on_action(cx.listener(Self::open_command_palette))
            .on_action(cx.listener(Self::open_project_search))
            .on_action(cx.listener(Self::open_settings))
            .on_action(cx.listener(Self::theme_dark))
            .on_action(cx.listener(Self::theme_light))
            .on_action(cx.listener(Self::theme_nord))
            .on_action(cx.listener(Self::add_cursor_above))
            .on_action(cx.listener(Self::add_cursor_below))
            .on_action(cx.listener(Self::clear_secondary_cursors));

        #[cfg(feature = "standard")]
        {
            root = root.on_action(cx.listener(Self::open_model_picker));
        }

        let right_toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(toolbar_button(
                theme,
                "Open",
                cx.listener(|this, _, window, cx| {
                    this.open_file(&OpenFile, window, cx);
                }),
            ))
            .child(toolbar_button(
                theme,
                "Save",
                cx.listener(|this, _, window, cx| {
                    this.save_file(&SaveFile, window, cx);
                }),
            ))
            .child(toolbar_button(
                theme,
                "Search",
                cx.listener(|this, _, window, cx| {
                    this.open_project_search(&ProjectSearch, window, cx);
                }),
            ))
            .child(toolbar_button(
                theme,
                "Terminal",
                cx.listener(|this, _, window, cx| {
                    this.toggle_terminal(&ToggleTerminal, window, cx);
                }),
            ))
            .child(toolbar_button(
                theme,
                "Palette",
                cx.listener(|this, _, window, cx| {
                    this.open_command_palette(&CommandPalette, window, cx);
                }),
            ))
            .child(toolbar_button(
                theme,
                "Settings",
                cx.listener(|this, _, window, cx| {
                    this.open_settings(&OpenSettings, window, cx);
                }),
            ));

        #[cfg(feature = "standard")]
        let right_toolbar = right_toolbar.child(toolbar_button(
            theme,
            "Models",
            cx.listener(|this, _, window, cx| {
                this.open_model_picker(&ModelPicker, window, cx);
            }),
        ));

        let status_right = div().flex().flex_row().items_center().gap(px(14.0));

        #[cfg(feature = "standard")]
        let status_right = {
            let model_label = self.models.status_bar_label();
            status_right.child(
                div()
                    .hover(|style| style.text_color(rgb(theme.accent)).cursor_pointer())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.open_model_picker(&ModelPicker, window, cx);
                        }),
                    )
                    .child(model_label),
            )
        };

        let status_right = status_right
            .child(
                div()
                    .hover(|style| style.text_color(rgb(theme.text)).cursor_pointer())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.toggle_diagnostics(&ToggleDiagnostics, window, cx);
                        }),
                    )
                    .child(format!("E:{errors} W:{warnings}")),
            )
            .child(theme.name)
            .child(lang_label)
            .child(if cursor_count > 1 {
                format!("{cursor_count} cursors")
            } else {
                "1 cursor".to_string()
            })
            .child(format!("Ln {}, Col {}", line + 1, col + 1))
            .child(format!("rev {rev}"))
            .child("UTF-8");

        root = root
            .child(
                div()
                    .h(px(38.0))
                    .px(px(12.0))
                    .bg(rgb(theme.surface))
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(rgb(theme.element))
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme.accent))
                                    .child(format!("OpenIDE · {}", self.edition_label)),
                            )
                            .child(toolbar_button(
                                theme,
                                "Files",
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_sidebar(&ToggleSidebar, window, cx);
                                }),
                            ))
                            .child(toolbar_button(
                                theme,
                                "Git",
                                cx.listener(|this, _, window, cx| {
                                    this.toggle_git_panel(&ToggleGitPanel, window, cx);
                                }),
                            )),
                    )
                    .child(right_toolbar),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .w_full()
                    .overflow_hidden()
                    .children(self.sidebar_visible.then(|| self.render_sidebar(cx)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .h_full()
                            .overflow_hidden()
                            .child(self.render_tab_bar(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .w_full()
                                    .cursor(CursorStyle::IBeam)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::on_mouse_down),
                                    )
                                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                                    .on_mouse_up_out(
                                        MouseButton::Left,
                                        cx.listener(Self::on_mouse_up),
                                    )
                                    .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
                                    .child(EditorElement {
                                        editor: cx.entity(),
                                    }),
                            )
                            .children(self.render_bottom_panel(cx)),
                    ),
            )
            .child(
                div()
                    .h(px(26.0))
                    .px(px(12.0))
                    .bg(rgb(theme.surface))
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.muted))
                    .child(self.status_message.clone())
                    .child(status_right),
            );

        if let Some(overlay) = self.render_overlay(cx) {
            root = root.child(overlay);
        }

        root
    }
}

fn toolbar_button(
    theme: Theme,
    label: &'static str,
    on_click: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .bg(rgb(theme.element))
        .text_size(px(12.0))
        .text_color(rgb(theme.text))
        .hover(move |style| style.bg(rgb(theme.element_hover)).cursor_pointer())
        .on_mouse_up(MouseButton::Left, on_click)
        .child(label)
}

fn sidebar_tab_button(
    theme: Theme,
    label: &str,
    active: bool,
    on_click: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(if active {
            rgb(theme.element)
        } else {
            rgb(theme.surface)
        })
        .text_size(px(11.0))
        .text_color(if active {
            rgb(theme.accent)
        } else {
            rgb(theme.muted)
        })
        .hover(move |style| style.bg(rgb(theme.element_hover)).cursor_pointer())
        .on_mouse_up(MouseButton::Left, on_click)
        .child(label.to_string())
}

#[cfg(test)]
mod tests {
    use openide_core::{Buffer, BufferId};

    use super::{EditorView, char_col_to_lsp_utf16, lsp_pos_to_char};

    #[test]
    fn utf16_and_char_offset_conversions_handle_surrogate_pairs() {
        let text = "a🦀b";
        assert_eq!(EditorView::char_offset_to_utf16_in_text(text, 0), 0);
        assert_eq!(EditorView::char_offset_to_utf16_in_text(text, 1), 1);
        assert_eq!(EditorView::char_offset_to_utf16_in_text(text, 2), 3);
        assert_eq!(EditorView::char_offset_to_utf16_in_text(text, 3), 4);

        assert_eq!(EditorView::char_offset_from_utf16_in_text(text, 0), 0);
        assert_eq!(EditorView::char_offset_from_utf16_in_text(text, 1), 1);
        assert_eq!(EditorView::char_offset_from_utf16_in_text(text, 3), 2);
        assert_eq!(EditorView::char_offset_from_utf16_in_text(text, 4), 3);
    }

    #[test]
    fn lsp_utf16_positions_roundtrip_with_buffer_char_offsets() {
        let buf = Buffer::from_text(BufferId(1), None, "let a = 1;\nlet 🦀 = 2;");
        assert_eq!(lsp_pos_to_char(&buf, 1, 6), 16);
        assert_eq!(char_col_to_lsp_utf16(&buf, 1, 5), 6);
    }
}
