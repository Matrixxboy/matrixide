//! Disk discovery and persistence for Markdown agent profiles and `SKILL.md` skills.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{FsError, read_text_file, write_text_file};

/// Origin scope for a discovered agent or skill file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogScope {
    /// Global user directory (`~/.config/openide/...`).
    Global,
    /// Project-local directory (`<root>/.openide/...`).
    Project,
    /// User-configured additional skill path (`[skills].extra_paths`).
    Custom,
}

impl CatalogScope {
    /// Returns a compact lowercase label suitable for UI badges.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
            Self::Custom => "custom",
        }
    }
}

/// Raw agent or skill file discovered on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntryFile {
    /// Derived slug identifier (file stem for agents, directory/stem for skills).
    pub id: String,
    /// Origin scope (`Global`, `Project`, or `Custom`).
    pub scope: CatalogScope,
    /// Absolute or workspace-relative file path.
    pub path: PathBuf,
    /// Full UTF-8 file contents.
    pub contents: String,
}

/// Scans global and project `agents/*.md` directories.
#[must_use]
pub fn list_agent_files(
    user_dir: Option<&Path>,
    project_dir: Option<&Path>,
) -> Vec<CatalogEntryFile> {
    let mut entries = Vec::new();
    if let Some(dir) = project_dir {
        scan_markdown_dir(dir, CatalogScope::Project, &mut entries);
    }
    if let Some(dir) = user_dir {
        scan_markdown_dir(dir, CatalogScope::Global, &mut entries);
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    entries
}

/// Scans global, project, and `extra_paths` skill directories (`*/SKILL.md` and `*.md`).
#[must_use]
pub fn list_skill_files(
    user_dir: Option<&Path>,
    project_dir: Option<&Path>,
    extra_paths: &[PathBuf],
) -> Vec<CatalogEntryFile> {
    let mut entries = Vec::new();
    if let Some(dir) = project_dir {
        scan_skills_dir(dir, CatalogScope::Project, &mut entries);
    }
    if let Some(dir) = user_dir {
        scan_skills_dir(dir, CatalogScope::Global, &mut entries);
    }
    for extra in extra_paths {
        scan_skills_dir(extra, CatalogScope::Custom, &mut entries);
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.path.cmp(&b.path)));
    entries
}

/// Writes an agent profile Markdown document to `<dir>/<slug>.md`.
pub fn write_agent_file(dir: &Path, slug: &str, markdown: &str) -> Result<PathBuf, FsError> {
    let path = dir.join(format!("{slug}.md"));
    write_text_file(&path, markdown)?;
    Ok(path)
}

/// Writes a skill document to `<dir>/<slug>/SKILL.md`.
pub fn write_skill_file(dir: &Path, slug: &str, markdown: &str) -> Result<PathBuf, FsError> {
    let path = dir.join(slug).join("SKILL.md");
    write_text_file(&path, markdown)?;
    Ok(path)
}

/// Deletes an agent or skill Markdown file (and removes its directory if it was `<slug>/SKILL.md` and empty).
pub fn remove_catalog_file(path: &Path) -> Result<(), FsError> {
    if path.exists() {
        fs::remove_file(path).map_err(|source| FsError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    }
    if path.file_name().and_then(|n| n.to_str()) == Some("SKILL.md")
        && let Some(parent) = path.parent()
    {
        let _ = fs::remove_dir(parent);
    }
    Ok(())
}

fn scan_markdown_dir(dir: &Path, scope: CatalogScope, out: &mut Vec<CatalogEntryFile>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for item in read_dir.flatten() {
        let path = item.path();
        if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("md")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Ok(contents) = read_text_file(&path)
        {
            out.push(CatalogEntryFile {
                id: stem.to_string(),
                scope,
                path,
                contents,
            });
        }
    }
}

fn scan_skills_dir(dir: &Path, scope: CatalogScope, out: &mut Vec<CatalogEntryFile>) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for item in read_dir.flatten() {
        let path = item.path();
        if path.is_dir() {
            let skill_md = path.join("SKILL.md");
            if skill_md.is_file()
                && let Some(dir_name) = path.file_name().and_then(|s| s.to_str())
                && let Ok(contents) = read_text_file(&skill_md)
            {
                out.push(CatalogEntryFile {
                    id: dir_name.to_string(),
                    scope,
                    path: skill_md,
                    contents,
                });
            }
        } else if path.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("md")
            && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
            && let Ok(contents) = read_text_file(&path)
        {
            out.push(CatalogEntryFile {
                id: stem.to_string(),
                scope,
                path,
                contents,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide_catalog_{label}_{nanos}"))
    }

    #[test]
    fn writes_lists_and_removes_agent_and_skill_files() {
        let root = temp_dir("test");
        let agents_dir = root.join("agents");
        let skills_dir = root.join("skills");

        let Ok(agent_path) =
            write_agent_file(&agents_dir, "reviewer", "---\nname: Reviewer\n---\nHi")
        else {
            panic!("write_agent_file failed");
        };
        let Ok(skill_path) =
            write_skill_file(&skills_dir, "verify", "---\nname: Verify\n---\nCheck")
        else {
            panic!("write_skill_file failed");
        };

        let agents = list_agent_files(None, Some(&agents_dir));
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "reviewer");
        assert_eq!(agents[0].scope, CatalogScope::Project);

        let skills = list_skill_files(None, Some(&skills_dir), &[]);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].id, "verify");

        assert!(remove_catalog_file(&agent_path).is_ok());
        assert!(remove_catalog_file(&skill_path).is_ok());
        assert!(list_agent_files(None, Some(&agents_dir)).is_empty());
        assert!(list_skill_files(None, Some(&skills_dir), &[]).is_empty());

        let _ = fs::remove_dir_all(root);
    }
}
