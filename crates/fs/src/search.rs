//! Ripgrep-powered project search across non-ignored workspace files.

use std::path::{Path, PathBuf};

use grep_matcher::Matcher;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::SearcherBuilder;
use grep_searcher::sinks::UTF8;
use ignore::WalkBuilder;

use crate::FsError;

/// Configuration options for [`search_project`].
#[derive(Debug, Clone)]
pub struct SearchOptions {
    /// Whether matching is case-sensitive.
    pub case_sensitive: bool,
    /// Whether the query is parsed as a regular expression (otherwise literal substring).
    pub regex: bool,
    /// Maximum number of line matches returned.
    pub max_results: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            regex: false,
            max_results: 200,
        }
    }
}

/// A single matching line produced by [`search_project`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    /// Path to the file containing the match.
    pub path: PathBuf,
    /// 1-based line number of the match.
    pub line_number: u64,
    /// 1-based column (UTF-8 char index) of the first match on that line.
    pub column: usize,
    /// Trimmed line preview text.
    pub line_text: String,
}

/// Searches non-ignored text files under `root` for `query`.
pub fn search_project(
    root: &Path,
    query: &str,
    options: &SearchOptions,
) -> Result<Vec<SearchMatch>, FsError> {
    if query.is_empty() || options.max_results == 0 {
        return Ok(Vec::new());
    }

    let mut builder = RegexMatcherBuilder::new();
    builder
        .case_insensitive(!options.case_sensitive)
        .fixed_strings(!options.regex);
    let matcher = builder
        .build(query)
        .map_err(|err| FsError::Search(err.to_string()))?;

    let mut searcher = SearcherBuilder::new().build();
    let mut results = Vec::new();

    let walker = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();

    for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.into_path();
        let remaining = options.max_results.saturating_sub(results.len());
        if remaining == 0 {
            break;
        }

        let mut file_matches = Vec::new();
        let search_res = searcher.search_path(
            &matcher,
            &path,
            UTF8(|line_number, line| {
                let col = matcher
                    .find(line.as_bytes())
                    .ok()
                    .flatten()
                    .map(|m| line[..m.start()].chars().count() + 1)
                    .unwrap_or(1);

                file_matches.push(SearchMatch {
                    path: path.clone(),
                    line_number,
                    column: col,
                    line_text: line.trim_end_matches(&['\r', '\n'][..]).to_string(),
                });

                Ok(file_matches.len() < remaining)
            }),
        );

        if search_res.is_ok() {
            results.extend(file_matches);
        }
        if results.len() >= options.max_results {
            break;
        }
    }

    Ok(results)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{SearchOptions, search_project};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("openide-search-test-{label}-{nanos}"))
    }

    #[test]
    fn finds_literal_and_regex_matches_ignoring_gitignored_files() {
        let root = temp_dir("search");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join(".gitignore"), "*.bak\n").unwrap();
        fs::write(
            root.join("src").join("lib.rs"),
            "pub fn greet_user() {}\nfn helper() {}\n",
        )
        .unwrap();
        fs::write(root.join("notes.bak"), "greet_user in backup\n").unwrap();

        let literal = search_project(&root, "GREET_USER", &SearchOptions::default()).unwrap();
        assert_eq!(literal.len(), 1);
        assert_eq!(literal[0].line_number, 1);
        assert_eq!(literal[0].column, 8);
        assert!(literal[0].path.ends_with("lib.rs"));

        let regex_matches = search_project(
            &root,
            r"fn\s+\w+",
            &SearchOptions {
                case_sensitive: true,
                regex: true,
                max_results: 10,
            },
        )
        .unwrap();
        assert_eq!(regex_matches.len(), 2);

        let _ = fs::remove_dir_all(&root);
    }
}
