//! Gitignore-aware project file tree and flat file listing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

use crate::FsError;

/// A node in the workspace file tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTreeNode {
    /// Display file or directory name.
    pub name: String,
    /// Full path on disk.
    pub path: PathBuf,
    /// Whether this node is a directory.
    pub is_dir: bool,
    /// Sorted child nodes (directories first, then files).
    pub children: Vec<FileTreeNode>,
}

#[derive(Default)]
struct DirBuilder {
    children: BTreeMap<String, EntryBuilder>,
}

enum EntryBuilder {
    Dir { path: PathBuf, builder: DirBuilder },
    File { path: PathBuf },
}

/// Builds a gitignore-aware recursive file tree rooted at `root`, capped at `max_entries`.
pub fn build_file_tree(root: &Path, max_entries: usize) -> Result<Vec<FileTreeNode>, FsError> {
    if !root.exists() {
        return Err(FsError::Io {
            path: root.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "directory does not exist"),
        });
    }

    let mut tree_builder = DirBuilder::default();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    let mut count = 0usize;
    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if path == root {
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        insert_path(&mut tree_builder, root, rel, is_dir);
        count += 1;
        if count >= max_entries {
            break;
        }
    }

    Ok(finalize_dir(tree_builder))
}

/// Lists non-ignored project file paths under `root`, capped at `max_files`.
pub fn list_project_files(root: &Path, max_files: usize) -> Result<Vec<PathBuf>, FsError> {
    if !root.exists() {
        return Err(FsError::Io {
            path: root.to_path_buf(),
            source: std::io::Error::new(std::io::ErrorKind::NotFound, "directory does not exist"),
        });
    }

    let mut files = Vec::new();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    for entry in walker.flatten() {
        if entry.file_type().is_some_and(|ft| ft.is_file()) {
            files.push(entry.into_path());
            if files.len() >= max_files {
                break;
            }
        }
    }
    files.sort();
    Ok(files)
}

fn insert_path(builder: &mut DirBuilder, root: &Path, rel: &Path, is_dir: bool) {
    let components: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    insert_components(builder, root.to_path_buf(), &components, is_dir);
}

fn insert_components(
    builder: &mut DirBuilder,
    mut current_path: PathBuf,
    components: &[String],
    is_dir: bool,
) {
    let Some((name, rest)) = components.split_first() else {
        return;
    };
    current_path.push(name);
    let is_last = rest.is_empty();
    let entry = builder.children.entry(name.clone()).or_insert_with(|| {
        if !is_last || is_dir {
            EntryBuilder::Dir {
                path: current_path.clone(),
                builder: DirBuilder::default(),
            }
        } else {
            EntryBuilder::File {
                path: current_path.clone(),
            }
        }
    });

    if !is_last && let EntryBuilder::Dir { builder: next, .. } = entry {
        insert_components(next, current_path, rest, is_dir);
    }
}

fn finalize_dir(dir: DirBuilder) -> Vec<FileTreeNode> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for (name, entry) in dir.children {
        match entry {
            EntryBuilder::Dir { path, builder } => dirs.push(FileTreeNode {
                name,
                path,
                is_dir: true,
                children: finalize_dir(builder),
            }),
            EntryBuilder::File { path } => files.push(FileTreeNode {
                name,
                path,
                is_dir: false,
                children: Vec::new(),
            }),
        }
    }

    dirs.sort_by_key(|n| n.name.to_ascii_lowercase());
    files.sort_by_key(|n| n.name.to_ascii_lowercase());
    dirs.extend(files);
    dirs
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{build_file_tree, list_project_files};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide-tree-test-{label}-{nanos}"))
    }

    #[test]
    fn builds_sorted_tree_and_respects_gitignore() {
        let root = temp_dir("tree");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".gitignore"), "ignored_dir/\n*.log\n").unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("Cargo.toml"), "[package]").unwrap();
        fs::write(root.join("debug.log"), "noise").unwrap();
        fs::write(root.join("ignored_dir").join("secret.txt"), "skip").unwrap();
        fs::write(root.join(".git").join("HEAD"), "ref: refs/heads/main").unwrap();

        let tree = build_file_tree(&root, 100).unwrap();
        assert_eq!(tree[0].name, "src");
        assert!(tree[0].is_dir);
        assert_eq!(tree[0].children[0].name, "main.rs");

        let files = list_project_files(&root, 100).unwrap();
        assert!(files.iter().any(|p| p.ends_with("Cargo.toml")));
        assert!(files.iter().any(|p| p.ends_with("main.rs")));
        assert!(!files.iter().any(|p| p.ends_with("debug.log")));
        assert!(!files.iter().any(|p| p.ends_with("secret.txt")));
        assert!(!files.iter().any(|p| p.ends_with("HEAD")));

        let _ = fs::remove_dir_all(&root);
    }
}
