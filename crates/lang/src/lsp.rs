//! Asynchronous Language Server Protocol (LSP) client over `async-lsp`.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use async_lsp::router::Router;
use async_lsp::{LanguageServer, ServerSocket};
use futures::io::{AsyncRead, AsyncWrite};
use lsp_types::notification::{
    DidChangeTextDocument, DidOpenTextDocument, DidSaveTextDocument, PublishDiagnostics,
};
use lsp_types::{
    ClientCapabilities, CompletionParams, CompletionResponse, DiagnosticSeverity,
    DidChangeTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    GotoDefinitionParams, GotoDefinitionResponse, InitializeParams, InitializedParams, Location,
    Position, Range, RenameParams, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentPositionParams, Url, VersionedTextDocumentIdentifier,
    WorkspaceFolder,
};
use tokio::process::{Child, Command};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use tower::ServiceBuilder;

use crate::{LangError, LanguageId};

/// Normalized diagnostic entry published by a language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    /// 0-based LSP line/character range.
    pub range: Range,
    /// Diagnostic severity (`Error`, `Warning`, `Information`, `Hint`).
    pub severity: Option<DiagnosticSeverity>,
    /// Human-readable diagnostic message.
    pub message: String,
    /// Optional diagnostic source (for example, `"rustc"`).
    pub source: Option<String>,
}

/// Completion item returned by an LSP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionCandidate {
    /// Display label in the completion popup.
    pub label: String,
    /// Optional type signature or detail.
    pub detail: Option<String>,
    /// Text inserted when accepted (falls back to `label`).
    pub insert_text: String,
}

/// Target location returned by go-to-definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefinitionLocation {
    /// Resolved local filesystem path.
    pub path: PathBuf,
    /// 0-based target line.
    pub line: u32,
    /// 0-based target UTF-16 character column.
    pub character: u32,
}

/// Single workspace edit returned by an LSP rename request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameTextEdit {
    /// Target file path.
    pub path: PathBuf,
    /// 0-based LSP range to replace.
    pub range: Range,
    /// Replacement identifier text.
    pub new_text: String,
}

/// Asynchronous events pushed from a running language server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspEvent {
    /// Updated diagnostics for `path`.
    Diagnostics {
        /// Document filesystem path.
        path: PathBuf,
        /// Full diagnostic list for the document.
        diagnostics: Vec<LspDiagnostic>,
    },
    /// Informational or error status message from the client loop.
    Status(String),
}

struct ClientRouterState {
    events_tx: UnboundedSender<LspEvent>,
}

/// Active LSP client session communicating over stdio or duplex streams.
pub struct LspClient {
    server: ServerSocket,
    _child: Option<Child>,
    _mainloop_task: JoinHandle<()>,
}

impl LspClient {
    /// Returns the default language server executable and args for `language`, if known.
    #[must_use]
    pub const fn default_server_for_language(
        language: LanguageId,
    ) -> Option<(&'static str, &'static [&'static str])> {
        match language {
            LanguageId::Rust => Some(("rust-analyzer", &[])),
            LanguageId::Python => Some(("pyright-langserver", &["--stdio"])),
            LanguageId::JavaScript => Some(("typescript-language-server", &["--stdio"])),
            LanguageId::Json => Some(("vscode-json-language-server", &["--stdio"])),
            LanguageId::Toml => Some(("taplo", &["lsp", "stdio"])),
        }
    }

    /// Spawns a language server process over stdio and runs the LSP `initialize` handshake.
    pub async fn start_stdio(
        program: &str,
        args: &[&str],
        root_dir: &Path,
    ) -> Result<(Self, UnboundedReceiver<LspEvent>), LangError> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(root_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|err| LangError::Lsp(format!("failed to spawn `{program}`: {err}")))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LangError::Lsp("child stdout unavailable".to_string()))?
            .compat();
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LangError::Lsp("child stdin unavailable".to_string()))?
            .compat_write();

        Self::connect_streams(stdout, stdin, root_dir, Some(child)).await
    }

    /// Connects an LSP client over arbitrary async byte streams and initializes the session.
    pub async fn connect_streams<R, W>(
        reader: R,
        writer: W,
        root_dir: &Path,
        child: Option<Child>,
    ) -> Result<(Self, UnboundedReceiver<LspEvent>), LangError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let loop_tx = events_tx.clone();

        let (mainloop, mut server) = async_lsp::MainLoop::new_client(move |_server| {
            let mut router = Router::new(ClientRouterState {
                events_tx: loop_tx.clone(),
            });
            router.notification::<PublishDiagnostics>(|state, params| {
                if let Ok(path) = params.uri.to_file_path() {
                    let diagnostics = params
                        .diagnostics
                        .into_iter()
                        .map(|d| LspDiagnostic {
                            range: d.range,
                            severity: d.severity,
                            message: d.message,
                            source: d.source,
                        })
                        .collect();
                    let _ = state
                        .events_tx
                        .send(LspEvent::Diagnostics { path, diagnostics });
                }
                ControlFlow::Continue(())
            });

            ServiceBuilder::new().service(router)
        });

        let mainloop_task = tokio::spawn(async move {
            if let Err(err) = mainloop.run_buffered(reader, writer).await {
                let _ = events_tx.send(LspEvent::Status(format!("LSP loop ended: {err}")));
            }
        });

        let root_uri = path_to_uri(root_dir)?;
        let root_name = root_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();

        server
            .initialize(InitializeParams {
                workspace_folders: Some(vec![WorkspaceFolder {
                    uri: root_uri,
                    name: root_name,
                }]),
                capabilities: ClientCapabilities::default(),
                ..InitializeParams::default()
            })
            .await
            .map_err(|err| LangError::Lsp(format!("LSP initialize failed: {err}")))?;

        server
            .initialized(InitializedParams {})
            .map_err(|err| LangError::Lsp(format!("LSP initialized failed: {err}")))?;

        Ok((
            Self {
                server,
                _child: child,
                _mainloop_task: mainloop_task,
            },
            events_rx,
        ))
    }

    /// Sends `textDocument/didOpen` for `path`.
    pub fn did_open(
        &self,
        path: &Path,
        language_id: &str,
        version: i32,
        text: &str,
    ) -> Result<(), LangError> {
        let uri = path_to_uri(path)?;
        self.server
            .notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
                text_document: TextDocumentItem {
                    uri,
                    language_id: language_id.to_string(),
                    version,
                    text: text.to_string(),
                },
            })
            .map_err(|err| LangError::Lsp(format!("didOpen failed: {err}")))
    }

    /// Sends full-document `textDocument/didChange` for `path`.
    pub fn did_change(&self, path: &Path, version: i32, text: &str) -> Result<(), LangError> {
        let uri = path_to_uri(path)?;
        self.server
            .notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier { uri, version },
                content_changes: vec![TextDocumentContentChangeEvent {
                    range: None,
                    range_length: None,
                    text: text.to_string(),
                }],
            })
            .map_err(|err| LangError::Lsp(format!("didChange failed: {err}")))
    }

    /// Sends `textDocument/didSave` for `path`.
    pub fn did_save(&self, path: &Path, text: Option<&str>) -> Result<(), LangError> {
        let uri = path_to_uri(path)?;
        self.server
            .notify::<DidSaveTextDocument>(DidSaveTextDocumentParams {
                text_document: TextDocumentIdentifier { uri },
                text: text.map(str::to_string),
            })
            .map_err(|err| LangError::Lsp(format!("didSave failed: {err}")))
    }

    /// Queries `textDocument/completion` at 0-based `(line, character)`.
    pub async fn completion(
        &mut self,
        path: &Path,
        line: u32,
        character: u32,
    ) -> Result<Vec<CompletionCandidate>, LangError> {
        let uri = path_to_uri(path)?;
        let resp = self
            .server
            .completion(CompletionParams {
                text_document_position: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri },
                    position: Position::new(line, character),
                },
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
                context: None,
            })
            .await
            .map_err(|err| LangError::Lsp(format!("completion failed: {err}")))?;

        let items = match resp {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) => list.items,
            None => Vec::new(),
        };

        Ok(items
            .into_iter()
            .map(|item| CompletionCandidate {
                insert_text: item.insert_text.unwrap_or_else(|| item.label.clone()),
                label: item.label,
                detail: item.detail,
            })
            .collect())
    }

    /// Queries `textDocument/definition` at 0-based `(line, character)`.
    pub async fn goto_definition(
        &mut self,
        path: &Path,
        line: u32,
        character: u32,
    ) -> Result<Vec<DefinitionLocation>, LangError> {
        let uri = path_to_uri(path)?;
        let resp = self
            .server
            .definition(GotoDefinitionParams {
                text_document_position_params: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri },
                    position: Position::new(line, character),
                },
                work_done_progress_params: Default::default(),
                partial_result_params: Default::default(),
            })
            .await
            .map_err(|err| LangError::Lsp(format!("definition failed: {err}")))?;

        let locations: Vec<Location> = match resp {
            Some(GotoDefinitionResponse::Scalar(loc)) => vec![loc],
            Some(GotoDefinitionResponse::Array(locs)) => locs,
            Some(GotoDefinitionResponse::Link(links)) => links
                .into_iter()
                .map(|link| Location {
                    uri: link.target_uri,
                    range: link.target_selection_range,
                })
                .collect(),
            None => Vec::new(),
        };

        Ok(locations
            .into_iter()
            .filter_map(|loc| {
                let path = loc.uri.to_file_path().ok()?;
                Some(DefinitionLocation {
                    path,
                    line: loc.range.start.line,
                    character: loc.range.start.character,
                })
            })
            .collect())
    }

    /// Queries `textDocument/rename` at 0-based `(line, character)`.
    pub async fn rename(
        &mut self,
        path: &Path,
        line: u32,
        character: u32,
        new_name: &str,
    ) -> Result<Vec<RenameTextEdit>, LangError> {
        let uri = path_to_uri(path)?;
        let resp = self
            .server
            .rename(RenameParams {
                text_document_position: TextDocumentPositionParams {
                    text_document: TextDocumentIdentifier { uri },
                    position: Position::new(line, character),
                },
                new_name: new_name.to_string(),
                work_done_progress_params: Default::default(),
            })
            .await
            .map_err(|err| LangError::Lsp(format!("rename failed: {err}")))?;

        let Some(edit) = resp else {
            return Ok(Vec::new());
        };

        let mut out = Vec::new();
        if let Some(changes) = edit.changes {
            for (uri, edits) in changes {
                if let Ok(path) = uri.to_file_path() {
                    for e in edits {
                        out.push(RenameTextEdit {
                            path: path.clone(),
                            range: e.range,
                            new_text: e.new_text,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Sends LSP `shutdown` followed by `exit`.
    pub async fn shutdown(mut self) -> Result<(), LangError> {
        let _ = self.server.shutdown(()).await;
        let _ = self.server.exit(());
        Ok(())
    }
}

fn path_to_uri(path: &Path) -> Result<Url, LangError> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|err| LangError::Lsp(format!("failed to resolve cwd: {err}")))?
            .join(path)
    };
    Url::from_file_path(&abs)
        .map_err(|()| LangError::Lsp(format!("invalid file URI path: {}", abs.display())))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::ops::ControlFlow;

    use async_lsp::LanguageClient;
    use async_lsp::router::Router;
    use async_lsp::server::LifecycleLayer;
    use futures::AsyncReadExt;
    use lsp_types::{
        CompletionItem, CompletionOptions, CompletionResponse, Diagnostic, DiagnosticSeverity,
        GotoDefinitionResponse, InitializeResult, Location, Position, PublishDiagnosticsParams,
        Range, ServerCapabilities, TextEdit, WorkspaceEdit, notification, request,
    };
    use tokio_util::compat::TokioAsyncReadCompatExt;
    use tower::ServiceBuilder;

    use super::{LspClient, LspEvent};

    #[tokio::test(flavor = "current_thread")]
    async fn client_handles_diagnostics_completion_definition_and_rename() {
        let root_dir = std::env::temp_dir().join("openide-lsp-mock-root");
        let _ = std::fs::create_dir_all(&root_dir);
        let file_path = root_dir.join("main.rs");

        let (server_main, _client_sock) = async_lsp::MainLoop::new_server(|client| {
            let mut router = Router::new(client);
            router
                .request::<request::Initialize, _>(|_, _| async move {
                    Ok(InitializeResult {
                        capabilities: ServerCapabilities {
                            completion_provider: Some(CompletionOptions::default()),
                            definition_provider: Some(lsp_types::OneOf::Left(true)),
                            rename_provider: Some(lsp_types::OneOf::Left(true)),
                            ..ServerCapabilities::default()
                        },
                        server_info: None,
                    })
                })
                .notification::<notification::Initialized>(|_, _| ControlFlow::Continue(()))
                .request::<request::Shutdown, _>(|_, _| async move { Ok(()) })
                .notification::<notification::Exit>(|_, _| ControlFlow::Break(Ok(())))
                .notification::<notification::DidOpenTextDocument>(|client, params| {
                    let mut client = client.clone();
                    let uri = params.text_document.uri;
                    tokio::spawn(async move {
                        let _ = client.publish_diagnostics(PublishDiagnosticsParams {
                            uri,
                            diagnostics: vec![Diagnostic {
                                range: Range::new(Position::new(0, 0), Position::new(0, 3)),
                                severity: Some(DiagnosticSeverity::WARNING),
                                message: "unused symbol".to_string(),
                                source: Some("mock-lsp".to_string()),
                                ..Diagnostic::default()
                            }],
                            version: Some(1),
                        });
                    });
                    ControlFlow::Continue(())
                })
                .request::<request::Completion, _>(|_, _| async move {
                    Ok(Some(CompletionResponse::Array(vec![CompletionItem {
                        label: "println!".to_string(),
                        detail: Some("macro".to_string()),
                        ..CompletionItem::default()
                    }])))
                })
                .request::<request::GotoDefinition, _>(|_, params| async move {
                    Ok(Some(GotoDefinitionResponse::Scalar(Location {
                        uri: params.text_document_position_params.text_document.uri,
                        range: Range::new(Position::new(2, 4), Position::new(2, 10)),
                    })))
                })
                .request::<request::Rename, _>(|_, params| async move {
                    let mut changes = HashMap::new();
                    changes.insert(
                        params.text_document_position.text_document.uri,
                        vec![TextEdit {
                            range: Range::new(Position::new(1, 4), Position::new(1, 7)),
                            new_text: params.new_name,
                        }],
                    );
                    Ok(Some(WorkspaceEdit {
                        changes: Some(changes),
                        ..WorkspaceEdit::default()
                    }))
                });

            ServiceBuilder::new()
                .layer(LifecycleLayer::default())
                .service(router)
        });

        let (server_stream, client_stream) = tokio::io::duplex(64 * 1024);
        let (server_rx, server_tx) = server_stream.compat().split();
        let server_task = tokio::spawn(async move {
            let _ = server_main.run_buffered(server_rx, server_tx).await;
        });

        let (client_rx, client_tx) = client_stream.compat().split();
        let (mut lsp, mut events_rx) =
            LspClient::connect_streams(client_rx, client_tx, &root_dir, None)
                .await
                .unwrap();

        lsp.did_open(&file_path, "rust", 1, "fn foo() {}\n")
            .unwrap();

        let ev = events_rx.recv().await.unwrap();
        match ev {
            LspEvent::Diagnostics { path, diagnostics } => {
                assert_eq!(path.file_name(), file_path.file_name());
                assert_eq!(diagnostics.len(), 1);
                assert_eq!(diagnostics[0].message, "unused symbol");
            }
            LspEvent::Status(msg) => panic!("unexpected status event: {msg}"),
        }

        let completions = lsp.completion(&file_path, 0, 5).await.unwrap();
        assert_eq!(completions.len(), 1);
        assert_eq!(completions[0].label, "println!");

        let defs = lsp.goto_definition(&file_path, 0, 3).await.unwrap();
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].line, 2);
        assert_eq!(defs[0].character, 4);

        let renames = lsp.rename(&file_path, 1, 4, "bar").await.unwrap();
        assert_eq!(renames.len(), 1);
        assert_eq!(renames[0].new_text, "bar");

        lsp.shutdown().await.unwrap();
        let _ = server_task.await;
        let _ = std::fs::remove_dir_all(&root_dir);
    }
}
