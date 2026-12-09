//! Headless syntax parsing and LSP integration for OpenIDE.

pub mod lsp;

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

pub use lsp::{
    CompletionCandidate, DefinitionLocation, LspClient, LspDiagnostic, LspEvent, RenameTextEdit,
};
pub use lsp_types::{DiagnosticSeverity, Position, Range as LspRange};
use thiserror::Error;
use tree_sitter::Language;
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// Errors produced by syntax highlighting and language services.
#[derive(Debug, Error)]
pub enum LangError {
    /// Failed to compile a tree-sitter highlight query.
    #[error("failed to initialize highlight query for {language}: {reason}")]
    QueryInit {
        /// Language identifier.
        language: &'static str,
        /// Underlying query error message.
        reason: String,
    },
    /// Tree-sitter highlighter failed while processing source text.
    #[error("syntax highlighting failed: {0}")]
    Highlight(String),
    /// Language server protocol spawn, transport, or request failure.
    #[error("LSP error: {0}")]
    Lsp(String),
}

/// Returns the crate identifier for diagnostics and health checks.
#[must_use]
pub const fn crate_name() -> &'static str {
    "openide-lang"
}

/// Supported built-in syntax languages in Phase 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanguageId {
    /// Rust (`*.rs`).
    Rust,
    /// JSON (`*.json`, `*.jsonc`).
    Json,
    /// TOML (`*.toml`).
    Toml,
    /// Python (`*.py`, `*.pyi`).
    Python,
    /// JavaScript (`*.js`, `*.jsx`, `*.mjs`, `*.cjs`).
    JavaScript,
}

impl LanguageId {
    /// Detects the language from a file path extension.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        match ext.to_ascii_lowercase().as_str() {
            "rs" => Some(Self::Rust),
            "json" | "jsonc" => Some(Self::Json),
            "toml" => Some(Self::Toml),
            "py" | "pyi" => Some(Self::Python),
            "js" | "jsx" | "mjs" | "cjs" => Some(Self::JavaScript),
            _ => None,
        }
    }

    /// Returns the display name of the language.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Json => "json",
            Self::Toml => "toml",
            Self::Python => "python",
            Self::JavaScript => "javascript",
        }
    }
}

/// Semantic syntax highlight token category (UI-agnostic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HighlightToken {
    /// Language keywords (`fn`, `let`, `if`, `return`, ...).
    Keyword,
    /// Function and method names.
    Function,
    /// Type and struct/enum names.
    Type,
    /// String and character literals.
    String,
    /// Numeric literals.
    Number,
    /// Line and block comments.
    Comment,
    /// Operators (`+`, `=>`, `::`, ...).
    Operator,
    /// Delimiters and punctuation.
    Punctuation,
    /// Struct fields, object keys, and properties.
    Property,
    /// Constants and booleans (`true`, `false`, `None`, ...).
    Constant,
    /// Identifiers and parameters.
    Variable,
    /// Attributes and decorators (`#[derive(...)]`, `@decorator`).
    Attribute,
    /// Module or namespace paths.
    Module,
}

const RECOGNIZED_CAPTURES: &[(&str, HighlightToken)] = &[
    ("attribute", HighlightToken::Attribute),
    ("boolean", HighlightToken::Constant),
    ("comment", HighlightToken::Comment),
    ("comment.documentation", HighlightToken::Comment),
    ("constant", HighlightToken::Constant),
    ("constant.builtin", HighlightToken::Constant),
    ("constructor", HighlightToken::Type),
    ("escape", HighlightToken::String),
    ("function", HighlightToken::Function),
    ("function.builtin", HighlightToken::Function),
    ("function.method", HighlightToken::Function),
    ("keyword", HighlightToken::Keyword),
    ("module", HighlightToken::Module),
    ("number", HighlightToken::Number),
    ("operator", HighlightToken::Operator),
    ("property", HighlightToken::Property),
    ("property.builtin", HighlightToken::Property),
    ("punctuation", HighlightToken::Punctuation),
    ("punctuation.bracket", HighlightToken::Punctuation),
    ("punctuation.delimiter", HighlightToken::Punctuation),
    ("punctuation.special", HighlightToken::Punctuation),
    ("string", HighlightToken::String),
    ("string.escape", HighlightToken::String),
    ("string.special", HighlightToken::String),
    ("tag", HighlightToken::Type),
    ("type", HighlightToken::Type),
    ("type.builtin", HighlightToken::Type),
    ("variable", HighlightToken::Variable),
    ("variable.builtin", HighlightToken::Constant),
    ("variable.member", HighlightToken::Property),
    ("variable.parameter", HighlightToken::Variable),
];

/// A UTF-8 byte range annotated with a [`HighlightToken`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    /// UTF-8 byte range in the highlighted source text.
    pub range: Range<usize>,
    /// Semantic token category.
    pub token: HighlightToken,
}

/// Tree-sitter syntax highlighter supporting built-in Phase 2 languages.
pub struct SyntaxHighlighter {
    highlighter: Highlighter,
    configs: HashMap<LanguageId, HighlightConfiguration>,
}

impl Default for SyntaxHighlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl SyntaxHighlighter {
    /// Creates a new syntax highlighter with lazily compiled language configs.
    #[must_use]
    pub fn new() -> Self {
        Self {
            highlighter: Highlighter::new(),
            configs: HashMap::new(),
        }
    }

    /// Highlights `source` for `language`, returning sorted non-overlapping UTF-8 byte spans.
    pub fn highlight(
        &mut self,
        language: LanguageId,
        source: &str,
    ) -> Result<Vec<HighlightSpan>, LangError> {
        if source.is_empty() {
            return Ok(Vec::new());
        }

        let config = match self.configs.entry(language) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(build_config(language)?)
            }
        };

        let events = self
            .highlighter
            .highlight(config, source.as_bytes(), None, |_| None)
            .map_err(|err| LangError::Highlight(err.to_string()))?;

        let mut spans: Vec<HighlightSpan> = Vec::new();
        let mut stack: Vec<HighlightToken> = Vec::new();

        for event in events {
            let event = event.map_err(|err| LangError::Highlight(err.to_string()))?;
            match event {
                HighlightEvent::HighlightStart(idx) => {
                    if let Some((_, token)) = RECOGNIZED_CAPTURES.get(idx.0) {
                        stack.push(*token);
                    }
                }
                HighlightEvent::HighlightEnd => {
                    stack.pop();
                }
                HighlightEvent::Source { start, end } => {
                    if start < end
                        && let Some(&token) = stack.last()
                    {
                        if let Some(prev) = spans.last_mut()
                            && prev.token == token
                            && prev.range.end == start
                        {
                            prev.range.end = end;
                        } else {
                            spans.push(HighlightSpan {
                                range: start..end,
                                token,
                            });
                        }
                    }
                }
            }
        }

        Ok(spans)
    }
}

fn build_config(language: LanguageId) -> Result<HighlightConfiguration, LangError> {
    let (ts_lang, highlights_query, injections_query, locals_query) = match language {
        LanguageId::Rust => (
            Language::new(tree_sitter_rust::LANGUAGE),
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
            "",
        ),
        LanguageId::Json => (
            Language::new(tree_sitter_json::LANGUAGE),
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        LanguageId::Toml => (
            Language::new(tree_sitter_toml_ng::LANGUAGE),
            tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        LanguageId::Python => (
            Language::new(tree_sitter_python::LANGUAGE),
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "",
            "",
        ),
        LanguageId::JavaScript => (
            Language::new(tree_sitter_javascript::LANGUAGE),
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::INJECTIONS_QUERY,
            tree_sitter_javascript::LOCALS_QUERY,
        ),
    };

    let mut config = HighlightConfiguration::new(
        ts_lang,
        language.name(),
        highlights_query,
        injections_query,
        locals_query,
    )
    .map_err(|err| LangError::QueryInit {
        language: language.name(),
        reason: err.to_string(),
    })?;

    let names: Vec<&str> = RECOGNIZED_CAPTURES.iter().map(|(name, _)| *name).collect();
    config.configure(&names);
    Ok(config)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{HighlightToken, LanguageId, SyntaxHighlighter, crate_name};

    #[test]
    fn reports_crate_name() {
        assert_eq!(crate_name(), "openide-lang");
    }

    #[test]
    fn detects_languages_from_extensions() {
        assert_eq!(
            LanguageId::from_path(Path::new("src/main.rs")),
            Some(LanguageId::Rust)
        );
        assert_eq!(
            LanguageId::from_path(Path::new("Cargo.toml")),
            Some(LanguageId::Toml)
        );
        assert_eq!(
            LanguageId::from_path(Path::new("package.json")),
            Some(LanguageId::Json)
        );
        assert_eq!(
            LanguageId::from_path(Path::new("app.py")),
            Some(LanguageId::Python)
        );
        assert_eq!(
            LanguageId::from_path(Path::new("index.js")),
            Some(LanguageId::JavaScript)
        );
        assert_eq!(LanguageId::from_path(Path::new("notes.txt")), None);
    }

    #[test]
    fn highlights_rust_json_toml_python_and_js() {
        let mut hl = SyntaxHighlighter::new();

        let rust_src = "fn main() {\n    // greet\n    let s = \"hi\";\n}\n";
        let rust_spans = hl.highlight(LanguageId::Rust, rust_src).unwrap();
        assert!(
            rust_spans
                .iter()
                .any(|s| s.token == HighlightToken::Keyword)
        );
        assert!(
            rust_spans
                .iter()
                .any(|s| s.token == HighlightToken::Function)
        );
        assert!(
            rust_spans
                .iter()
                .any(|s| s.token == HighlightToken::Comment)
        );
        assert!(rust_spans.iter().any(|s| s.token == HighlightToken::String));

        let json_spans = hl
            .highlight(LanguageId::Json, r#"{"enabled": true, "count": 42}"#)
            .unwrap();
        assert!(json_spans.iter().any(|s| s.token == HighlightToken::String));
        assert!(json_spans.iter().any(|s| s.token == HighlightToken::Number));

        let toml_spans = hl
            .highlight(LanguageId::Toml, "[package]\nname = \"openide\"\n")
            .unwrap();
        assert!(!toml_spans.is_empty());

        let py_spans = hl
            .highlight(LanguageId::Python, "def greet(name):\n    return name\n")
            .unwrap();
        assert!(py_spans.iter().any(|s| s.token == HighlightToken::Keyword));

        let js_spans = hl
            .highlight(LanguageId::JavaScript, "const x = 10; // ok\n")
            .unwrap();
        assert!(js_spans.iter().any(|s| s.token == HighlightToken::Keyword));
    }
}
