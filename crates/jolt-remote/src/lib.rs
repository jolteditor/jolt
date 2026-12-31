//! Connects to servers through the `ssh` of the user's computer, so that their configuration, keys and known hosts apply. A worker
//! there has the projects' files, see `docs/remote.md`.
//!
//! `ssh` runs a short script on the server, which tells its system. Jolt answers with the hash of the worker for that, and sends the worker
//! if the server doesn't have it. The script then becomes the worker's connection, which passes the messages on.

use std::fmt;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jolt_protocol::Pipe;

mod link;
mod questions;
mod ssh_config;
mod workers;

pub use link::{Link, Listener, State};
pub use questions::{Question, QuestionKind, answer_ssh};
pub use ssh_config::{NamedHost, named_hosts};
pub use workers::{WorkerFile, worker_for};

/// Run by the login shell of the user on the server, which may be any. So it is one line, without single quotes, backslashes and
/// exclamation marks. A startup file may print something before it.
const SCRIPT: &str = concat!(
    "echo; echo \"jolt-system 1 $(uname -s) $(uname -m)\"; ",
    "read -r hash size || exit 1; folder=\"$HOME/.jolt/workers/$hash\"; ",
    "if test -x \"$folder/jolt-worker\"; then echo \"jolt-worker 1 there\"; else ",
    // Only the worker's folder is private: the files that it makes for the user are like any of the user's.
    "(umask 077; mkdir -p \"$folder\" && echo \"jolt-worker 1 missing\" && ",
    "head -c \"$size\" | gzip -dc > \"$folder/new.$$\" && chmod 700 \"$folder/new.$$\" && ",
    "mv \"$folder/new.$$\" \"$folder/jolt-worker\") || { rm -f \"$folder/new.$$\"; exit 1; }; fi; ",
    "exec \"$folder/jolt-worker\" connect",
);

/// What a startup file prints at most before the script is heard.
const NOISE: u64 = 64 << 10;

/// How much of what `ssh` and the script complain about is kept.
const COMPLAINTS: usize = 4 << 10;

/// How long `ssh` may take to end after the last message, before it is ended.
const SAYS_GOODBYE: Duration = Duration::from_secs(2);

/// A server, as the user calls it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Server {
    /// A name of the SSH configuration, or a host, with the user's name and an `@` before it if that is another than here.
    pub address: String,
    /// Another port than that of the configuration.
    pub port: Option<u16>,
    /// Whether programs on the server may use the keys of the user's SSH agent.
    pub passes_agent_on: bool,
}

/// How far a connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// `ssh` connects, and may ask the user something.
    LoggingIn,
    /// The worker is sent, so much of its size.
    Installing {
        sent: usize,
        size: usize,
    },
    Starting,
}

/// Why there is no connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// There is no `ssh`, or it can't run.
    NoSsh(String),
    /// What `ssh` or the server says.
    Refused(String),
    /// There is no worker for the server's system and processor, as `uname` calls them.
    Unsupported {
        system: String,
        processor: String,
    },
    Stopped,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSsh(error) => write!(f, "ssh can't run: {error}"),
            Self::Refused(complaint) => f.write_str(complaint),
            Self::Unsupported { system, processor } => write!(f, "{system} on {processor} is not supported"),
            Self::Stopped => f.write_str("stopped"),
        }
    }
}

impl std::error::Error for Failure {}

/// Stops an attempt to connect, or ends the connection that was made.
#[derive(Clone, Default)]
pub struct Stop(Arc<Mutex<Stopping>>);

#[derive(Default)]
struct Stopping {
    is_stopped: bool,
    /// Whether all that was said through the connection is on its way.
    has_sent_all: bool,
    ssh: Option<Arc<Mutex<Child>>>,
}

impl Stop {
    pub fn stop(&self) {
        let ssh = {
            let mut stopping = lock(&self.0);
            stopping.is_stopped = true;
            stopping.ssh.take()
        };
        if let Some(ssh) = ssh {
            end(&mut lock(&ssh));
        }
    }

    /// Leaves the connection the time to say goodbye.
    fn stop_soon(self) {
        thread::spawn(move || {
            thread::sleep(2 * SAYS_GOODBYE);
            self.stop();
        });
    }

    pub fn is_stopped(&self) -> bool {
        lock(&self.0).is_stopped
    }

    fn has_sent_all(&self) -> bool {
        lock(&self.0).has_sent_all
    }
}

/// Ends `ssh` with what it has started, such as the program that `ProxyCommand` names, which may keep its streams open.
fn end(ssh: &mut Child) {
    // Its number may be another's once it has ended.
    if !matches!(ssh.try_wait(), Ok(None)) {
        return;
    }
    #[cfg(unix)]
    if let Some(group) = rustix::process::Pid::from_raw(ssh.id() as i32) {
        _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
    }
    drop(jolt_env::kill_tree(ssh));
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How connections are made.
pub struct Connector {
    /// The program, `ssh` for that on the `PATH`.
    pub ssh: PathBuf,
    /// Jolt's own program, which calls [`answer_ssh`].
    pub asks: PathBuf,
    /// The worker for a system and a processor, as `uname` calls them.
    pub worker: Box<dyn Fn(&str, &str) -> Option<WorkerFile> + Send + Sync>,
}

impl Connector {
    fn command(&self, server: &Server) -> Command {
        let mut command = Command::new(&self.ssh);
        command.args(["-T", "-x", if server.passes_agent_on { "-A" } else { "-a" }]);
        // Messages compress well, and there are many small ones.
        command.arg("-C");
        // What the configuration may have for a terminal's connection: a program of the server or here, and ports, which that one has.
        for option in ["RemoteCommand=none", "PermitLocalCommand=no", "ClearAllForwardings=yes", "ControlMaster=no", "ConnectTimeout=20"] {
            command.args(["-o", option]);
        }
        if let Some(port) = server.port {
            command.args(["-p", &port.to_string()]);
        }
        command.args(["--", &server.address, &format!("exec sh -c '{SCRIPT}'")]);
        command.envs(jolt_env::variables());
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        jolt_env::without_console(&mut command);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
    }

    /// Connects to a server, and installs the worker there if it lacks that. This takes as long as the user needs to answer what `ssh`
    /// asks. `asked` hears of that on another thread.
    pub fn connect(
        &self,
        server: &Server,
        tell: impl Fn(Step),
        asked: Arc<dyn Fn(Question) + Send + Sync>,
        stop: &Stop,
    ) -> Result<Pipe, Failure> {
        tell(Step::LoggingIn);
        let listening = questions::Listening::start(asked).map_err(|error| Failure::NoSsh(error.to_string()))?;
        let mut ssh =
            self.command(server).envs(listening.variables(&self.asks)).spawn().map_err(|error| Failure::NoSsh(error.to_string()))?;
        let (mut to_server, from_server) = (ssh.stdin.take().expect("it is piped"), ssh.stdout.take().expect("it is piped"));
        let complaints = Complaints::listen(ssh.stderr.take().expect("it is piped"));
        let ssh = Arc::new(Mutex::new(ssh));
        let output = Output { from_server, ssh: ssh.clone() };
        {
            let mut stopping = lock(&stop.0);
            if stopping.is_stopped {
                return Err(Failure::Stopped);
            }
            stopping.ssh = Some(ssh);
        }
        let mut output = BufReader::new(output);
        let connected = self.install(&mut output, &mut to_server, &tell);
        match connected {
            // What was read too much is the first of the messages.
            Ok(()) => {
                let ssh = output.get_ref().ssh.clone();
                Ok(jolt_protocol::over(output, Input { to_server: Some(to_server), ssh, stop: stop.clone() }))
            }
            Err(_) if stop.is_stopped() => Err(Failure::Stopped),
            Err(Some(failure)) => Err(failure),
            Err(None) => {
                // Its end is that of the complaints.
                drop((output, to_server));
                Err(Failure::Refused(complaints.last_words()))
            }
        }
    }

    /// Talks with the script until the messages begin. `None` if the connection ended, for a reason that was complained about.
    fn install(&self, output: &mut BufReader<Output>, to_server: &mut impl io::Write, tell: &impl Fn(Step)) -> Result<(), Option<Failure>> {
        let system = line_with("jolt-system 1 ", output).ok_or(None)?;
        let (system, processor) = system.split_once(' ').unwrap_or((&system, ""));
        let worker = (self.worker)(system, processor)
            .ok_or_else(|| Failure::Unsupported { system: system.to_owned(), processor: processor.to_owned() })?;
        let size = worker.packed.len();
        let mut say = |bytes: &[u8]| to_server.write_all(bytes).and_then(|()| to_server.flush()).map_err(|_| None);
        say(format!("{} {size}\n", worker.hash).as_bytes())?;
        if line_with("jolt-worker 1 ", output).ok_or(None)? == "missing" {
            let mut sent = 0;
            for part in worker.packed.chunks(64 << 10) {
                tell(Step::Installing { sent, size });
                say(part)?;
                sent += part.len();
            }
            tell(Step::Installing { sent, size });
        }
        tell(Step::Starting);
        line_with(jolt_protocol::READY, output).map(|_| ()).ok_or(None)
    }
}

/// What follows `start` in the first line that has it. `None` if there is none.
fn line_with(start: &str, output: &mut impl io::BufRead) -> Option<String> {
    let mut output = output.take(NOISE);
    loop {
        let mut line = Vec::new();
        if output.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        if let Some(rest) = String::from_utf8_lossy(&line).strip_prefix(start) {
            return Some(rest.trim_end().to_owned());
        }
    }
}

/// What the server says through `ssh`, which ends once nobody listens any more.
struct Output {
    from_server: std::process::ChildStdout,
    ssh: Arc<Mutex<Child>>,
}

impl Read for Output {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.from_server.read(buffer)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let mut ssh = lock(&self.ssh);
        end(&mut ssh);
        drop(ssh.wait());
    }
}

/// What goes to the server. `ssh` ends with it, also if the server isn't reached any more.
struct Input {
    to_server: Option<std::process::ChildStdin>,
    ssh: Arc<Mutex<Child>>,
    stop: Stop,
}

impl io::Write for Input {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.to_server.as_mut().map_or(Ok(0), |to_server| to_server.write(bytes))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to_server.as_mut().map_or(Ok(()), io::Write::flush)
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.to_server = None;
        lock(&self.stop.0).has_sent_all = true;
        let until = Instant::now() + SAYS_GOODBYE;
        while Instant::now() < until {
            // `Output` has it end once the server has closed the connection.
            if !matches!(lock(&self.ssh).try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        end(&mut lock(&self.ssh));
    }
}

/// What `ssh`, the script and the worker's connection write to their standard error.
struct Complaints {
    text: Arc<Mutex<Vec<u8>>>,
    listening: thread::JoinHandle<()>,
}

impl Complaints {
    fn listen(mut from: impl Read + Send + 'static) -> Self {
        let text = Arc::<Mutex<Vec<u8>>>::default();
        let kept = text.clone();
        let listening = thread::spawn(move || {
            let mut buffer = [0; 1024];
            while let Ok(count @ 1..) = from.read(&mut buffer) {
                log::info!("ssh: {}", String::from_utf8_lossy(&buffer[..count]).trim_end());
                let mut kept = lock(&kept);
                kept.extend(&buffer[..count]);
                let excess = kept.len().saturating_sub(COMPLAINTS);
                kept.drain(..excess);
            }
        });
        Self { text, listening }
    }

    /// Once there are no more.
    fn last_words(self) -> String {
        // Programs that `ssh` started may still have it open.
        let until = Instant::now() + SAYS_GOODBYE;
        while !self.listening.is_finished() && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        let text = String::from_utf8_lossy(&lock(&self.text)).trim().to_owned();
        if text.is_empty() { "the connection was closed".to_owned() } else { text }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_can_be_quoted_for_any_shell() {
        assert!(!SCRIPT.contains(['\'', '\\', '!', '\n']));
    }

    #[test]
    fn an_address_is_no_option() {
        let connector = Connector { ssh: "ssh".into(), asks: "jolt".into(), worker: Box::new(|_, _| None) };
        let server = Server { address: "-oProxyCommand=x".into(), port: Some(2222), passes_agent_on: false };
        let command = connector.command(&server);
        let arguments: Vec<_> = command.get_args().map(|argument| argument.to_str().unwrap()).collect();
        let end = arguments.iter().position(|argument| *argument == "--").unwrap();
        assert_eq!((arguments[end - 2], arguments[end - 1], arguments[end + 1]), ("-p", "2222", "-oProxyCommand=x"));
        assert!(arguments.contains(&"-a") && !arguments.contains(&"-A"));
    }

    #[test]
    fn what_startup_files_print_is_skipped() {
        let mut output = &b"Welcome!\nLast login\n\njolt-system 1 Linux x86_64\r\nnext"[..];
        assert_eq!(line_with("jolt-system 1 ", &mut output).as_deref(), Some("Linux x86_64"));
        assert_eq!(output, b"next");
        assert_eq!(line_with("jolt-system 1 ", &mut output), None);
        let mut much = vec![b'a'; NOISE as usize];
        much.extend(b"\njolt-system 1 Linux x86_64\n");
        assert_eq!(line_with("jolt-system 1 ", &mut &much[..]), None);
    }
}
