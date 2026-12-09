//! Pure-Rust Git status, unified diff, and commit operations powered by `gix`.

use std::collections::BTreeMap;
use std::path::Path;

use gix::bstr::ByteSlice;
use gix::diff::blob::{Algorithm, UnifiedDiffBuilder, diff, intern::InternedInput};
use gix::object::tree::EntryKind;
use gix::status::Item as StatusItem;
use gix::status::index_worktree::Item as WorktreeItem;

use crate::FsError;

/// Classification of a file's Git working-tree or index change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitChangeKind {
    /// Tracked file modified in worktree or index.
    Modified,
    /// Newly added or staged file.
    Added,
    /// Deleted tracked file.
    Deleted,
    /// Untracked file in the working tree.
    Untracked,
    /// Renamed or copied entry.
    Renamed,
}

impl GitChangeKind {
    /// Returns a single-letter Git status badge (`M`, `A`, `D`, `?`, `R`).
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Untracked => "?",
            Self::Renamed => "R",
        }
    }
}

/// Status entry for a single repository-relative path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileStatus {
    /// Repository-relative POSIX path.
    pub path: String,
    /// Kind of modification.
    pub kind: GitChangeKind,
    /// Whether the change is currently recorded in the index (`HEAD` -> index).
    pub staged: bool,
}

/// Summary of the repository's current branch and changed files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusSummary {
    /// Active branch short name (`None` if detached or unreadable).
    pub branch: Option<String>,
    /// Sorted list of changed/untracked files.
    pub entries: Vec<GitFileStatus>,
}

/// Discovers the Git repository containing `root` and returns branch + changed files.
pub fn git_status(root: &Path) -> Result<GitStatusSummary, FsError> {
    let repo = gix::discover(root).map_err(|err| FsError::Git(err.to_string()))?;
    let branch = repo
        .head_name()
        .ok()
        .flatten()
        .map(|name| name.shorten().to_str_lossy().into_owned());

    let mut by_path: BTreeMap<String, GitFileStatus> = BTreeMap::new();
    let iter = repo
        .status(gix::progress::Discard)
        .map_err(|err| FsError::Git(err.to_string()))?
        .into_iter(Vec::<gix::bstr::BString>::new())
        .map_err(|err| FsError::Git(err.to_string()))?;

    for item in iter {
        let item = item.map_err(|err| FsError::Git(err.to_string()))?;
        match item {
            StatusItem::IndexWorktree(wt) => match wt {
                WorktreeItem::Modification {
                    rela_path, status, ..
                } => {
                    let path = rela_path.to_str_lossy().into_owned();
                    let kind = match status {
                        gix::status::plumbing::index_as_worktree::EntryStatus::Change(
                            gix::status::plumbing::index_as_worktree::Change::Removed,
                        ) => GitChangeKind::Deleted,
                        _ => GitChangeKind::Modified,
                    };
                    by_path.insert(
                        path.clone(),
                        GitFileStatus {
                            path,
                            kind,
                            staged: false,
                        },
                    );
                }
                WorktreeItem::DirectoryContents { entry, .. } => {
                    if matches!(entry.status, gix::dir::entry::Status::Untracked) {
                        let path = entry.rela_path.to_str_lossy().into_owned();
                        by_path.entry(path.clone()).or_insert(GitFileStatus {
                            path,
                            kind: GitChangeKind::Untracked,
                            staged: false,
                        });
                    }
                }
                WorktreeItem::Rewrite { dirwalk_entry, .. } => {
                    let path = dirwalk_entry.rela_path.to_str_lossy().into_owned();
                    by_path.insert(
                        path.clone(),
                        GitFileStatus {
                            path,
                            kind: GitChangeKind::Renamed,
                            staged: false,
                        },
                    );
                }
            },
            StatusItem::TreeIndex(change) => {
                use gix::diff::index::Change;
                let (path_bstr, kind) = match change {
                    Change::Addition { location, .. } => (location, GitChangeKind::Added),
                    Change::Deletion { location, .. } => (location, GitChangeKind::Deleted),
                    Change::Modification { location, .. } => (location, GitChangeKind::Modified),
                    Change::Rewrite { location, .. } => (location, GitChangeKind::Renamed),
                };
                let path = path_bstr.to_str_lossy().into_owned();
                by_path.entry(path.clone()).or_insert(GitFileStatus {
                    path,
                    kind,
                    staged: true,
                });
            }
        }
    }

    Ok(GitStatusSummary {
        branch,
        entries: by_path.into_values().collect(),
    })
}

/// Computes a unified diff for `relative_path` comparing `HEAD` against the working tree.
pub fn git_diff_file(root: &Path, relative_path: &str) -> Result<String, FsError> {
    let repo = gix::discover(root).map_err(|err| FsError::Git(err.to_string()))?;
    let workdir = repo
        .work_dir()
        .ok_or_else(|| FsError::Git("bare repository has no workdir".to_string()))?;

    let head_text = read_head_blob_text(&repo, relative_path)?;
    let disk_path = workdir.join(relative_path);
    let worktree_text = if disk_path.exists() {
        std::fs::read_to_string(&disk_path).map_err(|source| FsError::Io {
            path: disk_path,
            source,
        })?
    } else {
        String::new()
    };

    if head_text == worktree_text {
        return Ok(String::new());
    }

    let input = InternedInput::new(head_text.as_str(), worktree_text.as_str());
    let hunks = diff(
        Algorithm::Histogram,
        &input,
        UnifiedDiffBuilder::new(&input),
    );
    Ok(format!(
        "--- a/{relative_path}\n+++ b/{relative_path}\n{hunks}"
    ))
}

/// Stages `relative_paths` (or all changed files if empty) and creates a commit on `HEAD`.
///
/// Returns the short commit hash.
pub fn git_commit(
    root: &Path,
    relative_paths: &[String],
    message: &str,
    fallback_author: Option<(&str, &str)>,
) -> Result<String, FsError> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err(FsError::Git("commit message must not be empty".to_string()));
    }

    let repo = gix::discover(root).map_err(|err| FsError::Git(err.to_string()))?;
    let workdir = repo
        .work_dir()
        .ok_or_else(|| FsError::Git("bare repository has no workdir".to_string()))?
        .to_path_buf();

    let paths_to_commit: Vec<String> = if relative_paths.is_empty() {
        git_status(root)?
            .entries
            .into_iter()
            .map(|e| e.path)
            .collect()
    } else {
        relative_paths.to_vec()
    };

    if paths_to_commit.is_empty() {
        return Err(FsError::Git("no changes to commit".to_string()));
    }

    let head_commit = repo.head_commit().ok();
    let base_tree_id = match &head_commit {
        Some(commit) => commit
            .tree_id()
            .map_err(|err| FsError::Git(err.to_string()))?
            .detach(),
        None => repo.empty_tree().id,
    };

    let mut editor = repo
        .edit_tree(base_tree_id)
        .map_err(|err| FsError::Git(err.to_string()))?;

    for rela_path in &paths_to_commit {
        let full_path = workdir.join(rela_path);
        if full_path.is_file() {
            let bytes = std::fs::read(&full_path).map_err(|source| FsError::Io {
                path: full_path,
                source,
            })?;
            let blob_id = repo
                .write_blob(bytes)
                .map_err(|err| FsError::Git(err.to_string()))?;
            editor
                .upsert(rela_path.as_str(), EntryKind::Blob, blob_id)
                .map_err(|err| FsError::Git(err.to_string()))?;
        } else {
            editor
                .remove(rela_path.as_str())
                .map_err(|err| FsError::Git(err.to_string()))?;
        }
    }

    let new_tree_id = editor
        .write()
        .map_err(|err| FsError::Git(err.to_string()))?
        .detach();

    let parents: Vec<gix::ObjectId> = head_commit.into_iter().map(|c| c.id).collect();
    let commit_id = match (repo.author(), repo.committer()) {
        (Some(Ok(author)), Some(Ok(committer))) => repo
            .commit_as(committer, author, "HEAD", trimmed, new_tree_id, parents)
            .map_err(|err| FsError::Git(err.to_string()))?,
        _ => {
            let (name, email) = fallback_author.unwrap_or(("OpenIDE User", "user@openide.local"));
            let sig = gix::actor::Signature {
                name: name.into(),
                email: email.into(),
                time: gix::date::Time::now_local_or_utc(),
            };
            repo.commit_as(
                sig.to_ref(),
                sig.to_ref(),
                "HEAD",
                trimmed,
                new_tree_id,
                parents,
            )
            .map_err(|err| FsError::Git(err.to_string()))?
        }
    };

    let mut index = repo
        .index_from_tree(&new_tree_id)
        .map_err(|err| FsError::Git(err.to_string()))?;
    index
        .write(gix::index::write::Options::default())
        .map_err(|err| FsError::Git(err.to_string()))?;

    let hex = commit_id.to_hex().to_string();
    Ok(hex.chars().take(7).collect())
}

fn read_head_blob_text(repo: &gix::Repository, relative_path: &str) -> Result<String, FsError> {
    let Ok(head_commit) = repo.head_commit() else {
        return Ok(String::new());
    };
    let tree = head_commit
        .tree()
        .map_err(|err| FsError::Git(err.to_string()))?;
    let Some(entry) = tree
        .lookup_entry_by_path(relative_path)
        .map_err(|err| FsError::Git(err.to_string()))?
    else {
        return Ok(String::new());
    };
    let obj = entry
        .object()
        .map_err(|err| FsError::Git(err.to_string()))?;
    Ok(String::from_utf8_lossy(&obj.data).into_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{GitChangeKind, git_commit, git_diff_file, git_status};

    fn temp_repo_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide-git-test-{label}-{nanos}"))
    }

    #[test]
    fn reports_status_computes_diff_and_creates_commits() {
        let root = temp_repo_dir("cycle");
        fs::create_dir_all(&root).unwrap();
        let _repo = gix::init(&root).unwrap();

        fs::write(root.join("hello.txt"), "line 1\nline 2\n").unwrap();
        let status = git_status(&root).unwrap();
        assert_eq!(status.entries.len(), 1);
        assert_eq!(status.entries[0].path, "hello.txt");
        assert_eq!(status.entries[0].kind, GitChangeKind::Untracked);

        let diff_new = git_diff_file(&root, "hello.txt").unwrap();
        assert!(diff_new.contains("+line 1"));

        let commit1 = git_commit(
            &root,
            &[],
            "initial commit",
            Some(("Tester", "tester@example.com")),
        )
        .unwrap();
        assert_eq!(commit1.len(), 7);

        let clean = git_status(&root).unwrap();
        assert!(clean.entries.is_empty(), "expected clean repo: {clean:?}");

        fs::write(root.join("hello.txt"), "line 1\nline 2 edited\n").unwrap();
        let modified = git_status(&root).unwrap();
        assert_eq!(modified.entries.len(), 1);
        assert_eq!(modified.entries[0].kind, GitChangeKind::Modified);

        let diff_mod = git_diff_file(&root, "hello.txt").unwrap();
        assert!(diff_mod.contains("-line 2"));
        assert!(diff_mod.contains("+line 2 edited"));

        let commit2 = git_commit(
            &root,
            &["hello.txt".to_string()],
            "edit hello",
            Some(("Tester", "tester@example.com")),
        )
        .unwrap();
        assert_ne!(commit1, commit2);
        assert!(git_status(&root).unwrap().entries.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
