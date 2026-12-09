//! Desktop binary entrypoint for OpenIDE.

use std::path::PathBuf;

use openide_ui::UiError;

fn main() -> Result<(), UiError> {
    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);
    openide_ui::launch_editor(initial_file)
}
