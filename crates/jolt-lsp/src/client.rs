// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/LspClientImpl.kt
// - platform/lsp-impl/src/impl/LspDynamicCapabilities.kt
// - platform/lsp-impl/src/impl/LspRequestExecutorBase.kt
// - platform/lsp-impl/src/impl/LspServerNotificationsHandlerImpl.kt
// - platform/lsp-impl/src/impl/connector/Lsp4jServerConnector.kt
// - platform/lsp-impl/src/impl/documentSync/LspDocumentSyncManager.kt
// - platform/lsp/src/api/LspClientCapabilities.kt

//! One running server.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::marker::PhantomData;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::task::{Context, Poll};
use std::thread;
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use lsp_types::notification::{self, Notification};
use lsp_types::request::{self, Request};
use lsp_types::*;
use ropey::Rope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::documentation::{Documentation, DocumentationLayout};
use crate::documents::{Highlighting, OpenDocument};
use crate::process::{Connection, ServerCommand, terminate};
use crate::supposition::Supposed;
use crate::watched_files::{FileEvent, FileWatch};
use crate::workspace_edit::{ServerEdit, file_changes};
use crate::{path_to_uri, to_position, to_range, transport, uri_to_path};

/// The registry's `lsp.server.connect.timeout`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(100);
/// `gracefulShutdownAndExit`.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// `LspClientImpl.MAX_ERROR_OUTPUT_SIZE`.
const MAX_ERROR_OUTPUT: usize = 1024 * 1024;
/// JSON-RPC's `MethodNotFound`.
const METHOD_NOT_FOUND: i64 = -32601;

/// `LspServerState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Initializing,
    Running,
    ShutdownNormally,
    ShutdownUnexpectedly,
}

impl State {
    pub fn is_stopped(self) -> bool {
        matches!(self, State::ShutdownNormally | State::ShutdownUnexpectedly)
    }
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// The server's name for the user.
    pub name: String,
    pub command: ServerCommand,
    /// The folders it serves.
    pub roots: Vec<PathBuf>,
    pub initialization_options: Option<Value>,
    /// The settings that it may ask for, by their sections.
    pub configuration: Option<Value>,
    pub documentation_layout: DocumentationLayout,
    /// The `source`s of diagnostics that come from a check of the saved files: their places, and those
    /// of their fixes, are of the text last saved.
    pub saved_text_sources: Vec<String>,
    /// What the token of the progress of such a check starts with, if the server reports it.
    pub check_progress: Option<String>,
    /// See `Client::formats_after`.
    pub formats_on_typing: bool,
    /// Whether it knows the other of a source file and its header.
    pub switches_source_and_header: bool,
    /// The kinds of the actions that the server only gives a wider kind, each after what the `id` in the
    /// action's `data` starts with.
    pub action_kinds: Vec<(String, String)>,
}

/// `TextRangeAndMarkupContent`: what a server says about a part of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    pub range: Range<usize>,
    pub documentation: Documentation,
}

/// Work a server reports, such as indexing (`WorkDoneProgress`).
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub title: String,
    pub details: Option<String>,
    /// From 0 to 1; none if unknown.
    pub fraction: Option<f64>,
    /// Whether [`Client::cancel_progress`] can stop it.
    pub cancellable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Once it is [`State::Running`], open the files to sync.
    StateChanged(State),
    /// A file's diagnostics have changed.
    Diagnostics(PathBuf),
    /// Those that the server was asked for may be others now in any file (`workspace/diagnostic/refresh`).
    DiagnosticsOutdated,
    /// The progress with this token has changed, or ended.
    Progress(String, Option<Progress>),
    /// What names are may have changed in any file (`workspace/semanticTokens/refresh`).
    NamesChanged,
    /// The hints between characters may have changed in any file (`workspace/inlayHint/refresh`).
    HintsChanged,
    /// What there is to tell about the code may have changed in any file (`workspace/codeLens/refresh`).
    LensesChanged,
    /// A message for the user (`window/showMessage`).
    Message(MessageType, String),
    /// The server asks to change files (`workspace/applyEdit`): answer with
    /// [`Client::edit_applied`].
    ApplyEdit(ServerRequest, ServerEdit),
    /// The server asks to show something (`window/showDocument`): answer with [`Client::document_shown`].
    ShowDocument(ServerRequest, ShownDocument),
}

/// Which request to answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerRequest(Value);

/// What a server asks to show.
#[derive(Debug, Clone, PartialEq)]
pub enum ShownDocument {
    /// A web page, for the browser.
    Page(String),
    File {
        path: PathBuf,
        takes_focus: bool,
        selection: Option<lsp_types::Range>,
    },
}

/// Told what happens, on one of the client's threads.
pub type Handler = Box<dyn Fn(Event) + Send + Sync>;

/// Why a request has no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The server isn't running, or stopped before it answered.
    NotRunning,
    Server {
        code: i64,
        message: String,
    },
    /// The result isn't what the protocol says.
    Invalid(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NotRunning => write!(f, "the server is not running"),
            Failure::Server { code, message } => write!(f, "the server answered with an error: {message} ({code})"),
            Failure::Invalid(error) => write!(f, "the server's answer is not valid: {error}"),
        }
    }
}

impl std::error::Error for Failure {}

type Callback = Box<dyn FnOnce(Result<Value, Failure>) + Send>;

struct Inner {
    config: ServerConfig,
    handler: Handler,
    shared: Mutex<Shared>,
}

pub(crate) struct Shared {
    pub state: State,
    /// To the thread that writes to the server, so that a server that doesn't read can't block
    /// the caller. Without it nothing can be sent.
    outgoing: Option<mpsc::Sender<Value>>,
    process: Option<std::process::Child>,
    next_id: i64,
    pub pending: HashMap<i64, Callback>,
    pub capabilities: ServerCapabilities,
    /// `typeHierarchyProvider`, which `ServerCapabilities` lacks.
    type_hierarchy: bool,
    /// `serverInfo.version`.
    version: Option<String>,
    pub documents: HashMap<PathBuf, OpenDocument>,
    /// The text that the server has for now in place of one of them.
    pub supposed: Option<Supposed>,
    pub last_supposed: i32,
    /// The diagnostics last sent of each file that has any, open or not.
    published: HashMap<PathBuf, Vec<Diagnostic>>,
    /// By the token as text, with the token as the server sent it.
    progress: HashMap<String, (NumberOrString, Progress)>,
    /// By the registration's id (`LspDynamicCapabilities`).
    watches: HashMap<String, Vec<FileWatch>>,
    error_output: String,
}

/// A server and the connection to it (`LspClientImpl`). Clones are for the same server. It runs
/// until [`Client::stop`].
#[derive(Clone)]
pub struct Client(Arc<Inner>, pub(crate) Option<i32>);

impl Client {
    /// Starts the server in the background. It runs the project's code, more or less, so only for
    /// a project the user trusts.
    pub fn start(config: ServerConfig, handler: Handler) -> Self {
        let command = config.command.clone();
        Self::connect(config, handler, move || command.connect())
    }

    fn connect(config: ServerConfig, handler: Handler, connect: impl FnOnce() -> std::io::Result<Connection> + Send + 'static) -> Self {
        let shared = Shared {
            state: State::Initializing,
            outgoing: None,
            process: None,
            next_id: 0,
            pending: HashMap::new(),
            capabilities: ServerCapabilities::default(),
            type_hierarchy: false,
            version: None,
            documents: HashMap::new(),
            supposed: None,
            last_supposed: 0,
            published: HashMap::new(),
            progress: HashMap::new(),
            watches: HashMap::new(),
            error_output: String::new(),
        };
        let client = Self(Arc::new(Inner { config, handler, shared: Mutex::new(shared) }), None);
        let this = client.clone();
        thread::spawn(move || this.run(connect));
        client
    }

    pub fn config(&self) -> &ServerConfig {
        &self.0.config
    }

    pub fn state(&self) -> State {
        self.lock().state
    }

    /// The server's process, while it runs.
    pub fn process(&self) -> Option<u32> {
        self.lock().process.as_ref().map(|process| process.id())
    }

    /// What the server can do; nothing before it runs.
    pub fn capabilities(&self) -> ServerCapabilities {
        self.lock().capabilities.clone()
    }

    pub(crate) fn has_type_hierarchy(&self) -> bool {
        self.lock().type_hierarchy
    }

    /// The server's version, if it says so once it runs.
    pub fn server_version(&self) -> Option<String> {
        self.lock().version.clone()
    }

    /// The end of what the server wrote to its error stream, and why it stopped.
    pub fn error_output(&self) -> String {
        self.lock().error_output.clone()
    }

    /// The work the server is busy with.
    pub fn progress(&self) -> Vec<Progress> {
        self.lock().progress.values().map(|(_, progress)| progress.clone()).collect()
    }

    /// Asks the server to stop the work with this token (`window/workDoneProgress/cancel`).
    pub fn cancel_progress(&self, token: &str) {
        let token = self.lock().progress.get(token).map(|(token, _)| token.clone());
        if let Some(token) = token {
            self.notify::<notification::WorkDoneProgressCancel>(WorkDoneProgressCancelParams { token });
        }
    }

    /// Sends a request. Dropping the response before it arrives cancels it.
    pub fn request<R: Request>(&self, params: R::Params) -> Response<R> {
        let (sender, receiver) = oneshot::channel();
        let callback: Callback = Box::new(move |result| drop(sender.send(result)));
        let mut shared = self.lock();
        let can_be_sent = shared.state == State::Running && self.use_text(&mut shared);
        let id = if can_be_sent { shared.request(R::METHOD, to_value(params), callback) } else { None };
        if let (Some(id), Some(_), Some(supposed)) = (id, self.1, &mut shared.supposed) {
            supposed.requests.push(id);
        }
        Response { id, receiver, client: Arc::downgrade(&self.0), result: PhantomData }
    }

    pub fn notify<N: Notification>(&self, params: N::Params) {
        let mut shared = self.lock();
        if shared.state == State::Running && self.use_text(&mut shared) {
            shared.notify::<N>(params);
        }
    }

    /// Opens a file in the server (`didOpen`). Does nothing before the server runs: open the files
    /// again then.
    pub fn open(&self, path: &Path, language_id: &str, text: &Rope) {
        let Some(uri) = uri_of(path) else { return };
        let mut shared = self.lock();
        if shared.state != State::Running || shared.documents.contains_key(path) {
            return;
        }
        self.use_text(&mut shared);
        let document = OpenDocument::new(text.clone());
        let item = TextDocumentItem::new(uri, language_id.to_string(), document.version, text.to_string());
        shared.documents.insert(path.to_path_buf(), document);
        shared.notify::<notification::DidOpenTextDocument>(DidOpenTextDocumentParams { text_document: item });
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.lock().documents.contains_key(path)
    }

    /// Replaces the characters `range` of an open file with `text` (`didChange`). Call it for every
    /// change, in order.
    pub fn change(&self, path: &Path, range: Range<usize>, text: &str) {
        let mut shared = self.lock();
        self.use_text(&mut shared);
        let Some(document) = shared.documents.get_mut(path) else { return };
        let (change, undid_fix) = document.change(range, text);
        shared.tell_change(path, change, &shared.documents[path]);
        drop(shared);
        if undid_fix {
            self.emit(Event::Diagnostics(path.to_path_buf()));
        }
    }

    /// Tells the server that an open file was saved (`didSave`), if it asked for that.
    pub fn save(&self, path: &Path) {
        let Some(uri) = uri_of(path) else { return };
        let mut shared = self.lock();
        self.use_text(&mut shared);
        if let Some(document) = shared.documents.get_mut(path) {
            document.saved();
        }
        let (Some(include_text), Some(document)) = (shared.save_includes_text(), shared.documents.get(path)) else { return };
        let text = include_text.then(|| document.text.to_string());
        let params = DidSaveTextDocumentParams { text_document: TextDocumentIdentifier::new(uri), text };
        shared.notify::<notification::DidSaveTextDocument>(params);
    }

    pub fn close(&self, path: &Path) {
        let Some(uri) = uri_of(path) else { return };
        let mut shared = self.lock();
        self.use_text(&mut shared);
        if shared.documents.remove(path).is_some() {
            let params = DidCloseTextDocumentParams { text_document: TextDocumentIdentifier::new(uri) };
            shared.notify::<notification::DidCloseTextDocument>(params);
        }
    }

    /// An open file's diagnostics, at offsets in its current text.
    pub fn diagnostics(&self, path: &Path) -> Vec<Highlighting<Diagnostic>> {
        self.document(&self.lock(), path).map(OpenDocument::unsolved).unwrap_or_default()
    }

    /// The diagnostics of every file that has any, open or not: an open file's at places in its
    /// current text.
    pub fn published(&self) -> Vec<(PathBuf, Vec<Diagnostic>)> {
        let shared = self.lock();
        let of = |(path, sent): (&PathBuf, &Vec<Diagnostic>)| {
            let found = match shared.documents.get(path) {
                Some(document) => document.unsolved().into_iter().map(|found| document.at_its_place(found)).collect(),
                None => sent.clone(),
            };
            (path.clone(), found)
        };
        let mut found: Vec<_> = shared.published.iter().map(of).collect();
        // Those of a file that the server was asked for go with its closing.
        let pulled =
            shared.documents.iter().filter(|(path, document)| !document.pulled.is_empty() && !shared.published.contains_key(*path));
        found.extend(
            pulled.map(|(path, document)| {
                (path.clone(), document.unsolved().into_iter().map(|found| document.at_its_place(found)).collect())
            }),
        );
        found
    }

    /// Asks for what the server tells of a place (`textDocument/hover`), if it has any to give (`supportsHover`).
    fn hover_at(&self, path: &Path, position: Position) -> Option<impl Future<Output = Option<lsp_types::Hover>> + Send + use<>> {
        let uri = uri_of(path)?;
        if matches!(self.lock().capabilities.hover_provider.as_ref()?, HoverProviderCapability::Simple(false)) {
            return None;
        }
        let response = self.request::<request::HoverRequest>(HoverParams {
            text_document_position_params: TextDocumentPositionParams::new(TextDocumentIdentifier::new(uri), position),
            work_done_progress_params: WorkDoneProgressParams::default(),
        });
        Some(async move { response.await.inspect_err(|error| log::debug!("hover: {error:?}")).ok()? })
    }

    /// The documentation of what is at a place in a file, which needn't be open.
    pub fn documentation_at(&self, path: &Path, position: Position) -> Option<impl Future<Output = Option<Documentation>> + Send + use<>> {
        let (response, layout) = (self.hover_at(path, position)?, self.0.config.documentation_layout);
        Some(async move { Some(Documentation::new(response.await?.contents, layout)).filter(|found| !found.is_empty()) })
    }

    /// Asks for the documentation of what is at `offset` in an open file.
    pub fn hover(&self, path: &Path, offset: usize) -> Option<impl Future<Output = Option<Hover>> + Send + use<>> {
        let position = {
            let shared = self.lock();
            let text = &self.document(&shared, path)?.text;
            to_position(text, offset.min(text.len_chars()))
        };
        let response = self.hover_at(path, position)?;
        let sent_to = self.clone();
        let path = path.to_path_buf();
        Some(async move {
            let hover = response.await?;
            let documentation = Documentation::new(hover.contents, sent_to.0.config.documentation_layout);
            let shared = sent_to.lock();
            let text = &sent_to.document(&shared, &path)?.text;
            // Without a range, the hover is of the place asked about.
            let range = hover.range.and_then(|range| to_range(text, range)).filter(|range| !range.is_empty()).unwrap_or(offset..offset);
            (!documentation.is_empty()).then_some(Hover { range, documentation })
        })
    }

    /// An open file's text as the server knows it.
    pub fn text(&self, path: &Path) -> Option<Rope> {
        self.document(&self.lock(), path).map(|document| document.text.clone())
    }

    /// The version of an open file's text (`getDocumentVersion`).
    pub fn version(&self, path: &Path) -> Option<i32> {
        self.document(&self.lock(), path).map(|document| document.version)
    }

    /// A fix has changed files, of which `path` had the text `before`. If its problem is of a check of the saved files, it
    /// is gone with that, or else it would stay until the next save.
    pub fn problem_solved(&self, path: &Path, problem: Diagnostic, before: Rope) {
        if let Some(document) = self.lock().documents.get_mut(path) {
            document.solved(problem, before);
        }
        self.emit(Event::Diagnostics(path.to_path_buf()));
    }

    /// Tells what an open file has on the disk, where it isn't what was opened or last saved.
    pub fn set_saved_text(&self, path: &Path, text: Rope) {
        if let Some(document) = self.lock().documents.get_mut(path) {
            document.set_saved_text(text);
        }
    }

    pub(crate) fn with_document<T>(&self, path: &Path, read: impl FnOnce(&OpenDocument) -> T) -> Option<T> {
        self.document(&self.lock(), path).map(read)
    }

    pub(crate) fn saved_text_sources(&self) -> &[String] {
        &self.0.config.saved_text_sources
    }

    /// Tells the server about those of the changes on the disk that it wants to know of
    /// (`processFileEvents`).
    pub fn files_changed(&self, events: &[FileEvent]) {
        let shared = self.lock();
        let watches: Vec<&FileWatch> = shared.watches.values().flatten().collect();
        let wanted = events.iter().filter(|event| watches.iter().any(|watch| watch.wants(event)));
        let changes: Vec<_> = wanted.filter_map(|event| Some(lsp_types::FileEvent::new(uri_of(&event.path)?, event.kind))).collect();
        if !changes.is_empty() && shared.state == State::Running {
            shared.notify::<notification::DidChangeWatchedFiles>(DidChangeWatchedFilesParams { changes });
        }
    }

    /// Tells the server whether its edit was made, or why not.
    pub fn edit_applied(&self, request: ServerRequest, result: Result<(), String>) {
        let answer = ApplyWorkspaceEditResponse { applied: result.is_ok(), failure_reason: result.err(), failed_change: None };
        self.lock().send(json!({"jsonrpc": "2.0", "id": request.0, "result": to_value(answer)}));
    }

    /// Tells the server whether what it asked to show is there now.
    pub fn document_shown(&self, request: ServerRequest, success: bool) {
        self.lock().send(json!({"jsonrpc": "2.0", "id": request.0, "result": to_value(ShowDocumentResult { success })}));
    }

    /// Stops the server in the background: asks it to, and kills it if it doesn't.
    pub fn stop(&self) {
        let running = self.state() == State::Running;
        if !self.set_stopped(State::ShutdownNormally) {
            return;
        }
        let this = self.clone();
        thread::spawn(move || {
            if running {
                let (sender, receiver) = mpsc::channel();
                let answered = Box::new(move |_| {
                    let _ = sender.send(());
                });
                let sent = this.lock().request(request::Shutdown::METHOD, Value::Null, answered);
                if sent.is_some() && receiver.recv_timeout(SHUTDOWN_TIMEOUT).is_err() {
                    log::warn!("{this}: no answer to `shutdown`");
                }
                this.lock().notify::<notification::Exit>(());
            }
            this.disconnect();
        });
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn shared(&self) -> MutexGuard<'_, Shared> {
        self.lock()
    }

    /// The same server, for questions about the supposed text of this version.
    pub(crate) fn within(&self, supposed: Option<i32>) -> Self {
        Self(self.0.clone(), supposed)
    }

    pub(crate) fn emit(&self, event: Event) {
        (self.0.handler)(event);
    }

    /// Connects, then reads messages until the connection ends.
    fn run(self, connect: impl FnOnce() -> std::io::Result<Connection>) {
        let start = Instant::now();
        let Connection { mut input, output, errors, process } = match connect() {
            Ok(connection) => connection,
            Err(error) => return self.fail(&format!("The server did not start: {error}")),
        };
        let (outgoing, messages) = mpsc::channel::<Value>();
        thread::spawn(move || {
            for message in messages {
                if transport::write(&mut input, &message).is_err() {
                    // The reader finds out that the server is gone.
                    break;
                }
            }
        });
        let stopped = {
            let mut shared = self.lock();
            shared.outgoing = Some(outgoing);
            shared.process = process;
            shared.state.is_stopped()
        };
        if stopped {
            return self.disconnect();
        }

        let this = self.clone();
        thread::spawn(move || {
            let mut errors = BufReader::new(errors);
            let mut line = Vec::new();
            while errors.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
                let text = String::from_utf8_lossy(&line);
                log::info!("{this}: {}", text.trim_end());
                this.lock().append_error_output(&text);
                line.clear();
            }
        });

        let this = self.clone();
        thread::spawn(move || {
            let mut output = BufReader::new(output);
            let error = loop {
                match transport::read(&mut output) {
                    Ok(Some(message)) => this.received(message),
                    Ok(None) => break "The server closed the connection".to_string(),
                    Err(error) => break format!("The connection to the server failed: {error}"),
                }
            };
            this.fail(&error);
        });

        let (sender, receiver) = mpsc::channel();
        let this = self.clone();
        // On the reader's thread, so that the server's next messages find it running.
        let initialized = Box::new(move |result: Result<Value, Failure>| {
            let type_hierarchy = result
                .as_ref()
                .is_ok_and(|result| !matches!(result["capabilities"]["typeHierarchyProvider"], Value::Null | Value::Bool(false)));
            let result = result.and_then(from_value::<InitializeResult>);
            this.lock().type_hierarchy = type_hierarchy;
            drop(sender.send(result.map(|result| this.initialized(result, start.elapsed()))));
        });
        let mut params = to_value(self.initialize_params());
        crate::pulled_diagnostics::add_capabilities(&mut params["capabilities"]);
        self.lock().request(request::Initialize::METHOD, params, initialized);
        match receiver.recv_timeout(CONNECT_TIMEOUT) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.fail(&format!("The server failed to initialize: {error}")),
            Err(_) => self.fail("The server did not initialize in time"),
        }
    }

    fn initialized(&self, result: InitializeResult, elapsed: Duration) {
        {
            let mut shared = self.lock();
            if shared.state != State::Initializing {
                return;
            }
            shared.state = State::Running;
            shared.capabilities = result.capabilities;
            shared.version = result.server_info.as_ref().and_then(|info| info.version.clone());
            shared.notify::<notification::Initialized>(InitializedParams {});
            // Some servers ask for their settings, others wait until they are told, and a few do both.
            if let Some(settings) = self.0.config.configuration.clone() {
                shared.notify::<notification::DidChangeConfiguration>(DidChangeConfigurationParams { settings });
            }
        }
        let version = result.server_info.map(|info| format!("{} {}", info.name, info.version.unwrap_or_default()));
        log::info!("{self}: initialized in {elapsed:.3?} ({})", version.unwrap_or_default().trim_end());
        self.emit(Event::StateChanged(State::Running));
    }

    fn initialize_params(&self) -> InitializeParams {
        #[allow(deprecated)]
        InitializeParams {
            process_id: Some(std::process::id()),
            // Some old servers know only this one.
            root_uri: self.0.config.roots.first().filter(|_| self.0.config.roots.len() == 1).and_then(|root| uri_of(root)),
            initialization_options: self.0.config.initialization_options.clone(),
            capabilities: client_capabilities(),
            workspace_folders: Some(self.workspace_folders()),
            client_info: Some(ClientInfo { name: "Jolt".into(), version: Some(env!("CARGO_PKG_VERSION").into()) }),
            ..InitializeParams::default()
        }
    }

    fn workspace_folders(&self) -> Vec<WorkspaceFolder> {
        let folder = |root: &PathBuf| {
            let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
            Some(WorkspaceFolder { uri: uri_of(root)?, name })
        };
        self.0.config.roots.iter().filter_map(folder).collect()
    }

    /// Ends in `ShutdownUnexpectedly`, unless it has stopped already.
    fn fail(&self, error: &str) {
        if self.set_stopped(State::ShutdownUnexpectedly) {
            log::warn!("{self}: {error}");
            self.lock().append_error_output(error);
            self.disconnect();
        } else {
            // It was being stopped, and won't answer `shutdown` any more.
            let pending = std::mem::take(&mut self.lock().pending);
            pending.into_values().for_each(|callback| callback(Err(Failure::NotRunning)));
        }
    }

    /// Whether this stopped it (`ensureServerStopped`).
    fn set_stopped(&self, state: State) -> bool {
        let (pending, progress) = {
            let mut shared = self.lock();
            if shared.state.is_stopped() {
                return false;
            }
            shared.state = state;
            shared.supposed = None;
            shared.documents.clear();
            (std::mem::take(&mut shared.pending), std::mem::take(&mut shared.progress))
        };
        pending.into_values().for_each(|callback| callback(Err(Failure::NotRunning)));
        progress.into_keys().for_each(|token| self.emit(Event::Progress(token, None)));
        self.emit(Event::StateChanged(state));
        true
    }

    fn disconnect(&self) {
        let process = {
            let mut shared = self.lock();
            // Ends the writer, which closes the server's input.
            shared.outgoing = None;
            shared.process.take()
        };
        if let Some(process) = process {
            terminate(process);
        }
    }

    fn received(&self, mut message: Value) {
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).map(str::to_string);
        let mut params = message.get_mut("params").map(Value::take).unwrap_or_default();
        match (method, id) {
            (Some(method), Some(id)) if method == request::ApplyWorkspaceEdit::METHOD => {
                let request = ServerRequest(id);
                let label = params.get("label").and_then(Value::as_str).map(str::to_string);
                match file_changes(params.get_mut("edit").map(Value::take).unwrap_or_default()) {
                    Ok(changes) => self.emit(Event::ApplyEdit(request, ServerEdit { label, changes })),
                    Err(error) => self.edit_applied(request, Err(error)),
                }
            }
            (Some(method), Some(id)) if method == request::ShowDocument::METHOD => {
                let request = ServerRequest(id);
                // `showDocument`.
                let shown = from_value::<ShowDocumentParams>(params).ok().and_then(|params| {
                    let uri = params.uri.as_str();
                    if uri.starts_with("http://") || uri.starts_with("https://") {
                        return Some(ShownDocument::Page(uri.to_owned()));
                    }
                    // yaml-language-server's name for a schema from the web, which it expects the editor to fetch. It has the whole
                    // address again after a `#`.
                    if let Some(address) = uri.strip_prefix("json-schema://").and_then(|address| address.split('#').next()) {
                        return Some(ShownDocument::Page(format!("https://{address}")));
                    }
                    let path = crate::uri_to_path(&params.uri)?;
                    Some(ShownDocument::File { path, takes_focus: params.take_focus != Some(false), selection: params.selection })
                });
                match shown {
                    Some(shown) => self.emit(Event::ShowDocument(request, shown)),
                    None => self.document_shown(request, false),
                }
            }
            (Some(method), Some(id)) => {
                let answer = match self.answer(&method, params) {
                    Some(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    None => {
                        let error = json!({"code": METHOD_NOT_FOUND, "message": format!("Jolt does not support {method}")});
                        json!({"jsonrpc": "2.0", "id": id, "error": error})
                    }
                };
                self.lock().send(answer);
            }
            (Some(method), None) => self.notified(&method, params),
            (None, id) => {
                let callback = id.as_ref().and_then(Value::as_i64).and_then(|id| self.lock().pending.remove(&id));
                // A canceled request has none.
                let Some(callback) = callback else { return };
                callback(match message.get("error").filter(|error| !error.is_null()) {
                    Some(error) => Err(Failure::Server {
                        code: error.get("code").and_then(Value::as_i64).unwrap_or_default(),
                        message: error.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
                    }),
                    None => Ok(message.get_mut("result").map(Value::take).unwrap_or_default()),
                });
            }
        }
    }

    /// The result of a request from the server; none for one that isn't supported.
    fn answer(&self, method: &str, params: Value) -> Option<Value> {
        match method {
            request::WorkspaceConfiguration::METHOD => {
                let params: ConfigurationParams = from_value(params).ok()?;
                let configuration = self.0.config.configuration.as_ref();
                let settings = params.items.iter().map(|item| match (configuration, item.section.as_deref()) {
                    (Some(configuration), Some(section)) => settings_of(configuration, section),
                    (Some(configuration), None) => configuration.clone(),
                    (None, _) => Value::Null,
                });
                Some(settings.collect())
            }
            request::WorkspaceFoldersRequest::METHOD => Some(to_value(self.workspace_folders())),
            request::WorkDoneProgressCreate::METHOD => Some(Value::Null),
            request::RegisterCapability::METHOD => {
                let params: RegistrationParams = from_value(params).ok()?;
                for registration in params.registrations {
                    if registration.method == notification::DidChangeWatchedFiles::METHOD
                        && let Some(options) = registration.register_options.and_then(|options| from_value(options).ok())
                    {
                        self.lock().watches.insert(registration.id, FileWatch::all(options));
                    }
                }
                Some(Value::Null)
            }
            request::UnregisterCapability::METHOD => {
                let params: UnregistrationParams = from_value(params).ok()?;
                let mut shared = self.lock();
                params.unregisterations.iter().for_each(|registration| drop(shared.watches.remove(&registration.id)));
                Some(Value::Null)
            }
            request::SemanticTokensRefresh::METHOD => {
                self.emit(Event::NamesChanged);
                Some(Value::Null)
            }
            request::WorkspaceDiagnosticRefresh::METHOD => {
                self.emit(Event::DiagnosticsOutdated);
                Some(Value::Null)
            }
            request::InlayHintRefreshRequest::METHOD => {
                self.emit(Event::HintsChanged);
                Some(Value::Null)
            }
            request::CodeLensRefresh::METHOD => {
                self.emit(Event::LensesChanged);
                Some(Value::Null)
            }
            request::ShowMessageRequest::METHOD => {
                let params: ShowMessageRequestParams = from_value(params).ok()?;
                self.emit(Event::Message(params.typ, params.message));
                Some(Value::Null)
            }
            _ => None,
        }
    }

    fn notified(&self, method: &str, params: Value) {
        match method {
            notification::PublishDiagnostics::METHOD => self.parsed(params, |params: PublishDiagnosticsParams| {
                let Some(path) = uri_to_path(&params.uri) else { return };
                let mut shared = self.lock();
                if shared.is_supposed(&path, params.version) {
                    return;
                }
                let check = self.0.config.check_progress.as_deref();
                let checking = check.is_some_and(|check| shared.progress.keys().any(|token| token.starts_with(check)));
                let before = if params.diagnostics.is_empty() {
                    shared.published.remove(&path)
                } else {
                    shared.published.insert(path.clone(), params.diagnostics.clone())
                };
                let taken = match shared.documents.get_mut(&path) {
                    Some(document) => {
                        document.diagnostics_received(params.version, params.diagnostics, self.saved_text_sources(), checking)
                    }
                    None => before.as_ref() != shared.published.get(&path),
                };
                drop(shared);
                if taken {
                    self.emit(Event::Diagnostics(path));
                }
            }),
            notification::Progress::METHOD => self.parsed(params, |params: ProgressParams| self.progressed(params)),
            notification::ShowMessage::METHOD => {
                self.parsed(params, |params: ShowMessageParams| self.emit(Event::Message(params.typ, params.message)))
            }
            notification::LogMessage::METHOD => {
                self.parsed(params, |params: LogMessageParams| log::info!("{self}: {:?}: {}", params.typ, params.message))
            }
            // The protocol lets both sides ignore what starts with `$/`.
            _ => log::debug!("{self}: ignored {method}"),
        }
    }

    fn parsed<T: DeserializeOwned>(&self, params: Value, handle: impl FnOnce(T)) {
        match from_value(params) {
            Ok(params) => handle(params),
            Err(error) => log::warn!("{self}: {error}"),
        }
    }

    /// `notifyProgress`.
    fn progressed(&self, params: ProgressParams) {
        let token = match &params.token {
            NumberOrString::Number(token) => token.to_string(),
            NumberOrString::String(token) => token.clone(),
        };
        let ProgressParamsValue::WorkDone(value) = params.value;
        let fraction = |percentage: Option<u32>| percentage.map(|percentage| (f64::from(percentage) / 100.).clamp(0., 1.));
        let mut shared = self.lock();
        if shared.state.is_stopped() {
            return;
        }
        let progress = match value {
            WorkDoneProgress::Begin(begin) => Some(Progress {
                title: begin.title,
                details: begin.message,
                fraction: fraction(begin.percentage),
                cancellable: begin.cancellable.unwrap_or(false),
            }),
            WorkDoneProgress::Report(report) => {
                let Some((_, current)) = shared.progress.get(&token) else { return };
                Some(Progress {
                    title: current.title.clone(),
                    details: report.message.or_else(|| current.details.clone()),
                    fraction: fraction(report.percentage).or(current.fraction),
                    cancellable: current.cancellable,
                })
            }
            WorkDoneProgress::End(_) => None,
        };
        match &progress {
            Some(progress) => drop(shared.progress.insert(token.clone(), (params.token, progress.clone()))),
            None => drop(shared.progress.remove(&token)),
        }
        let check = self.0.config.check_progress.as_deref();
        let is_check = |token: &str| check.is_some_and(|check| token.starts_with(check));
        let mut changed = Vec::new();
        if progress.is_none() && is_check(&token) && !shared.progress.keys().any(|token| is_check(token)) {
            changed.extend(shared.documents.iter_mut().filter_map(|(path, document)| document.check_ended().then(|| path.clone())));
        }
        drop(shared);
        self.emit(Event::Progress(token, progress));
        changed.into_iter().for_each(|path| self.emit(Event::Diagnostics(path)));
    }
}

impl std::fmt::Display for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LSP server {}", self.0.config.name)
    }
}

impl Shared {
    fn send(&self, message: Value) -> bool {
        self.outgoing.as_ref().is_some_and(|outgoing| outgoing.send(message).is_ok())
    }

    /// The request's ID, if it was sent; else the callback has been told.
    fn request(&mut self, method: &str, params: Value, callback: Callback) -> Option<i64> {
        let id = self.next_id;
        self.next_id += 1;
        if !self.send(message(json!({"jsonrpc": "2.0", "id": id, "method": method}), params)) {
            callback(Err(Failure::NotRunning));
            return None;
        }
        self.pending.insert(id, callback);
        Some(id)
    }

    pub(crate) fn notify<N: Notification>(&self, params: N::Params) {
        self.send(message(json!({"jsonrpc": "2.0", "method": N::METHOD}), to_value(params)));
    }

    /// `textDocumentSyncKind`.
    pub(crate) fn sync_kind(&self) -> TextDocumentSyncKind {
        match &self.capabilities.text_document_sync {
            Some(TextDocumentSyncCapability::Kind(kind)) => *kind,
            Some(TextDocumentSyncCapability::Options(options)) => options.change.unwrap_or(TextDocumentSyncKind::NONE),
            None => TextDocumentSyncKind::NONE,
        }
    }

    /// `getDidSaveOptions`: whether `didSave` has the text; none if the server doesn't want it.
    fn save_includes_text(&self) -> Option<bool> {
        let options = match self.capabilities.text_document_sync.as_ref()? {
            TextDocumentSyncCapability::Options(options) => options,
            // The protocol doesn't say; VS Code sends it.
            TextDocumentSyncCapability::Kind(kind) => return (*kind != TextDocumentSyncKind::NONE).then_some(false),
        };
        match options.save.as_ref()? {
            TextDocumentSyncSaveOptions::Supported(supported) => supported.then_some(false),
            TextDocumentSyncSaveOptions::SaveOptions(options) => Some(options.include_text.unwrap_or(false)),
        }
    }

    /// `appendServerErrorOutput`: keeps the end.
    fn append_error_output(&mut self, text: &str) {
        self.error_output.push_str(text);
        let extra = self.error_output.len().saturating_sub(MAX_ERROR_OUTPUT);
        if extra > 0 {
            let cut = self.error_output.ceil_char_boundary(extra);
            self.error_output.drain(..cut);
        }
    }
}

/// A request's result, once it arrives.
#[must_use = "dropping the response cancels the request"]
pub struct Response<R: Request> {
    id: Option<i64>,
    receiver: oneshot::Receiver<Result<Value, Failure>>,
    client: Weak<Inner>,
    result: PhantomData<fn() -> R>,
}

impl<R: Request> Future for Response<R> {
    type Output = Result<R::Result, Failure>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.receiver).poll(cx).map(|result| result.unwrap_or(Err(Failure::NotRunning)).and_then(from_value))
    }
}

impl<R: Request> Drop for Response<R> {
    fn drop(&mut self) {
        let (Some(id), Some(inner)) = (self.id, self.client.upgrade()) else { return };
        let client = Client(inner, None);
        let mut shared = client.lock();
        let canceled = shared.pending.remove(&id);
        if canceled.is_some() {
            shared.notify::<notification::Cancel>(CancelParams { id: NumberOrString::Number(id as i32) });
        }
    }
}

fn message(mut message: Value, params: Value) -> Value {
    // JSON-RPC allows no `null` parameters.
    if !params.is_null() {
        message["params"] = params;
    }
    message
}

/// The settings of a section, which is a name or, with dots, a way through nested ones; null if there are none.
fn settings_of(configuration: &Value, section: &str) -> Value {
    let whole = configuration.get(section);
    whole.or_else(|| section.split('.').try_fold(configuration, |settings, name| settings.get(name))).cloned().unwrap_or_default()
}

pub(crate) fn uri_of(path: &Path) -> Option<Uri> {
    path_to_uri(path).inspect_err(|error| log::warn!("{error:#}")).ok()
}

fn to_value(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("LSP's types have string keys")
}

fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Failure> {
    serde_json::from_value(value).map_err(|error| Failure::Invalid(error.to_string()))
}

/// `createClientCapabilities`, for what Jolt has so far: servers act on what they read here.
fn client_capabilities() -> ClientCapabilities {
    let link_support = GotoCapability { dynamic_registration: Some(false), link_support: Some(true) };
    ClientCapabilities {
        workspace: Some(WorkspaceClientCapabilities {
            configuration: Some(true),
            workspace_folders: Some(true),
            apply_edit: Some(true),
            file_operations: Some(WorkspaceFileOperationsClientCapabilities {
                dynamic_registration: Some(false),
                will_rename: Some(true),
                ..WorkspaceFileOperationsClientCapabilities::default()
            }),
            did_change_watched_files: Some(DidChangeWatchedFilesClientCapabilities {
                dynamic_registration: Some(true),
                relative_pattern_support: Some(true),
            }),
            symbol: Some(WorkspaceSymbolClientCapabilities {
                symbol_kind: Some(SymbolKindCapability { value_set: Some(crate::workspace_symbols::KINDS.to_vec()) }),
                tag_support: Some(TagSupport { value_set: vec![SymbolTag::DEPRECATED] }),
                ..WorkspaceSymbolClientCapabilities::default()
            }),
            semantic_tokens: Some(SemanticTokensWorkspaceClientCapabilities { refresh_support: Some(true) }),
            inlay_hint: Some(InlayHintWorkspaceClientCapabilities { refresh_support: Some(true) }),
            code_lens: Some(CodeLensWorkspaceClientCapabilities { refresh_support: Some(true) }),
            workspace_edit: Some(WorkspaceEditClientCapabilities {
                document_changes: Some(true),
                resource_operations: Some(vec![
                    ResourceOperationKind::Create,
                    ResourceOperationKind::Rename,
                    ResourceOperationKind::Delete,
                ]),
                failure_handling: Some(FailureHandlingKind::Abort),
                ..WorkspaceEditClientCapabilities::default()
            }),
            ..WorkspaceClientCapabilities::default()
        }),
        text_document: Some(TextDocumentClientCapabilities {
            synchronization: Some(TextDocumentSyncClientCapabilities {
                dynamic_registration: Some(false),
                will_save: Some(false),
                will_save_wait_until: Some(false),
                did_save: Some(true),
            }),
            publish_diagnostics: Some(PublishDiagnosticsClientCapabilities {
                related_information: Some(true),
                tag_support: Some(TagSupport { value_set: vec![DiagnosticTag::UNNECESSARY, DiagnosticTag::DEPRECATED] }),
                version_support: Some(true),
                code_description_support: Some(true),
                data_support: Some(true),
            }),
            completion: Some(crate::completion::capabilities()),
            signature_help: Some(crate::signature_help::capabilities()),
            definition: Some(link_support),
            type_definition: Some(link_support),
            implementation: Some(link_support),
            references: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            document_highlight: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            document_symbol: Some(crate::document_symbols::capabilities()),
            document_link: Some(crate::document_links::capabilities()),
            color_provider: Some(DocumentColorClientCapabilities { dynamic_registration: Some(false) }),
            hover: Some(HoverClientCapabilities {
                dynamic_registration: Some(false),
                content_format: Some(vec![MarkupKind::Markdown, MarkupKind::PlainText]),
            }),
            code_action: Some(CodeActionClientCapabilities {
                dynamic_registration: Some(false),
                code_action_literal_support: Some(CodeActionLiteralSupport {
                    code_action_kind: CodeActionKindLiteralSupport {
                        value_set: [
                            CodeActionKind::EMPTY,
                            CodeActionKind::QUICKFIX,
                            CodeActionKind::REFACTOR,
                            CodeActionKind::REFACTOR_EXTRACT,
                            CodeActionKind::REFACTOR_INLINE,
                            CodeActionKind::REFACTOR_REWRITE,
                            CodeActionKind::SOURCE,
                        ]
                        .map(|kind| kind.as_str().to_string())
                        .to_vec(),
                    },
                }),
                is_preferred_support: Some(true),
                disabled_support: Some(true),
                data_support: Some(true),
                resolve_support: Some(CodeActionCapabilityResolveSupport { properties: vec!["edit".into(), "command".into()] }),
                honors_change_annotations: Some(false),
            }),
            semantic_tokens: Some(crate::semantic_tokens::capabilities()),
            inlay_hint: Some(crate::inlay_hints::capabilities()),
            code_lens: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            folding_range: Some(crate::folding_ranges::capabilities()),
            call_hierarchy: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            type_hierarchy: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            range_formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            on_type_formatting: Some(DynamicRegistrationClientCapabilities { dynamic_registration: Some(false) }),
            rename: Some(RenameClientCapabilities {
                dynamic_registration: Some(false),
                prepare_support: Some(true),
                prepare_support_default_behavior: Some(PrepareSupportDefaultBehavior::IDENTIFIER),
                honors_change_annotations: Some(false),
            }),
            ..TextDocumentClientCapabilities::default()
        }),
        window: Some(WindowClientCapabilities {
            work_done_progress: Some(true),
            show_document: Some(ShowDocumentClientCapabilities { support: true }),
            ..WindowClientCapabilities::default()
        }),
        general: Some(GeneralClientCapabilities {
            position_encodings: Some(vec![PositionEncodingKind::UTF16]),
            ..GeneralClientCapabilities::default()
        }),
        // rust-analyzer's own: edits that are snippets, and the commands it may use, without which it tells nothing about code.
        experimental: Some(json!({
            "snippetTextEdit": true,
            "commands": {"commands": [crate::code_lens::SHOW_REFERENCES, crate::code_lens::GO_TO_LOCATION]},
        })),
        ..ClientCapabilities::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;
    use std::io::{PipeWriter, empty, pipe};

    const WAIT: Duration = Duration::from_secs(10);

    /// The server's end of a connection.
    struct Server {
        /// What the client sends. A thread reads it, so that a message that doesn't come fails the test.
        input: mpsc::Receiver<Value>,
        output: PipeWriter,
        events: mpsc::Receiver<Event>,
    }

    impl Server {
        fn read(&mut self) -> Value {
            self.input.recv_timeout(WAIT).unwrap()
        }

        fn write(&mut self, message: Value) {
            transport::write(&mut self.output, &message).unwrap();
        }

        fn event(&self) -> Event {
            self.events.recv_timeout(WAIT).unwrap()
        }

        fn initialize(&mut self, capabilities: Value) {
            let initialize = self.read();
            assert_eq!(initialize["method"], "initialize");
            assert_eq!(initialize["params"]["rootUri"], "file:///project");
            self.write(json!({"jsonrpc": "2.0", "id": initialize["id"], "result": {"capabilities": capabilities}}));
            assert_eq!(self.read()["method"], "initialized");
            let settings = self.read();
            assert_eq!(settings["method"], "workspace/didChangeConfiguration");
            assert_eq!(settings["params"]["settings"]["x/y"], true);
            assert_eq!(self.event(), Event::StateChanged(State::Running));
        }
    }

    fn start() -> (Client, Server) {
        let (server_input, client_output) = pipe().unwrap();
        let (client_input, server_output) = pipe().unwrap();
        let (sender, events) = mpsc::channel();
        let command = ServerCommand { program: "server".into(), args: Vec::new(), env: Vec::new(), folder: "/".into() };
        let config = ServerConfig {
            name: "test".into(),
            command,
            roots: vec!["/project".into()],
            initialization_options: None,
            configuration: Some(json!({"a": {"b": 1}, "x/y": true})),
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: vec!["rustc".into()],
            check_progress: Some("check/".into()),
            formats_on_typing: true,
            switches_source_and_header: false,
            action_kinds: vec![("extract_variable:".into(), "refactor.extract.variable".into())],
        };
        let connection =
            Connection { input: Box::new(client_output), output: Box::new(client_input), errors: Box::new(empty()), process: None };
        let client = Client::connect(config, Box::new(move |event| drop(sender.send(event))), move || Ok(connection));
        let (sender, input) = mpsc::channel();
        thread::spawn(move || {
            let mut messages = BufReader::new(server_input);
            while let Ok(Some(message)) = transport::read(&mut messages) {
                if sender.send(message).is_err() {
                    break;
                }
            }
        });
        (client, Server { input, output: server_output, events })
    }

    fn started(sync: Value) -> (Client, Server) {
        let (client, mut server) = start();
        server.initialize(json!({"textDocumentSync": sync}));
        (client, server)
    }

    #[test]
    fn a_supposed_text_lasts_until_something_else_is_sent() {
        let (client, mut server) = started(json!(2));
        let path = Path::new("/project/a.rs");
        client.open(path, "rust", &Rope::from_str("ab..\nc"));
        server.read();
        client.change(path, 0..0, "x");
        server.read();
        let ask = |client: &Client| {
            client.request::<request::HoverRequest>(HoverParams {
                text_document_position_params: TextDocumentPositionParams::new(
                    TextDocumentIdentifier::new(uri_of(path).unwrap()),
                    Position::new(0, 0),
                ),
                work_done_progress_params: WorkDoneProgressParams::default(),
            })
        };
        let change = |server: &mut Server| {
            let params = server.read()["params"].take();
            (params["textDocument"]["version"].as_i64().unwrap(), params["contentChanges"][0].clone())
        };
        let at = |start: u32, end: u32, text: &str| json!({"range": {"start": {"line": 0, "character": start}, "end": {"line": 0, "character": end}}, "text": text});

        // The server has a question to answer.
        let asked = ask(&client);
        assert!(client.suppose(path, 3..5).is_none());
        let request = server.read();
        server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": null}));
        assert_eq!(block_on(asked), Ok(None));

        let supposed = client.suppose(path, 3..5).unwrap();
        let (version, left_out) = change(&mut server);
        assert_eq!(left_out, at(3, 5, ""));
        assert_eq!(
            (supposed.client().text(path).unwrap(), client.text(path).unwrap()),
            (Rope::from_str("xab\nc"), Rope::from_str("xab..\nc"))
        );
        assert_eq!((supposed.client().version(path), client.version(path)), (Some(version as i32), Some(1)));
        // What the server finds in it doesn't count.
        let range = json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}});
        let params = json!({"uri": "file:///project/a.rs", "version": version, "diagnostics": [{"range": range, "message": "m"}]});
        server.write(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params}));
        let asked = ask(supposed.client());
        let request = server.read();
        server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": null}));
        assert_eq!(block_on(asked), Ok(None));
        assert_eq!((client.diagnostics(path), client.published().len()), (Vec::new(), 0));
        assert!(supposed.holds());
        drop(supposed);
        assert_eq!(change(&mut server), (1, at(3, 3, "..")));

        // Another question ends it, and those about it.
        let supposed = client.suppose(path, 3..5).unwrap();
        change(&mut server);
        let about_it = ask(supposed.client());
        let first = server.read();
        let other = ask(&client);
        assert_eq!(server.read()["params"]["id"], first["id"]);
        assert_eq!(change(&mut server), (1, at(3, 3, "..")));
        assert_eq!(server.read()["method"], "textDocument/hover");
        assert_eq!(block_on(about_it), Err(Failure::NotRunning));
        assert!(!supposed.holds());
        assert_eq!(block_on(ask(supposed.client())), Err(Failure::NotRunning));
        drop((supposed, other));
    }

    #[test]
    fn hover_tells_the_documentation_and_its_range() {
        let (client, mut server) = start();
        server.initialize(json!({"textDocumentSync": 2, "hoverProvider": true}));
        let path = Path::new("/project/a.rs");
        client.open(path, "rust", &Rope::from_str("\u{1F600}\nlet abc = 1;"));
        server.read();
        let hover = client.hover(path, 7).unwrap();
        let request = server.read();
        assert_eq!(request["method"], "textDocument/hover");
        assert_eq!(request["params"]["position"], json!({"line": 1, "character": 5}));
        let range = json!({"start": {"line": 1, "character": 4}, "end": {"line": 1, "character": 7}});
        let contents = json!({"kind": "markdown", "value": "```rust\nlet abc: i32\n```\nDoc"});
        server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": {"contents": contents, "range": range}}));
        let hover = block_on(hover).unwrap();
        assert_eq!(hover.range, 6..9);
        assert_eq!(hover.documentation.definition.as_deref(), Some("let abc: i32"));

        // Nothing there.
        let hover = client.hover(path, 0).unwrap();
        let request = server.read();
        server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": null}));
        assert_eq!(block_on(hover), None);
    }

    #[test]
    fn fixes_for_the_saved_text_follow_edits() {
        let (client, mut server) = start();
        server.initialize(json!({"textDocumentSync": 2, "codeActionProvider": {"codeActionKinds": ["quickfix"], "resolveProvider": true}}));
        let path = Path::new("/project/a.rs");
        client.open(path, "rust", &Rope::from_str("ab cd"));
        server.read();
        assert!(client.intentions(path, 0..0).is_none());
        let range = |start: u32| json!({"start": {"line": 0, "character": start}, "end": {"line": 0, "character": start + 2}});
        let publish = |server: &mut Server, source: &str, start: u32| {
            let diagnostics = json!([{"range": range(start), "source": source, "message": "m"}]);
            let params = json!({"uri": "file:///project/a.rs", "diagnostics": diagnostics});
            server.write(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params}));
            assert_eq!(server.event(), Event::Diagnostics(path.into()));
        };
        // The check's suggestion is for "cd" where it was saved, and the other one is the server's own.
        let answer = |server: &mut Server, saved: Option<u32>| {
            let request = server.read();
            assert_eq!(request["params"]["context"]["only"], json!(["quickfix"]));
            let start = request["params"]["range"]["start"]["character"].as_u64().unwrap() as u32;
            let mut found = vec![json!({"title": format!("own at {start}"), "data": 1})];
            if saved == Some(start) {
                let edits = json!({"file:///project/a.rs": [{"range": range(start), "newText": "x"}]});
                found.push(json!({"title": "suggested", "edit": {"changes": edits}}));
            }
            server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": found}));
        };
        let ask = |server: &mut Server, saved: u32, requests: usize| {
            let found = client.quick_fixes(path, &client.diagnostics(path)[0]).unwrap();
            (0..requests).for_each(|_| answer(server, Some(saved)));
            let place = |action: crate::Action| {
                let title = action.title.clone();
                let Ok((changes, None)) = block_on(client.resolve_action(action)) else { panic!("{title}") };
                let [crate::FileChange::Edit { version, edits, .. }] = &changes[..] else { panic!("{changes:?}") };
                assert_eq!(*version, client.version(path));
                edits[0].range.start.character
            };
            let (suggested, own): (Vec<_>, Vec<_>) = block_on(found).into_iter().partition(|action| action.title == "suggested");
            (own.into_iter().map(|action| action.title).collect::<Vec<_>>(), suggested.into_iter().map(place).collect::<Vec<_>>())
        };
        publish(&mut server, "rustc", 3);
        assert_eq!(ask(&mut server, 3, 1), (vec!["own at 3".into()], vec![3]));
        // An unsaved edit before it, and the same problem sent again.
        client.change(path, 0..0, "x");
        server.read();
        publish(&mut server, "rustc", 3);
        assert_eq!(ask(&mut server, 3, 2), (vec!["own at 4".into()], vec![4]));
        // Its text is no longer the same.
        client.change(path, 5..5, "y");
        server.read();
        assert_eq!(ask(&mut server, 3, 2), (vec!["own at 4".into()], vec![]));
        client.change(path, 5..6, "");
        server.read();
        // Saved, before and after the new check.
        client.save(path);
        server.read();
        assert_eq!(ask(&mut server, 3, 2), (vec!["own at 4".into()], vec![4]));
        publish(&mut server, "rustc", 4);
        assert_eq!(ask(&mut server, 4, 1), (vec!["own at 4".into()], vec![4]));
        // Another problem doesn't get the suggestion.
        publish(&mut server, "server", 4);
        assert_eq!(ask(&mut server, 4, 1), (vec!["own at 4".into()], vec![]));
    }

    #[test]
    fn a_server_may_ask_to_change_files() {
        let (client, mut server) = started(json!(2));
        let ask = |edit: Value| json!({"jsonrpc": "2.0", "id": "a", "method": "workspace/applyEdit", "params": {"edit": edit}});
        server.write(ask(json!({"changes": {}})));
        let Event::ApplyEdit(request, edit) = server.event() else { panic!("no edit") };
        assert_eq!(edit, ServerEdit { label: None, changes: Vec::new() });
        client.edit_applied(request, Err("no".into()));
        let answer = server.read();
        assert_eq!((&answer["id"], &answer["result"]), (&json!("a"), &json!({"applied": false, "failureReason": "no"})));
    }

    #[test]
    fn a_server_asks_to_show_something() {
        let (client, mut server) = started(json!(2));
        let ask = |params: Value| json!({"jsonrpc": "2.0", "id": 7, "method": "window/showDocument", "params": params});
        server.write(ask(json!({"uri": "https://example.org/a?b"})));
        let Event::ShowDocument(request, page) = server.event() else { panic!("nothing to show") };
        assert_eq!(page, ShownDocument::Page("https://example.org/a?b".into()));
        client.document_shown(request, true);
        assert_eq!(server.read(), json!({"jsonrpc": "2.0", "id": 7, "result": {"success": true}}));
        server.write(ask(json!({"uri": "file:///p/a", "takeFocus": false})));
        let file = ShownDocument::File { path: "/p/a".into(), takes_focus: false, selection: None };
        assert!(matches!(server.event(), Event::ShowDocument(_, shown) if shown == file));
        server.write(ask(json!({"uri": "json-schema://example.org/a.json#https%3A%2F%2Fexample.org%2Fa.json"})));
        let page = ShownDocument::Page("https://example.org/a.json".into());
        assert!(matches!(server.event(), Event::ShowDocument(_, shown) if shown == page));
        server.write(ask(json!({"uri": "other:a"})));
        assert_eq!(server.read()["result"], json!({"success": false}));
    }

    #[test]
    fn a_server_without_hover_is_not_asked() {
        let (client, mut server) = started(json!(2));
        let path = Path::new("/project/a.rs");
        client.open(path, "rust", &Rope::from_str("abc"));
        server.read();
        assert!(client.hover(path, 1).is_none());
    }

    #[test]
    fn documents_sync_incrementally() {
        let (client, mut server) = started(json!({"change": 2, "save": true}));
        let path = Path::new("/project/a b.rs");
        client.open(path, "rust", &Rope::from_str("fn a() {}\n"));
        let open = server.read();
        assert_eq!(open["method"], "textDocument/didOpen");
        let document = json!({"uri": "file:///project/a%20b.rs", "languageId": "rust", "version": 0, "text": "fn a() {}\n"});
        assert_eq!(open["params"]["textDocument"], document);

        client.change(path, 3..4, "bc");
        let change = server.read();
        assert_eq!(change["params"]["textDocument"]["version"], 1);
        let range = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 4}});
        assert_eq!(change["params"]["contentChanges"], json!([{"range": range, "text": "bc"}]));

        client.save(path);
        assert_eq!(server.read()["params"], json!({"textDocument": {"uri": "file:///project/a%20b.rs"}}));
        client.close(path);
        assert_eq!(server.read()["method"], "textDocument/didClose");
        assert!(!client.is_open(path));
    }

    #[test]
    fn documents_sync_in_full() {
        let (client, mut server) = started(json!(1));
        let path = Path::new("/project/a");
        client.open(path, "", &Rope::from_str("ab"));
        server.read();
        client.change(path, 1..1, "x");
        assert_eq!(server.read()["params"]["contentChanges"], json!([{"text": "axb"}]));
        client.save(path);
        assert_eq!(server.read()["method"], "textDocument/didSave");
        client.close(path);
        assert_eq!(server.read()["method"], "textDocument/didClose");
    }

    #[test]
    fn diagnostics_are_asked_for() {
        use crate::Pulled;
        let (client, mut server) = start();
        let provider = json!({"identifier": "x", "interFileDependencies": true, "workspaceDiagnostics": false});
        server.initialize(json!({"textDocumentSync": 2, "diagnosticProvider": provider}));
        assert!(client.is_asked_for_diagnostics() && client.diagnostics_depend_on_other_files());
        let path = Path::new("/project/a");
        assert!(client.pull_diagnostics(path).is_none());
        client.open(path, "rust", &Rope::from_str("abc def"));
        server.read();
        let of = |start: u32, end: u32, message: &str| json!({"range": {"start": {"line": 0, "character": start}, "end": {"line": 0, "character": end}}, "message": message});
        let ask = |server: &mut Server, answer: Value| {
            let asked = client.pull_diagnostics(path).unwrap();
            let request = server.read();
            assert_eq!(request["method"], "textDocument/diagnostic");
            let mut answer = answer;
            answer["id"] = request["id"].clone();
            answer["jsonrpc"] = "2.0".into();
            server.write(answer);
            (block_on(asked), request["params"].clone())
        };
        let found =
            |client: &Client| -> Vec<_> { client.diagnostics(path).into_iter().map(|found| (found.range, found.info.message)).collect() };
        let document = json!({"uri": "file:///project/a"});

        let full = json!({"result": {"kind": "full", "resultId": "1", "items": [of(4, 7, "m")]}});
        let (pulled, params) = ask(&mut server, full);
        assert_eq!((pulled, params), (Pulled::Received, json!({"textDocument": document, "identifier": "x"})));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        assert_eq!(found(&client), [(4..7, "m".to_owned())]);
        assert_eq!(client.published().len(), 1);

        // What the server tells by itself is kept apart, and what is in both counts once.
        let sent = json!({"uri": "file:///project/a", "diagnostics": [of(4, 7, "m"), of(0, 3, "sent")]});
        server.write(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": sent}));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        assert_eq!(found(&client), [(4..7, "m".to_owned()), (0..3, "sent".to_owned())]);
        server.write(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": "file:///project/a", "diagnostics": []}}));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));

        // An edit takes it away, and the next one brings the text back: the server says that nothing has changed.
        client.change(path, 2..6, "");
        server.read();
        assert!(found(&client).is_empty());
        client.change(path, 2..2, "c de");
        server.read();
        let (pulled, params) = ask(&mut server, json!({"result": {"kind": "unchanged", "resultId": "1"}}));
        assert_eq!((pulled, &params["previousResultId"]), (Pulled::Received, &json!("1")));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        assert_eq!(found(&client), [(4..7, "m".to_owned())]);

        // The text changes while the server looks.
        let asked = client.pull_diagnostics(path).unwrap();
        let request = server.read();
        client.change(path, 0..1, "");
        server.read();
        server.write(json!({"jsonrpc": "2.0", "id": request["id"], "result": {"kind": "full", "items": []}}));
        assert_eq!(block_on(asked), Pulled::Outdated);
        assert_eq!(found(&client), [(3..6, "m".to_owned())]);
        let (pulled, _) = ask(&mut server, json!({"error": {"code": -32802, "message": "later"}}));
        assert_eq!(pulled, Pulled::Outdated);
        let (pulled, _) = ask(&mut server, json!({"error": {"code": -32603, "message": "broken"}}));
        assert_eq!(pulled, Pulled::Failed);

        client.forget_pulled(path);
        let (_, params) = ask(&mut server, json!({"result": {"kind": "full", "items": []}}));
        assert_eq!(params["previousResultId"], Value::Null);
        assert!(found(&client).is_empty() && client.published().is_empty());
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        server.write(json!({"jsonrpc": "2.0", "id": 7, "method": "workspace/diagnostic/refresh"}));
        assert_eq!(server.event(), Event::DiagnosticsOutdated);
        client.close(path);
        assert!(client.pull_diagnostics(path).is_none());
    }

    #[test]
    fn diagnostics_follow_the_text() {
        let (client, mut server) = started(json!(2));
        let path = Path::new("/project/a");
        client.open(path, "", &Rope::from_str("ab cd"));
        server.read();
        let publish = |version: i32| {
            let range = json!({"start": {"line": 0, "character": 3}, "end": {"line": 0, "character": 5}});
            let params = json!({"uri": "file:///project/a", "version": version, "diagnostics": [{"range": range, "message": "m"}]});
            json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": params})
        };
        server.write(publish(0));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        client.change(path, 0..0, "x");
        let diagnostics = client.diagnostics(path);
        assert_eq!((diagnostics[0].range.clone(), diagnostics[0].info.message.as_str()), (4..6, "m"));
        // For the text before the change: the second one is the next event.
        server.write(publish(0));
        server.write(publish(1));
        assert_eq!(server.event(), Event::Diagnostics(path.into()));
        assert_eq!(client.diagnostics(path)[0].range, 3..5);
        assert!(server.events.try_recv().is_err());
    }

    #[test]
    fn requests() {
        let (client, mut server) = started(json!(2));
        let first = client.request::<request::Shutdown>(());
        let second = client.request::<request::Shutdown>(());
        let (first_id, second_id) = (server.read()["id"].clone(), server.read()["id"].clone());
        server.write(json!({"jsonrpc": "2.0", "id": second_id, "error": {"code": 7, "message": "no"}}));
        server.write(json!({"jsonrpc": "2.0", "id": first_id, "result": null}));
        assert_eq!(block_on(first), Ok(()));
        assert_eq!(block_on(second), Err(Failure::Server { code: 7, message: "no".into() }));

        drop(client.request::<request::Shutdown>(()));
        let id = server.read()["id"].clone();
        let cancel = server.read();
        assert_eq!((&cancel["method"], &cancel["params"]["id"]), (&json!("$/cancelRequest"), &id));
    }

    #[test]
    fn the_servers_requests() {
        let (client, mut server) = started(json!(2));
        server.write(json!({"jsonrpc": "2.0", "id": "x", "method": "workspace/configuration", "params": {"items": [{"section": "a.b"}, {"section": "x/y"}, {"section": "c.d"}]}}));
        assert_eq!(server.read(), json!({"jsonrpc": "2.0", "id": "x", "result": [1, true, null]}));
        let watch = json!({"watchers": [{"globPattern": "**/*.py"}]});
        let registration = json!({"registrations": [{"id": "w", "method": "workspace/didChangeWatchedFiles", "registerOptions": watch}]});
        server.write(json!({"jsonrpc": "2.0", "id": 2, "method": "client/registerCapability", "params": registration}));
        assert_eq!(server.read(), json!({"jsonrpc": "2.0", "id": 2, "result": null}));
        let changed = |path: &str| FileEvent { path: path.into(), kind: FileChangeType::CHANGED };
        client.files_changed(&[changed("/p/a.txt")]);
        client.files_changed(&[changed("/p/a.txt"), changed("/p/a.py")]);
        assert_eq!(server.read()["params"], json!({"changes": [{"uri": "file:///p/a.py", "type": 2}]}));
        server.write(json!({"jsonrpc": "2.0", "id": 1, "method": "no/such"}));
        assert_eq!(server.read()["error"]["code"], METHOD_NOT_FOUND);
    }

    #[test]
    fn progress() {
        let (client, mut server) = started(json!(2));
        let mut report = |value: Value| {
            server.write(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": value}}));
            server.event()
        };
        let progress = |details: &str| {
            Some(Progress { title: "Indexing".into(), details: Some(details.into()), fraction: Some(0.5), cancellable: false })
        };
        let begin = json!({"kind": "begin", "title": "Indexing", "message": "a", "percentage": 50});
        assert_eq!(report(begin), Event::Progress("1".into(), progress("a")));
        assert_eq!(report(json!({"kind": "report", "message": "b"})), Event::Progress("1".into(), progress("b")));
        assert_eq!(client.progress().len(), 1);
        client.cancel_progress("1");
        assert_eq!(report(json!({"kind": "end"})), Event::Progress("1".into(), None));
        assert!(client.progress().is_empty());
        let cancel = server.read();
        assert_eq!((&cancel["method"], &cancel["params"]), (&json!("window/workDoneProgress/cancel"), &json!({"token": 1})));
    }

    #[test]
    fn stopping_asks_the_server() {
        let (client, mut server) = started(json!(2));
        let response = client.request::<request::Shutdown>(());
        server.read();
        client.stop();
        assert_eq!(server.event(), Event::StateChanged(State::ShutdownNormally));
        assert_eq!(block_on(response), Err(Failure::NotRunning));
        let shutdown = server.read();
        assert_eq!(shutdown["method"], "shutdown");
        server.write(json!({"jsonrpc": "2.0", "id": shutdown["id"], "result": null}));
        assert_eq!(server.read()["method"], "exit");
        assert_eq!(server.input.recv_timeout(WAIT), Err(mpsc::RecvTimeoutError::Disconnected));
        drop(server.output);
        assert!(server.events.recv_timeout(Duration::from_millis(100)).is_err());
        assert_eq!(client.state(), State::ShutdownNormally);
    }

    #[test]
    fn a_server_that_goes_away_while_stopping() {
        let (client, mut server) = started(json!({"change": 2}));
        let path = Path::new("/project/a");
        client.open(path, "", &Rope::new());
        server.read();
        // It didn't ask for `didSave`: `shutdown` is the next message.
        client.save(path);
        let start = Instant::now();
        client.stop();
        assert_eq!(server.read()["method"], "shutdown");
        drop(server.output);
        while client.lock().outgoing.is_some() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() < SHUTDOWN_TIMEOUT / 2);
    }

    #[test]
    fn a_server_that_goes_away() {
        let (client, server) = started(json!(2));
        drop(server.output);
        assert_eq!(server.events.recv_timeout(WAIT).unwrap(), Event::StateChanged(State::ShutdownUnexpectedly));
        assert_eq!(block_on(client.request::<request::Shutdown>(())), Err(Failure::NotRunning));
        client.open(Path::new("/project/a"), "", &Rope::new());
        assert!(!client.is_open(Path::new("/project/a")));
    }

    #[test]
    fn a_server_that_fails_to_initialize() {
        let (client, mut server) = start();
        let id = server.read()["id"].clone();
        server.write(json!({"jsonrpc": "2.0", "id": id, "error": {"code": 1, "message": "broken"}}));
        assert_eq!(server.event(), Event::StateChanged(State::ShutdownUnexpectedly));
        while !client.error_output().contains("broken") {
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_program_that_does_not_exist() {
        let (sender, events) = mpsc::channel();
        let command = ServerCommand { program: "/no/such/server".into(), args: Vec::new(), env: Vec::new(), folder: "/".into() };
        let config = ServerConfig {
            name: "test".into(),
            command,
            roots: Vec::new(),
            initialization_options: None,
            configuration: None,
            documentation_layout: DocumentationLayout::SignatureFirst,
            saved_text_sources: Vec::new(),
            check_progress: None,
            formats_on_typing: false,
            switches_source_and_header: false,
            action_kinds: Vec::new(),
        };
        let _client = Client::start(config, Box::new(move |event| drop(sender.send(event))));
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::StateChanged(State::ShutdownUnexpectedly));
    }
}
