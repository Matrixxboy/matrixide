//! Headless filesystem, file watching, tree walking, and project search services for OpenIDE.

pub mod catalog;
pub mod git;
pub mod search;
pub mod tree;
pub mod watcher;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use thiserror::Error;

pub use catalog::{
    CatalogEntryFile, CatalogScope, list_agent_files, list_skill_files, remove_catalog_file,
    write_agent_file, write_skill_file,
};

pub use git::{
    GitChangeKind, GitFileStatus, GitStatusSummary, git_commit, git_diff_file, git_status,
};
pub use search::{SearchMatch, SearchOptions, search_project};
pub use tree::{FileTreeNode, build_file_tree, list_project_files};
pub use watcher::{ProjectWatcher, WatchEvent};

/// Errors produced by filesystem, search, git, and watcher operations.
#[derive(Debug, Error)]
pub enum FsError {
    /// Underlying I/O error with the target path.
    #[error("filesystem I/O error for `{path}`: {source}")]
    Io {
        /// Path that caused the failure.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
    /// Invalid search query or ripgrep execution error.
    #[error("project search error: {0}")]
    Search(String),
    /// Filesystem watcher initialization or watch error.
    #[error("file watcher error: {0}")]
    Watch(String),
    /// Git repository discovery, status, diff, or commit error.
    #[error("git error: {0}")]
    Git(String),
}

/// Returns the crate identifier for diagnostics and health checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "openide-fs"
}

/// Reads a UTF-8 text file into a [`String`].
pub fn read_text_file(path: &Path) -> Result<String, FsError> {
    fs::read_to_string(path).map_err(|source| FsError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Writes `contents` to `path` via a sibling temporary file so partial writes do not corrupt the target.
pub fn write_text_file(path: &Path, contents: &str) -> Result<(), FsError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| FsError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }

    let tmp_path = temp_sibling_path(path);
    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(source) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(FsError::Io {
            path: tmp_path,
            source,
        });
    }

    fs::rename(&tmp_path, path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        FsError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("buffer");
    let pid = std::process::id();
    path.with_file_name(format!(".{file_name}.openide-tmp-{pid}"))
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{crate_name, read_text_file, write_text_file};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide-fs-test-{label}-{nanos}"))
    }

    #[test]
    fn reports_crate_name() {
        assert_eq!(crate_name(), "openide-fs");
    }

    #[test]
    fn writes_and_reads_utf8_file_roundtrip() {
        let dir = unique_temp_dir("roundtrip");
        let file = dir.join("nested").join("hello.txt");

        write_text_file(&file, "hello\nworld\n").unwrap();
        assert_eq!(read_text_file(&file).unwrap(), "hello\nworld\n");

        write_text_file(&file, "updated").unwrap();
        assert_eq!(read_text_file(&file).unwrap(), "updated");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
