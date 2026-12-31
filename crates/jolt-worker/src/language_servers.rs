//! The language servers of projects. The plugins say which there are, and where to find them.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jolt_env::resources::Processes;
use jolt_git::Progress;
use jolt_lsp::{DocumentationLayout, FileChangeType, FileEvent, Output, RunningServer, ServerCommand, ServerConfig, WeakServer};
use jolt_plugins::{Command, Plugin, ServerSource};
use jolt_protocol::{
    DiskChangeKind, DiskChanges, End, Heard, InstallLanguageServer, LanguageServer, LanguageServerActionKind, LanguageServerId,
    LanguageServerInstallation, LanguageServerOutput, LanguageServerSource, RunLanguageServer, Updates, WorkerPath,
};

use crate::disk_changes::Watching;
use crate::folders::{Projects, read_exclusions};
use crate::{parallel, path_buf};

/// How often to look whether an installation has ended.
const INSTALL_POLL: Duration = Duration::from_millis(100);

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Those that the plugins know.
pub fn list() -> Vec<LanguageServer> {
    let of_plugin = |plugin: &'static Plugin| plugin.servers().iter().map(|server| described(plugin, server));
    jolt_plugins::bundled().iter().flat_map(of_plugin).collect()
}

fn described(plugin: &Plugin, server: &jolt_plugins::Server) -> LanguageServer {
    LanguageServer {
        id: LanguageServerId { plugin: plugin.name().to_owned(), server: server.id.clone() },
        name: server.name.clone(),
        installed_as: server.installed_as.clone(),
        languages: server.languages.clone(),
        file_patterns: server.file_patterns.clone(),
        documentation: match server.documentation_layout {
            jolt_plugins::DocumentationLayout::SignatureFirst => DocumentationLayout::SignatureFirst,
            jolt_plugins::DocumentationLayout::PathAndSignature => DocumentationLayout::PathAndSignature,
            jolt_plugins::DocumentationLayout::SignatureLast => DocumentationLayout::SignatureLast,
        },
        saved_text_sources: server.saved_text_sources.clone(),
        check_progress: server.check_progress.clone(),
        formats_on_typing: server.formats_on_typing,
        switches_source_and_header: server.switches_source_and_header,
        action_kinds: server
            .action_kinds
            .iter()
            .map(|(id_start, kind)| LanguageServerActionKind { id_start: id_start.clone(), kind: kind.clone() })
            .collect(),
    }
}

/// A server that a plugin looks for in a project.
struct Wanted {
    plugin: &'static Plugin,
    server: &'static jolt_plugins::Server,
    project: jolt_plugins::Project,
}

impl Wanted {
    fn new(folder: &WorkerPath, id: &LanguageServerId, default_exclusions: Vec<String>) -> Option<Self> {
        let plugin = jolt_plugins::bundled().iter().find(|plugin| plugin.name() == id.plugin)?;
        let server = plugin.servers().iter().find(|server| server.id == id.server)?;
        let root = path_buf(folder);
        let folder = root.clone();
        let find_files = move |name: &str| {
            let mut files = parallel::walk_files(&folder, Some(&read_exclusions(&folder, default_exclusions.clone())));
            files.retain(|file| file.file_name().is_some_and(|file| file == name));
            files
        };
        Some(Self { plugin, server, project: jolt_plugins::Project { root, find_files: Arc::new(find_files) } })
    }

    fn locate(&self) -> Result<ServerSource, String> {
        self.plugin.locate(&self.server.id, &self.project).map_err(|error| format!("{error:#}"))
    }

    /// The server's settings, as its plugin gives them.
    fn config(&self, command: Command) -> ServerConfig {
        let id = &self.server.id;
        // A server without its options still does most of its work.
        let parsed = |what: &str, text: Result<Option<String>, String>| -> Option<serde_json::Value> {
            let value = text.and_then(|text| text.map(|text| serde_json::from_str(&text)).transpose().map_err(|error| error.to_string()));
            value.inspect_err(|error| log::error!("{}: no {what}: {error}", self.server.name)).ok()?
        };
        let initialization = self.plugin.initialization_options(id, &self.project).map_err(|error| format!("{error:#}"));
        let configuration = self.plugin.configuration(id, &self.project).map_err(|error| format!("{error:#}"));
        let root = &self.project.root;
        ServerConfig {
            name: self.server.name.clone(),
            command: ServerCommand { program: command.program.into(), args: command.args, env: command.env, folder: root.clone() },
            roots: vec![root.clone()],
            initialization_options: parsed("initialization options", initialization),
            configuration: parsed("configuration", configuration),
        }
    }
}

/// Those that run, for all sessions.
#[derive(Clone, Default)]
pub struct Running {
    servers: Arc<Mutex<Vec<Server>>>,
    /// How long a server runs after the Jolt that used it has left, for the next one.
    kept_for: Duration,
}

struct Server {
    root: PathBuf,
    id: LanguageServerId,
    running: WeakServer,
    /// The changes on the disk that it is told.
    watching: Watching,
    /// Since when nobody uses it.
    unused_since: Option<Instant>,
}

impl Server {
    fn stop(self) {
        if let Some(server) = self.running.upgrade() {
            server.stop();
        }
        self.watching.look_who_watches();
    }

    fn is(&self, server: &RunningServer) -> bool {
        self.running.upgrade().is_some_and(|running| running.is(server))
    }
}

impl Running {
    pub fn new(kept_for: Duration) -> Self {
        Self { servers: Arc::default(), kept_for }
    }

    /// Runs a server until the request is cancelled, or for a while after the Jolt that asked has left.
    pub fn run(
        &self,
        request: RunLanguageServer,
        updates: Updates<LanguageServerOutput>,
        heard: Heard<RunLanguageServer>,
        projects: &Projects,
    ) {
        let RunLanguageServer { folder, server: id, default_exclusions } = request;
        let Some(wanted) = Wanted::new(&folder, &id, default_exclusions) else {
            return updates.tell(LanguageServerOutput::Failed(format!("No plugin has the server {}", id.server)));
        };
        let command = match wanted.locate() {
            Ok(ServerSource::Installed(command)) => command,
            Ok(source) => return updates.tell(missing(source)),
            Err(error) => return updates.tell(LanguageServerOutput::Failed(error)),
        };
        let config = wanted.config(command);
        if !updates.are_wanted() {
            return;
        }
        updates.tell(LanguageServerOutput::Starting);
        let root = wanted.project.root;
        let server = self.take_unused(&root, &id, &config).unwrap_or_else(|| self.start(root, id, config, projects));
        let updates = Arc::new(updates);
        let told = updates.clone();
        server.hear(Box::new(move |output| {
            told.tell(match output {
                Output::Running(answer) => LanguageServerOutput::Running(answer),
                Output::Message(message) => LanguageServerOutput::Message(message),
                Output::Errors(text) => LanguageServerOutput::Errors(text),
                Output::Ended(reason) => LanguageServerOutput::Ended(reason),
            });
        }));
        let (this, weak) = (self.clone(), server.downgrade());
        heard.each(move |message| server.send(message.0));
        updates.on_end(move |end| {
            let Some(server) = weak.upgrade() else { return };
            match end {
                End::Left if !this.kept_for.is_zero() => this.keep(&server),
                End::Left | End::Cancelled => this.take(|running| running.is(&server)).into_iter().for_each(Server::stop),
            }
        });
    }

    /// A server that a Jolt has left. One that was started in another way than it would be now is stopped.
    fn take_unused(&self, root: &Path, id: &LanguageServerId, config: &ServerConfig) -> Option<RunningServer> {
        let mut servers = lock(&self.servers);
        let is_wanted = |server: &Server| server.unused_since.is_some() && server.root == root && server.id == *id;
        let index = servers.iter().position(is_wanted)?;
        let server = servers[index].running.upgrade().filter(|server| !server.has_ended() && server.config() == config);
        match server {
            Some(_) => servers[index].unused_since = None,
            None => servers.swap_remove(index).stop(),
        }
        server
    }

    fn start(&self, root: PathBuf, id: LanguageServerId, config: ServerConfig, projects: &Projects) -> RunningServer {
        let server = RunningServer::start(config);
        let running = server.downgrade();
        let watching = projects.on_changes(&root, {
            let running = running.clone();
            move |changes| {
                let Some(server) = running.upgrade().filter(|server| !server.has_ended()) else { return false };
                if let Some(changes) = changes {
                    server.files_changed(&events(changes));
                }
                true
            }
        });
        // Those that have ended by themselves.
        drop(self.take(|server| server.running.upgrade().is_none_or(|server| server.has_ended())));
        lock(&self.servers).push(Server { root, id, running, watching, unused_since: None });
        server
    }

    /// Lets a server go on that its Jolt has left, and stops it if no other one uses it in time.
    fn keep(&self, server: &RunningServer) {
        let since = Instant::now();
        let mut servers = lock(&self.servers);
        let Some(kept) = servers.iter_mut().find(|running| running.is(server)) else { return };
        kept.unused_since = Some(since);
        // Nobody can take it up before.
        server.leave();
        drop(servers);
        let (this, server) = (self.clone(), server.downgrade());
        thread::spawn(move || {
            thread::sleep(this.kept_for);
            let Some(server) = server.upgrade() else { return };
            let unused = this.take(|running| running.is(&server) && running.unused_since == Some(since));
            unused.into_iter().for_each(|unused| {
                log::info!("{server}: nobody has used it for {:?}", this.kept_for);
                unused.stop();
            });
        });
    }

    fn take(&self, is_taken: impl Fn(&Server) -> bool) -> Vec<Server> {
        lock(&self.servers).extract_if(.., |server| is_taken(server)).collect()
    }

    pub fn stop_all(&self) {
        self.take(|_| true).into_iter().for_each(Server::stop);
    }

    /// The memory of a project's servers, in bytes.
    pub fn memory(&self, root: &Path, processes: &Processes) -> u64 {
        let servers: Vec<_> =
            lock(&self.servers).iter().filter(|server| server.root == root).filter_map(|server| server.running.upgrade()).collect();
        servers.iter().filter_map(RunningServer::process).map(|process| processes.memory(process)).sum()
    }
}

fn events(changes: &DiskChanges) -> Vec<FileEvent> {
    let kind = |kind| match kind {
        DiskChangeKind::Created => FileChangeType::CREATED,
        DiskChangeKind::Changed => FileChangeType::CHANGED,
        DiskChangeKind::Deleted => FileChangeType::DELETED,
    };
    changes.files.iter().map(|file| FileEvent { path: path_buf(&file.path), kind: kind(file.kind) }).collect()
}

/// What is told of a server that isn't there.
fn missing(source: ServerSource) -> LanguageServerOutput {
    LanguageServerOutput::Missing(match source {
        ServerSource::Install(command) => {
            LanguageServerSource::Command([vec![program_name(&command.program)], command.args].concat().join(" "))
        }
        ServerSource::Download(download) => LanguageServerSource::Download(download.url),
        ServerSource::Unavailable(reason) => LanguageServerSource::Unavailable(reason),
        // `locate` gives neither of these here.
        ServerSource::Installed(_) | ServerSource::Npm(_) => return LanguageServerOutput::Failed("The plugin has no server".into()),
    })
}

/// Installs a server, unless it is there by now.
pub fn install(request: InstallLanguageServer, progress: &Progress) -> LanguageServerInstallation {
    let InstallLanguageServer { folder, server, default_exclusions } = request;
    let Some(wanted) = Wanted::new(&folder, &server, default_exclusions) else {
        return LanguageServerInstallation::Failed(format!("No plugin has the server {}", server.server));
    };
    let command = match wanted.locate() {
        Ok(ServerSource::Install(command)) => command,
        Ok(ServerSource::Installed(_)) => return LanguageServerInstallation::Installed,
        Ok(_) => return LanguageServerInstallation::Failed("There is no command to install it".into()),
        Err(error) => return LanguageServerInstallation::Failed(error),
    };
    match run_installer(&command, &wanted.project.root, || progress.is_cancelled()) {
        Ok(true) => LanguageServerInstallation::Installed,
        Ok(false) => LanguageServerInstallation::Stopped,
        Err(error) => LanguageServerInstallation::Failed(error.to_string()),
    }
}

/// Runs a command that installs a server. False if the user stopped it.
fn run_installer(command: &Command, root: &Path, is_stopped: impl Fn() -> bool) -> io::Result<bool> {
    let output = tempfile::NamedTempFile::new()?;
    let mut process = std::process::Command::new(&command.program);
    process.args(&command.args).envs(jolt_env::variables()).envs(command.env.iter().map(|(name, value)| (name, value)));
    process.current_dir(root).stdin(Stdio::null()).stdout(output.reopen()?).stderr(output.reopen()?);
    let mut process = jolt_env::without_console(&mut process).spawn()?;
    let status = loop {
        if let Some(status) = process.try_wait()? {
            break status;
        }
        if is_stopped() {
            jolt_env::kill_tree(&mut process)?;
            process.wait()?;
            return Ok(false);
        }
        std::thread::sleep(INSTALL_POLL);
    };
    if status.success() {
        return Ok(true);
    }
    let text = std::fs::read(output.path()).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    log::warn!("{} ended with {status}: {text}", command.program);
    let last = text.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    Err(io::Error::other(format!("{} ended with {status}: {last}", program_name(&command.program))))
}

fn program_name(program: &str) -> String {
    Path::new(program).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{on_worker, with_worker};
    use futures::executor::block_on;
    use jolt_protocol::ListLanguageServers;

    #[test]
    fn the_servers_of_plugins() {
        with_worker(|client, _| {
            let servers = block_on(client.ask(ListLanguageServers {})).unwrap();
            let rust = servers.iter().find(|server| server.id.plugin == "rust").unwrap();
            assert_eq!((rust.id.server.as_str(), &rust.file_patterns[..]), ("rust-analyzer", &["*.rs".to_owned()][..]));
            assert_eq!(rust.documentation, DocumentationLayout::PathAndSignature);
        });
    }

    #[test]
    fn a_server_that_no_plugin_has() {
        with_worker(|client, root| {
            let server = LanguageServerId { plugin: "rust".into(), server: "no".into() };
            let (mut told, _) = client.talk(RunLanguageServer { folder: on_worker(root), server, default_exclusions: Vec::new() });
            assert!(matches!(block_on(told.next()), Some(LanguageServerOutput::Failed(_))));
        });
    }

    #[cfg(unix)]
    mod made_up {
        use std::os::unix::fs::PermissionsExt as _;

        use jolt_protocol::{Client, Speaker, ToLanguageServer, Watching, pipe};

        use super::*;

        const PROGRESS: &str = r#"{"method":"$/progress","params":{"token":1,"value":{"kind":"begin","title":"a"}}}"#;

        /// Puts a server into the project. It says that it is initialized, and starts a progress. It keeps what it is sent.
        fn install(root: &Path) {
            let message = |text: &str| format!("printf 'Content-Length: {}\\r\\n\\r\\n%s' '{text}'\n", text.len());
            let watches = r#"{"id":1,"method":"client/registerCapability","params":{"registrations":[{"id":"a","method":"workspace/didChangeWatchedFiles","registerOptions":{"watchers":[{"globPattern":"**/*.py"}]}}]}}"#;
            let answer = r#"{"id":0,"result":{"capabilities":{}}}"#;
            let says = [answer, watches, PROGRESS].map(message).concat();
            let script = format!("#!/bin/sh\necho started $* >> starts\necho warning >&2\n{says}cat >> received\n");
            let program = root.join(".venv/bin/ruff");
            std::fs::create_dir_all(program.parent().unwrap()).unwrap();
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn run(client: &Client, root: &Path) -> (Watching<RunLanguageServer>, Speaker<RunLanguageServer>) {
            let servers = block_on(client.ask(ListLanguageServers {})).unwrap();
            let server = servers.into_iter().find(|server| server.id.server == "ruff").unwrap().id;
            client.talk(RunLanguageServer { folder: on_worker(root), server, default_exclusions: Vec::new() })
        }

        /// Whether the server says that it runs, and has started a progress.
        fn says_all(told: &mut Watching<RunLanguageServer>) -> bool {
            let mut outputs: Vec<_> = (0..4).map(|_| block_on(told.next()).unwrap()).collect();
            // This comes on another thread.
            outputs.retain(|output| *output != LanguageServerOutput::Errors("warning\n".into()));
            let running = LanguageServerOutput::Running(br#"{"capabilities":{}}"#.to_vec());
            outputs == [LanguageServerOutput::Starting, running, LanguageServerOutput::Message(PROGRESS.into())]
        }

        fn has(file: &Path, what: &str) -> bool {
            let mut tries = std::iter::repeat_with(|| std::fs::read_to_string(file).unwrap_or_default()).take(1000);
            tries.any(|text| {
                std::thread::sleep(Duration::from_millis(10));
                text.contains(what)
            })
        }

        #[test]
        fn a_server_runs_until_nobody_hears_it() {
            with_worker(|client, root| {
                install(root);
                let (mut told, speaker) = run(client, root);
                assert!(says_all(&mut told));
                speaker.say(ToLanguageServer(b"{\"one\":1}".to_vec()));
                let received = root.join("received");
                assert!(has(&received, "Content-Length: 9\r\n\r\n{\"one\":1}"));
                drop(told);
                assert!(has(&received, "\"shutdown\""));
            });
        }

        /// Runs `use_it` with a client that then leaves.
        fn with_session(running: &Running, use_it: impl FnOnce(&Client)) {
            let (here, there) = pipe();
            let (client, read_answers) = Client::over(here);
            let spawn = |task| _ = std::thread::spawn(|| block_on(task));
            let running = running.clone();
            let worker = std::thread::spawn(move || block_on(crate::serve(there, crate::Settings::default(), running, spawn)));
            let answers = std::thread::spawn(move || block_on(read_answers));
            use_it(&client);
            client.leave();
            drop(client);
            worker.join().unwrap();
            answers.join().unwrap();
        }

        #[test]
        fn a_server_waits_for_the_next_jolt() {
            let folder = tempfile::tempdir().unwrap();
            let root = &dunce::canonicalize(folder.path()).unwrap();
            install(root);
            let running = Running::new(Duration::from_secs(60));
            let received = root.join("received");
            with_session(&running, |client| {
                let (mut told, speaker) = run(client, root);
                assert!(says_all(&mut told));
                let open = r#"{"method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///a"}}}"#;
                speaker.say(ToLanguageServer(open.into()));
                assert!(has(&received, "didOpen"));
                client.prepare_to_leave();
            });
            assert!(has(&received, "didClose"));
            std::fs::write(root.join("new.py"), "").unwrap();
            assert!(has(&received, "new.py"), "changes on the disk are told meanwhile");
            with_session(&running, |client| {
                let (mut told, _speaker) = run(client, root);
                assert!(says_all(&mut told));
                let starts = std::fs::read_to_string(root.join("starts")).unwrap();
                assert_eq!(starts.matches("started server").count(), 1, "{starts}");
                drop(told);
                assert!(has(&received, "\"shutdown\""));
            });
            assert!(lock(&running.servers).is_empty());
        }

        #[test]
        fn a_server_that_nobody_uses_again() {
            let folder = tempfile::tempdir().unwrap();
            let root = &dunce::canonicalize(folder.path()).unwrap();
            install(root);
            for kept_for in [Duration::ZERO, Duration::from_millis(300)] {
                let running = Running::new(kept_for);
                with_session(&running, |client| {
                    let (mut told, _speaker) = run(client, root);
                    assert!(says_all(&mut told));
                    client.prepare_to_leave();
                });
                assert!(has(&root.join("received"), "\"shutdown\""));
                assert!(lock(&running.servers).is_empty());
                std::fs::remove_file(root.join("received")).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn installers() {
        let run = |script: &str, stop: bool| {
            let command = Command { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], env: Vec::new() };
            run_installer(&command, Path::new("/"), || stop)
        };
        assert!(run("exit 0", false).unwrap());
        assert!(!run("exec sleep 30", true).unwrap());
        let error = run("echo one; echo two >&2; exit 3", false).unwrap_err().to_string();
        assert!(error.starts_with("sh ended with") && error.ends_with(": two"), "{error}");
    }
}
