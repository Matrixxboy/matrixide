//! Desktop UI frontend for OpenIDE powered by GPUI.

pub mod editor;
pub mod lsp_bridge;
#[cfg(feature = "standard")]
pub mod models_panel;
pub mod overlay;
pub mod settings_panel;
mod settings_view;
pub mod tabs;
pub mod terminal;
pub mod theme;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui::{
    App, AppContext, Application, Bounds, Focusable, WindowBounds, WindowOptions, px, size,
};
pub use openide_core::Edition;
use openide_core::Settings;
use thiserror::Error;

use crate::editor::{EditorView, Quit, bind_editor_keys};

/// Errors produced while launching or initializing the GPUI frontend.
#[derive(Debug, Error)]
pub enum UiError {
    /// Failed to load an initial file passed on startup.
    #[error("failed to load initial file: {0}")]
    InitialFile(#[from] openide_fs::FsError),
    /// Failed to load user or project settings.
    #[error("failed to load settings: {0}")]
    Settings(#[from] openide_core::CoreError),
    /// GPUI failed to open the main application window.
    #[error("failed to open application window: {0}")]
    WindowOpen(String),
    /// Integrated terminal PTY setup or I/O failed.
    #[error("terminal error: {0}")]
    Terminal(String),
}

/// Returns the active OpenIDE edition compiled into the UI crate.
#[must_use]
pub const fn active_edition() -> Edition {
    Edition::from_flags(cfg!(feature = "standard"), cfg!(feature = "full"))
}

/// Returns the crate names linked into the current edition.
#[must_use]
pub fn linked_subsystems() -> Vec<&'static str> {
    [
        Some(openide_fs::crate_name()),
        Some(openide_lang::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_providers::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_agent::crate_name()),
        #[cfg(feature = "standard")]
        Some(openide_mcp::crate_name()),
        #[cfg(feature = "full")]
        Some(openide_ext_host::crate_name()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Launches the GPUI desktop window, optionally opening a file or project directory.
pub fn launch_editor(initial_target: Option<PathBuf>) -> Result<(), UiError> {
    let (project_root, initial_file, initial_text, status_message) = match initial_target {
        Some(path) if path.is_dir() => (
            Some(path.clone()),
            None,
            String::new(),
            format!("Opened folder {}", path.display()),
        ),
        Some(path) => {
            let text = openide_fs::read_text_file(&path)?.replace("\r\n", "\n");
            let root = path.parent().map(Path::to_path_buf);
            let msg = format!("Opened {}", path.display());
            (root, Some(path), text, msg)
        }
        None => (
            std::env::current_dir().ok(),
            None,
            String::new(),
            "Ready — Ctrl/Cmd+Shift+P palette, Ctrl/Cmd+Shift+F project search".to_string(),
        ),
    };

    let settings = Settings::load(project_root.as_deref())?;
    let edition_label = active_edition().as_str();
    let open_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let open_error_cb = Arc::clone(&open_error);

    Application::new().run(move |cx: &mut App| {
        bind_editor_keys(cx, &settings.keybindings);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let bounds = Bounds::centered(None, size(px(1240.0), px(820.0)), cx);
        let initial_title = initial_file
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(|name| format!("OpenIDE ({edition_label}) — {name}"))
            .unwrap_or_else(|| format!("OpenIDE ({edition_label}) — [untitled]"));

        let window = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some(initial_title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    EditorView::new(
                        cx,
                        edition_label,
                        settings,
                        project_root,
                        initial_file,
                        initial_text,
                        status_message,
                    )
                })
            },
        );

        match window {
            Ok(window) => {
                let _ = window.update(cx, |view, window, cx| {
                    window.focus(&view.focus_handle(cx));
                    cx.activate(true);
                });
            }
            Err(err) => {
                if let Ok(mut guard) = open_error_cb.lock() {
                    *guard = Some(err.to_string());
                }
                cx.quit();
            }
        }
    });

    if let Ok(mut guard) = open_error.lock()
        && let Some(err) = guard.take()
    {
        return Err(UiError::WindowOpen(err));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{active_edition, linked_subsystems};

    #[test]
    fn edition_matches_enabled_subsystems() {
        assert_eq!(linked_subsystems(), active_edition().expected_subsystems());
    }
}
