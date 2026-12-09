//! Non-blocking bridge between the GPUI editor and Tokio-hosted `LspClient` sessions.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex as StdMutex};

use openide_lang::{
    CompletionCandidate, DefinitionLocation, LanguageId, LspClient, LspDiagnostic, LspEvent,
    RenameTextEdit,
};
use tokio::sync::Mutex as AsyncMutex;

/// Asynchronous responses delivered back to the UI thread from background LSP requests.
#[derive(Debug)]
pub enum LspUiMessage {
    /// Diagnostics pushed by the language server for `path`.
    Diagnostics {
        /// Target file path.
        path: PathBuf,
        /// Updated diagnostics list.
        diagnostics: Vec<LspDiagnostic>,
    },
    /// Status or error text from an LSP session.
    Status(String),
    /// Completion items for a pending completion request.
    Completions {
        /// Request generation counter to discard stale responses.
        generation: u64,
        /// Returned completion candidates.
        items: Vec<CompletionCandidate>,
    },
    /// Target locations for a go-to-definition request.
    Definitions {
        /// Target locations.
        locations: Vec<DefinitionLocation>,
    },
    /// Workspace edits for a rename symbol request.
    RenameEdits {
        /// Edits to apply through `openide-core`.
        edits: Vec<RenameTextEdit>,
    },
}

/// Manages one background Tokio runtime and per-language [`LspClient`] connections.
pub struct LspBridge {
    runtime: Option<Arc<tokio::runtime::Runtime>>,
    clients: Arc<AsyncMutex<HashMap<LanguageId, LspClient>>>,
    failed_languages: Arc<StdMutex<HashMap<LanguageId, String>>>,
    tx: Sender<LspUiMessage>,
    rx: Receiver<LspUiMessage>,
}

impl Default for LspBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl LspBridge {
    /// Creates a new LSP bridge backed by a multi-thread Tokio runtime.
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .ok()
            .map(Arc::new);

        Self {
            runtime,
            clients: Arc::new(AsyncMutex::new(HashMap::new())),
            failed_languages: Arc::new(StdMutex::new(HashMap::new())),
            tx,
            rx,
        }
    }

    /// Drains pending messages from background LSP tasks without blocking.
    pub fn drain_messages(&self) -> Vec<LspUiMessage> {
        let mut out = Vec::new();
        while let Ok(msg) = self.rx.try_recv() {
            out.push(msg);
        }
        out
    }

    /// Ensures the language server for `language` is started and notifies `didOpen`.
    pub fn open_document(
        &self,
        language: LanguageId,
        root_dir: PathBuf,
        path: PathBuf,
        version: i32,
        text: String,
    ) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let failed = Arc::clone(&self.failed_languages);
        let tx = self.tx.clone();

        rt.spawn(async move {
            if !ensure_client(&clients, &failed, &tx, language, &root_dir).await {
                return;
            }
            let guard = clients.lock().await;
            if let Some(client) = guard.get(&language)
                && let Err(err) = client.did_open(&path, language.name(), version, &text)
            {
                let _ = tx.send(LspUiMessage::Status(err.to_string()));
            }
        });
    }

    /// Sends `didChange` if an LSP client is active for `language`.
    pub fn change_document(&self, language: LanguageId, path: PathBuf, version: i32, text: String) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let tx = self.tx.clone();

        rt.spawn(async move {
            let guard = clients.lock().await;
            if let Some(client) = guard.get(&language)
                && let Err(err) = client.did_change(&path, version, &text)
            {
                let _ = tx.send(LspUiMessage::Status(err.to_string()));
            }
        });
    }

    /// Sends `didSave` if an LSP client is active for `language`.
    pub fn save_document(&self, language: LanguageId, path: PathBuf, text: String) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let tx = self.tx.clone();

        rt.spawn(async move {
            let guard = clients.lock().await;
            if let Some(client) = guard.get(&language)
                && let Err(err) = client.did_save(&path, Some(&text))
            {
                let _ = tx.send(LspUiMessage::Status(err.to_string()));
            }
        });
    }

    /// Requests completion items at `(line, character)` and delivers them via [`LspUiMessage::Completions`].
    pub fn request_completion(
        &self,
        generation: u64,
        language: LanguageId,
        root_dir: PathBuf,
        path: PathBuf,
        line: u32,
        character: u32,
    ) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let failed = Arc::clone(&self.failed_languages);
        let tx = self.tx.clone();

        rt.spawn(async move {
            if !ensure_client(&clients, &failed, &tx, language, &root_dir).await {
                return;
            }
            let mut guard = clients.lock().await;
            let Some(client) = guard.get_mut(&language) else {
                return;
            };
            match client.completion(&path, line, character).await {
                Ok(items) => {
                    let _ = tx.send(LspUiMessage::Completions { generation, items });
                }
                Err(err) => {
                    let _ = tx.send(LspUiMessage::Status(err.to_string()));
                }
            }
        });
    }

    /// Requests go-to-definition locations at `(line, character)`.
    pub fn request_definition(
        &self,
        language: LanguageId,
        root_dir: PathBuf,
        path: PathBuf,
        line: u32,
        character: u32,
    ) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let failed = Arc::clone(&self.failed_languages);
        let tx = self.tx.clone();

        rt.spawn(async move {
            if !ensure_client(&clients, &failed, &tx, language, &root_dir).await {
                return;
            }
            let mut guard = clients.lock().await;
            let Some(client) = guard.get_mut(&language) else {
                return;
            };
            match client.goto_definition(&path, line, character).await {
                Ok(locations) => {
                    let _ = tx.send(LspUiMessage::Definitions { locations });
                }
                Err(err) => {
                    let _ = tx.send(LspUiMessage::Status(err.to_string()));
                }
            }
        });
    }

    /// Requests workspace rename edits at `(line, character)` -> `new_name`.
    pub fn request_rename(
        &self,
        language: LanguageId,
        root_dir: PathBuf,
        path: PathBuf,
        line: u32,
        character: u32,
        new_name: String,
    ) {
        let Some(rt) = self.runtime.clone() else {
            return;
        };
        let clients = Arc::clone(&self.clients);
        let failed = Arc::clone(&self.failed_languages);
        let tx = self.tx.clone();

        rt.spawn(async move {
            if !ensure_client(&clients, &failed, &tx, language, &root_dir).await {
                return;
            }
            let mut guard = clients.lock().await;
            let Some(client) = guard.get_mut(&language) else {
                return;
            };
            match client.rename(&path, line, character, &new_name).await {
                Ok(edits) => {
                    let _ = tx.send(LspUiMessage::RenameEdits { edits });
                }
                Err(err) => {
                    let _ = tx.send(LspUiMessage::Status(err.to_string()));
                }
            }
        });
    }
}

async fn ensure_client(
    clients: &Arc<AsyncMutex<HashMap<LanguageId, LspClient>>>,
    failed: &Arc<StdMutex<HashMap<LanguageId, String>>>,
    tx: &Sender<LspUiMessage>,
    language: LanguageId,
    root_dir: &Path,
) -> bool {
    {
        let guard = clients.lock().await;
        if guard.contains_key(&language) {
            return true;
        }
    }
    if let Ok(guard) = failed.lock()
        && guard.contains_key(&language)
    {
        return false;
    }

    let Some((program, args)) = LspClient::default_server_for_language(language) else {
        return false;
    };

    match LspClient::start_stdio(program, args, root_dir).await {
        Ok((client, mut events_rx)) => {
            let forward_tx = tx.clone();
            tokio::spawn(async move {
                while let Some(ev) = events_rx.recv().await {
                    let ui_msg = match ev {
                        LspEvent::Diagnostics { path, diagnostics } => {
                            LspUiMessage::Diagnostics { path, diagnostics }
                        }
                        LspEvent::Status(msg) => LspUiMessage::Status(msg),
                    };
                    if forward_tx.send(ui_msg).is_err() {
                        break;
                    }
                }
            });
            clients.lock().await.insert(language, client);
            let _ = tx.send(LspUiMessage::Status(format!("LSP connected: {program}")));
            true
        }
        Err(err) => {
            let msg = err.to_string();
            if let Ok(mut guard) = failed.lock() {
                guard.insert(language, msg.clone());
            }
            let _ = tx.send(LspUiMessage::Status(format!(
                "LSP ({program}) unavailable: {msg}"
            )));
            false
        }
    }
}
