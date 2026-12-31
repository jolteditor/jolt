// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/LspClientImpl.kt
// - platform/lsp-impl/src/impl/LspDynamicCapabilities.kt
// - platform/lsp-impl/src/impl/LspServerNotificationsHandlerImpl.kt
// - platform/lsp-impl/src/impl/connector/Lsp4jServerConnector.kt

//! A server that runs, for the worker that has it. This initializes and ends the server, and answers what doesn't concern who uses it:
//! settings, folders and registrations. The rest goes to its [`Client`](crate::Client)s and comes from them.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use jolt_util::machine_path::MachinePath;
use lsp_types::notification::{self, Notification};
use lsp_types::request::{self, Request};
use lsp_types::*;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::capabilities::client_capabilities;
use crate::json::{from_value, message, to_value};
use crate::process::{Connection, ServerCommand, terminate};
use crate::transport;
use crate::uri::uri_of;
use crate::watched_files::{FileEvent, FileWatch};

/// The registry's `lsp.server.connect.timeout`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(100);
/// `gracefulShutdownAndExit`.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
/// The numbers of the worker's own requests. Those of a [`Client`](crate::Client) start at 1.
const INITIALIZE: i64 = 0;
const SHUTDOWN: i64 = -1;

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
}

/// What a server says, and what becomes of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// It runs. Its answer to `initialize`, as JSON.
    Running(Vec<u8>),
    /// A message for those who use it, as JSON.
    Message(Vec<u8>),
    /// What it wrote to its error stream.
    Errors(String),
    /// It has ended without being stopped, for this reason. There is nothing more.
    Ended(String),
}

/// Told what the server says, on one of its threads.
pub type Listener = Box<dyn Fn(Output) + Send + Sync>;

/// Clones are of the same server. It runs until [`RunningServer::stop`].
#[derive(Clone)]
pub struct RunningServer(Arc<Inner>);

/// A server that this doesn't keep.
#[derive(Clone)]
pub struct WeakServer(Weak<Inner>);

impl WeakServer {
    pub fn upgrade(&self) -> Option<RunningServer> {
        self.0.upgrade().map(RunningServer)
    }
}

struct Inner {
    config: ServerConfig,
    listener: Listener,
    shared: Mutex<Shared>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Initializing,
    Running,
    Ended,
}

struct Shared {
    state: State,
    /// To the thread that writes to the server, so that a server that doesn't read can't block the caller. Without it nothing can
    /// be sent.
    outgoing: Option<mpsc::Sender<Vec<u8>>>,
    process: Option<std::process::Child>,
    /// Who waits for the answer to a request of the worker's own.
    initializing: Option<mpsc::Sender<Result<(), String>>>,
    shutting_down: Option<mpsc::Sender<()>>,
    /// By the registration's id (`LspDynamicCapabilities`).
    watches: HashMap<String, Vec<FileWatch>>,
}

/// What a message is about. The rest of it is left unread.
#[derive(Deserialize)]
struct Head {
    id: Option<Value>,
    method: Option<String>,
}

/// All of a message.
#[derive(Deserialize)]
struct Body {
    #[serde(default)]
    params: Value,
    #[serde(default)]
    result: Value,
    error: Option<Value>,
}

impl RunningServer {
    /// Starts the server in the background. It runs the project's code, more or less, so only for a project the user trusts.
    pub fn start(config: ServerConfig, listener: Listener) -> Self {
        let command = config.command.clone();
        Self::connect(config, listener, move || command.connect())
    }

    fn connect(config: ServerConfig, listener: Listener, connect: impl FnOnce() -> std::io::Result<Connection> + Send + 'static) -> Self {
        let shared = Shared {
            state: State::Initializing,
            outgoing: None,
            process: None,
            initializing: None,
            shutting_down: None,
            watches: HashMap::new(),
        };
        let server = Self(Arc::new(Inner { config, listener, shared: Mutex::new(shared) }));
        let this = server.clone();
        thread::spawn(move || this.run(connect));
        server
    }

    pub fn downgrade(&self) -> WeakServer {
        WeakServer(Arc::downgrade(&self.0))
    }

    /// Whether it has ended or is being stopped.
    pub fn has_ended(&self) -> bool {
        self.lock().state == State::Ended
    }

    /// The server's process, while it runs.
    pub fn process(&self) -> Option<u32> {
        self.lock().process.as_ref().map(|process| process.id())
    }

    /// Passes a message on to the server, which is lost unless that runs.
    pub fn send(&self, message: Vec<u8>) {
        let shared = self.lock();
        if shared.state == State::Running {
            shared.send(message);
        }
    }

    /// Tells the server about those of the changes on the disk that it wants to know of (`processFileEvents`).
    pub fn files_changed(&self, events: &[FileEvent]) {
        let shared = self.lock();
        let watches: Vec<&FileWatch> = shared.watches.values().flatten().collect();
        let wanted = events.iter().filter(|event| watches.iter().any(|watch| watch.wants(event)));
        let changes: Vec<_> =
            wanted.filter_map(|event| Some(lsp_types::FileEvent::new(uri_of(MachinePath::new(&event.path))?, event.kind))).collect();
        if !changes.is_empty() && shared.state == State::Running {
            shared.notify::<notification::DidChangeWatchedFiles>(DidChangeWatchedFilesParams { changes });
        }
    }

    /// Stops the server in the background: asks it to, and kills it if it doesn't.
    pub fn stop(&self) {
        let (state, asked) = {
            let mut shared = self.lock();
            let state = std::mem::replace(&mut shared.state, State::Ended);
            let (answered, answer) = mpsc::channel();
            let asked = state == State::Running && {
                shared.shutting_down = Some(answered);
                shared.request(SHUTDOWN, request::Shutdown::METHOD, Value::Null)
            };
            (state, asked.then_some(answer))
        };
        if state == State::Ended {
            return;
        }
        let this = self.clone();
        thread::spawn(move || {
            if let Some(answer) = asked {
                if answer.recv_timeout(SHUTDOWN_TIMEOUT) == Err(mpsc::RecvTimeoutError::Timeout) {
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

    fn tell(&self, output: Output) {
        (self.0.listener)(output);
    }

    /// Connects, then reads messages until the connection ends.
    fn run(self, connect: impl FnOnce() -> std::io::Result<Connection>) {
        let start = Instant::now();
        let Connection { mut input, output, errors, process } = match connect() {
            Ok(connection) => connection,
            Err(error) => return self.fail(&format!("The server did not start: {error}")),
        };
        let (outgoing, messages) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            for message in messages {
                if transport::write(&mut input, &message).is_err() {
                    // The reader finds out that the server is gone.
                    break;
                }
            }
        });
        let (initialized, is_initialized) = mpsc::channel();
        let is_stopped = {
            let mut shared = self.lock();
            shared.outgoing = Some(outgoing);
            shared.process = process;
            shared.initializing = Some(initialized);
            shared.state == State::Ended
        };
        if is_stopped {
            return self.disconnect();
        }

        let this = self.clone();
        thread::spawn(move || {
            let mut errors = BufReader::new(errors);
            let mut line = Vec::new();
            while errors.read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
                let text = String::from_utf8_lossy(&line);
                log::info!("{this}: {}", text.trim_end());
                this.tell(Output::Errors(text.into_owned()));
                line.clear();
            }
        });

        let this = self.clone();
        thread::spawn(move || {
            let mut output = BufReader::new(output);
            let error = loop {
                match transport::read(&mut output) {
                    Ok(Some(message)) => {
                        if let Err(error) = this.received(message) {
                            break format!("The connection to the server failed: {error}");
                        }
                    }
                    Ok(None) => break "The server closed the connection".to_string(),
                    Err(error) => break format!("The connection to the server failed: {error}"),
                }
            };
            this.fail(&error);
        });

        self.lock().request(INITIALIZE, request::Initialize::METHOD, self.initialize_params());
        match is_initialized.recv_timeout(CONNECT_TIMEOUT) {
            Ok(Ok(())) => log::info!("{self}: initialized in {:.3?}", start.elapsed()),
            Ok(Err(error)) => self.fail(&format!("The server failed to initialize: {error}")),
            Err(mpsc::RecvTimeoutError::Timeout) => self.fail("The server did not initialize in time"),
            // It has ended.
            Err(mpsc::RecvTimeoutError::Disconnected) => {}
        }
    }

    fn initialize_params(&self) -> Value {
        #[allow(deprecated)]
        let params = InitializeParams {
            process_id: Some(std::process::id()),
            // Some old servers know only this one.
            root_uri: self
                .0
                .config
                .roots
                .first()
                .filter(|_| self.0.config.roots.len() == 1)
                .and_then(|root| uri_of(MachinePath::new(root))),
            initialization_options: self.0.config.initialization_options.clone(),
            capabilities: client_capabilities(),
            workspace_folders: Some(self.workspace_folders()),
            client_info: Some(ClientInfo { name: "Jolt".into(), version: Some(env!("CARGO_PKG_VERSION").into()) }),
            ..InitializeParams::default()
        };
        let mut params = to_value(params);
        crate::pulled_diagnostics::add_capabilities(&mut params["capabilities"]);
        params
    }

    fn workspace_folders(&self) -> Vec<WorkspaceFolder> {
        let folder = |root: &PathBuf| {
            let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy().into_owned();
            Some(WorkspaceFolder { uri: uri_of(MachinePath::new(root))?, name })
        };
        self.0.config.roots.iter().filter_map(folder).collect()
    }

    /// The server is gone. Nobody hears of that if it was to be.
    fn fail(&self, error: &str) {
        let has_ended = {
            let mut shared = self.lock();
            // Nobody has to wait for their answers any more.
            shared.initializing = None;
            shared.shutting_down = None;
            std::mem::replace(&mut shared.state, State::Ended) == State::Ended
        };
        if !has_ended {
            log::warn!("{self}: {error}");
            self.tell(Output::Ended(error.to_owned()));
            self.disconnect();
        }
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

    fn received(&self, received: Vec<u8>) -> serde_json::Result<()> {
        let Head { id, method } = serde_json::from_slice(&received)?;
        match (method, id) {
            (Some(method), Some(id)) if ANSWERED.contains(&method.as_str()) => {
                let result = self.answer(&method, serde_json::from_slice::<Body>(&received)?.params);
                self.lock().send(to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result})));
            }
            (None, Some(id)) if id == INITIALIZE => self.initialized(serde_json::from_slice(&received)?),
            (None, Some(id)) if id == SHUTDOWN => self.lock().shutting_down = None,
            _ => self.tell(Output::Message(received)),
        }
        Ok(())
    }

    /// On the reader's thread, so that who uses the server hears that it runs before its next messages.
    fn initialized(&self, Body { result, error, .. }: Body) {
        let Some(waiting) = self.lock().initializing.take() else { return };
        if let Some(error) = error {
            let text = error.get("message").and_then(Value::as_str).map_or_else(|| error.to_string(), str::to_owned);
            return drop(waiting.send(Err(text)));
        }
        {
            let mut shared = self.lock();
            if shared.state != State::Initializing {
                return;
            }
            shared.state = State::Running;
            shared.notify::<notification::Initialized>(InitializedParams {});
            // Some servers ask for their settings, others wait until they are told, and a few do both.
            if let Some(settings) = self.0.config.configuration.clone() {
                shared.notify::<notification::DidChangeConfiguration>(DidChangeConfigurationParams { settings });
            }
        }
        self.tell(Output::Running(to_vec(&result)));
        drop(waiting.send(Ok(())));
    }

    /// The result of one of the requests in [`ANSWERED`].
    fn answer(&self, method: &str, params: Value) -> Value {
        match method {
            request::WorkspaceConfiguration::METHOD => {
                let Ok(params) = from_value::<ConfigurationParams>(params) else { return Value::Null };
                let configuration = self.0.config.configuration.as_ref();
                let settings = params.items.iter().map(|item| match (configuration, item.section.as_deref()) {
                    (Some(configuration), Some(section)) => settings_of(configuration, section),
                    (Some(configuration), None) => configuration.clone(),
                    (None, _) => Value::Null,
                });
                settings.collect()
            }
            request::WorkspaceFoldersRequest::METHOD => to_value(self.workspace_folders()),
            request::RegisterCapability::METHOD => {
                let Ok(params) = from_value::<RegistrationParams>(params) else { return Value::Null };
                for registration in params.registrations {
                    if registration.method == notification::DidChangeWatchedFiles::METHOD
                        && let Some(options) = registration.register_options.and_then(|options| from_value(options).ok())
                    {
                        self.lock().watches.insert(registration.id, FileWatch::all(options));
                    }
                }
                Value::Null
            }
            request::UnregisterCapability::METHOD => {
                let Ok(params) = from_value::<UnregistrationParams>(params) else { return Value::Null };
                let mut shared = self.lock();
                params.unregisterations.iter().for_each(|registration| drop(shared.watches.remove(&registration.id)));
                Value::Null
            }
            // `window/workDoneProgress/create`
            _ => Value::Null,
        }
    }
}

/// The server's requests that the worker answers.
const ANSWERED: [&str; 5] = [
    request::WorkspaceConfiguration::METHOD,
    request::WorkspaceFoldersRequest::METHOD,
    request::RegisterCapability::METHOD,
    request::UnregisterCapability::METHOD,
    request::WorkDoneProgressCreate::METHOD,
];

impl std::fmt::Display for RunningServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LSP server {}", self.0.config.name)
    }
}

impl Shared {
    fn send(&self, message: Vec<u8>) -> bool {
        self.outgoing.as_ref().is_some_and(|outgoing| outgoing.send(message).is_ok())
    }

    /// Whether it was sent.
    fn request(&self, id: i64, method: &str, params: Value) -> bool {
        self.send(to_vec(&message(json!({"jsonrpc": "2.0", "id": id, "method": method}), params)))
    }

    fn notify<N: Notification>(&self, params: N::Params) {
        self.send(to_vec(&message(json!({"jsonrpc": "2.0", "method": N::METHOD}), to_value(params))));
    }
}

fn to_vec(value: &Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

/// The settings of a section, which is a name or, with dots, a way through nested ones; null if there are none.
fn settings_of(configuration: &Value, section: &str) -> Value {
    let whole = configuration.get(section);
    whole.or_else(|| section.split('.').try_fold(configuration, |settings, name| settings.get(name))).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{PipeWriter, empty, pipe};

    const WAIT: Duration = Duration::from_secs(10);

    /// The program's end of a connection, and what the server told its listener.
    struct Program {
        /// What it is sent. A thread reads it, so that a message that doesn't come fails the test.
        input: mpsc::Receiver<Value>,
        output: PipeWriter,
        told: mpsc::Receiver<Output>,
    }

    impl Program {
        fn read(&mut self) -> Value {
            self.input.recv_timeout(WAIT).unwrap()
        }

        fn write(&mut self, message: Value) {
            transport::write(&mut self.output, &to_vec(&message)).unwrap();
        }

        fn told(&self) -> Output {
            self.told.recv_timeout(WAIT).unwrap()
        }
    }

    fn config(program: &str) -> ServerConfig {
        ServerConfig {
            name: "test".into(),
            command: ServerCommand { program: program.into(), args: Vec::new(), env: Vec::new(), folder: "/".into() },
            roots: vec!["/project".into()],
            initialization_options: None,
            configuration: Some(json!({"a": {"b": 1}, "x/y": true})),
        }
    }

    fn start() -> (RunningServer, Program) {
        let (program_input, server_output) = pipe().unwrap();
        let (server_input, program_output) = pipe().unwrap();
        let (sender, told) = mpsc::channel();
        let connection =
            Connection { input: Box::new(server_output), output: Box::new(server_input), errors: Box::new(empty()), process: None };
        let listener = Box::new(move |output| drop(sender.send(output)));
        let server = RunningServer::connect(config("server"), listener, move || Ok(connection));
        let (sender, input) = mpsc::channel();
        thread::spawn(move || {
            let mut messages = BufReader::new(program_input);
            while let Ok(Some(message)) = transport::read(&mut messages) {
                if sender.send(serde_json::from_slice(&message).unwrap()).is_err() {
                    break;
                }
            }
        });
        (server, Program { input, output: program_output, told })
    }

    fn started() -> (RunningServer, Program) {
        let (server, mut program) = start();
        let initialize = program.read();
        assert_eq!((&initialize["method"], &initialize["id"]), (&json!("initialize"), &json!(INITIALIZE)));
        assert_eq!(initialize["params"]["rootUri"], "file:///project");
        let result = json!({"capabilities": {"hoverProvider": true}});
        program.write(json!({"jsonrpc": "2.0", "id": INITIALIZE, "result": result}));
        assert_eq!(program.read()["method"], "initialized");
        let settings = program.read();
        assert_eq!(settings["method"], "workspace/didChangeConfiguration");
        assert_eq!(settings["params"]["settings"]["x/y"], true);
        assert_eq!(program.told(), Output::Running(to_vec(&result)));
        (server, program)
    }

    #[test]
    fn messages_are_passed_on() {
        let (server, mut program) = started();
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "textDocument/hover", "params": {"a": "é"}});
        server.send(to_vec(&ask));
        assert_eq!(program.read(), ask);
        for message in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {"b": [1, "é"]}}),
            json!({"jsonrpc": "2.0", "method": "$/progress", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 0, "method": "workspace/applyEdit", "params": {}}),
        ] {
            program.write(message.clone());
            assert_eq!(program.told(), Output::Message(to_vec(&message)));
        }
    }

    #[test]
    fn what_the_worker_answers() {
        let (server, mut program) = started();
        program.write(json!({"jsonrpc": "2.0", "id": "x", "method": "workspace/configuration", "params": {"items": [{"section": "a.b"}, {"section": "x/y"}, {"section": "c.d"}]}}));
        assert_eq!(program.read(), json!({"jsonrpc": "2.0", "id": "x", "result": [1, true, null]}));
        let watch = json!({"watchers": [{"globPattern": "**/*.py"}]});
        let registration = json!({"registrations": [{"id": "w", "method": "workspace/didChangeWatchedFiles", "registerOptions": watch}]});
        program.write(json!({"jsonrpc": "2.0", "id": 2, "method": "client/registerCapability", "params": registration}));
        assert_eq!(program.read(), json!({"jsonrpc": "2.0", "id": 2, "result": null}));
        let changed = |path: &str| FileEvent { path: path.into(), kind: FileChangeType::CHANGED };
        server.files_changed(&[changed("/p/a.txt")]);
        server.files_changed(&[changed("/p/a.txt"), changed("/p/a.py")]);
        assert_eq!(program.read()["params"], json!({"changes": [{"uri": "file:///p/a.py", "type": 2}]}));
        assert!(program.told.try_recv().is_err());
    }

    #[test]
    fn stopping_asks_the_server() {
        let (server, mut program) = started();
        server.stop();
        let shutdown = program.read();
        assert_eq!(shutdown["method"], "shutdown");
        // What is sent now comes too late.
        server.send(b"{}".to_vec());
        program.write(json!({"jsonrpc": "2.0", "id": shutdown["id"], "result": null}));
        assert_eq!(program.read()["method"], "exit");
        assert_eq!(program.input.recv_timeout(WAIT), Err(mpsc::RecvTimeoutError::Disconnected));
        drop(program.output);
        assert!(program.told.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_server_that_goes_away_while_stopping() {
        let (server, mut program) = started();
        let start = Instant::now();
        server.stop();
        assert_eq!(program.read()["method"], "shutdown");
        drop(program.output);
        while server.lock().outgoing.is_some() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(start.elapsed() < SHUTDOWN_TIMEOUT / 2);
    }

    #[test]
    fn a_server_that_goes_away() {
        let (_server, program) = started();
        drop(program.output);
        assert_eq!(program.told.recv_timeout(WAIT).unwrap(), Output::Ended("The server closed the connection".into()));
    }

    #[test]
    fn a_server_that_fails_to_initialize() {
        let (_server, mut program) = start();
        let id = program.read()["id"].clone();
        program.write(json!({"jsonrpc": "2.0", "id": id, "error": {"code": 1, "message": "broken"}}));
        assert_eq!(program.told(), Output::Ended("The server failed to initialize: broken".into()));
    }

    #[test]
    fn a_program_that_does_not_exist() {
        let (sender, told) = mpsc::channel();
        let _server = RunningServer::start(config("/no/such/server"), Box::new(move |output| drop(sender.send(output))));
        let Output::Ended(error) = told.recv_timeout(WAIT).unwrap() else { panic!("it runs") };
        assert!(error.starts_with("The server did not start"), "{error}");
    }
}
