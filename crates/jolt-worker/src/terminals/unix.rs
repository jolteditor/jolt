//! The worker's side: starts the processes of terminals and connects to them.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use jolt_protocol::{
    FromTerminalProcess, Heard, Pipe, ShowTerminal, StartTerminal, TerminalInfo, TerminalOutput, TerminalStarted, ToTerminalProcess,
    Updates, WorkerPath,
};

use super::process;

/// Connections that show no output. Terminals with a time limit run as long as a worker is connected to them, also those of projects that
/// Jolt hasn't loaded.
static HELD: Mutex<BTreeMap<String, UnixStream>> = Mutex::new(BTreeMap::new());

/// The first argument of the process, followed by the folder of the sockets, the ID and the time limit in seconds, if there is one.
const ARGUMENT: &str = "--terminal-process";

/// Runs the process of a terminal if this program was started as one. Programs that contain a worker call this first.
pub fn run_if_asked() -> Option<ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()? != ARGUMENT {
        return None;
    }
    let (folder, id) = (PathBuf::from(arguments.next()?), arguments.next()?.into_string().ok()?);
    let limit = arguments.next().and_then(|seconds| seconds.to_str()?.parse().ok()).map(Duration::from_secs);
    process::run(&process::Arguments { folder, id, limit });
    Some(ExitCode::SUCCESS)
}

fn folder() -> io::Result<PathBuf> {
    let home = std::env::home_dir().filter(|home| home.is_absolute());
    Ok(home.ok_or_else(|| io::Error::other("The user has no home folder"))?.join(".jolt/terminals"))
}

pub fn start(request: StartTerminal, limit: Option<Duration>) -> TerminalStarted {
    let id = format!("{:x}", crate::first_number());
    match start_process(request, &id, limit) {
        Ok(started) => started,
        Err(error) => TerminalStarted::Failed(error.to_string()),
    }
}

fn start_process(request: StartTerminal, id: &str, limit: Option<Duration>) -> io::Result<TerminalStarted> {
    let folder = folder()?;
    // Only the user may connect.
    DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
    let mut process = Command::new(this_program()?)
        .args([OsStr::new(ARGUMENT), folder.as_os_str(), OsStr::new(id)])
        .args(limit.map(|limit| limit.as_secs().to_string()))
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = process.stdin.take() {
        input.write_all(&request.encoded())?;
    }
    let mut answer = Vec::new();
    if let Some(mut output) = process.stdout.take() {
        output.read_to_end(&mut answer)?;
    }
    // Removes the process from the system's table when it ends.
    thread::Builder::new().stack_size(64 << 10).spawn(move || process.wait())?;
    if limit.is_some() {
        hold(&folder, id);
    }
    TerminalStarted::decoded(&answer).ok_or_else(|| io::Error::other("The process of the terminal ended"))
}

/// Also after an update has replaced or deleted the file.
fn this_program() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") { Ok("/proc/self/exe".into()) } else { std::env::current_exe() }
}

/// Calls `with` with the path of a terminal's socket. The path of a socket can have about 100 bytes.
pub fn with_socket<T>(folder: &Path, id: &str, with: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let path = folder.join(id);
    #[cfg(target_os = "linux")]
    if path.as_os_str().len() > 100 {
        use std::os::fd::AsRawFd as _;
        let folder = fs::File::open(folder)?;
        return with(&PathBuf::from(format!("/proc/self/fd/{}/{id}", folder.as_raw_fd())));
    }
    with(&path)
}

/// The messages of a connection. The socket is closed once `outgoing` is dropped.
pub fn over_socket(socket: UnixStream) -> io::Result<Pipe> {
    /// Closes both directions, as the reading thread has a copy of the socket.
    struct Closing(UnixStream);

    impl io::Write for Closing {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    impl Drop for Closing {
        fn drop(&mut self) {
            drop(self.0.shutdown(std::net::Shutdown::Both));
        }
    }

    Ok(jolt_protocol::over(socket.try_clone()?, Closing(socket)))
}

/// Connects to the process of a terminal. `None` if there is none.
fn connect(folder: &Path, id: &str) -> Option<(TerminalInfo, Pipe)> {
    // An ID from a client must not lead to another folder.
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let socket = with_socket(folder, id, |path| UnixStream::connect(path));
    if let Err(error) = &socket
        && error.kind() == io::ErrorKind::ConnectionRefused
    {
        // The process was killed.
        drop(fs::remove_file(folder.join(id)));
    }
    let pipe = over_socket(socket.ok()?).ok()?;
    match FromTerminalProcess::decoded(&pipe.incoming.recv_blocking().ok()?)? {
        FromTerminalProcess::Info(info) => Some((info, pipe)),
        FromTerminalProcess::Output(_) => None,
    }
}

fn held() -> MutexGuard<'static, BTreeMap<String, UnixStream>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn hold(folder: &Path, id: &str) {
    if let Ok(socket) = with_socket(folder, id, |path| UnixStream::connect(path)) {
        held().insert(id.to_owned(), socket);
    }
}

/// Keeps the running terminals that have a time limit.
pub fn hold_all() {
    let Ok(folder) = folder() else { return };
    list(None).iter().filter(|terminal| terminal.limit_seconds.is_some()).for_each(|terminal| hold(&folder, &terminal.id));
}

/// The terminals of a project, or all, by their age.
pub fn list(project: Option<&WorkerPath>) -> Vec<TerminalInfo> {
    let Ok(folder) = folder() else { return Vec::new() };
    let entries = fs::read_dir(&folder).into_iter().flatten().flatten();
    let mut terminals: Vec<_> = entries
        .filter_map(|entry| Some(connect(&folder, entry.file_name().to_str()?)?.0))
        .filter(|info| project.is_none_or(|project| info.project == *project))
        .collect();
    terminals.sort_by_key(|info| info.started_at);
    // Those that have ended have no socket.
    held().retain(|id, _| folder.join(id).exists());
    terminals
}

/// Passes the output on until the terminal ends or nobody wants the updates.
pub fn show(id: &str, updates: Updates<TerminalOutput>, heard: Heard<ShowTerminal>) {
    let Some((_, Pipe { outgoing, incoming })) = folder().ok().and_then(|folder| connect(&folder, id)) else {
        return updates.tell(TerminalOutput::Missing);
    };
    let send = move |message: ToTerminalProcess| drop(outgoing.try_send(message.encoded().into()));
    send(ToTerminalProcess::Show);
    let input = send.clone();
    heard.each(move |said| input(ToTerminalProcess::Input(said)));
    let closing = incoming.clone();
    updates.on_end(move |_| _ = closing.close());
    while let Ok(message) = incoming.recv_blocking() {
        match FromTerminalProcess::decoded(&message) {
            Some(FromTerminalProcess::Output(output)) => {
                let is_last = matches!(output, TerminalOutput::Exited(_));
                updates.tell(output);
                if is_last {
                    return;
                }
            }
            Some(FromTerminalProcess::Info(_)) | None => {}
        }
    }
    updates.tell(TerminalOutput::Missing);
}

/// Returns once the process has ended.
pub fn stop(id: &str) {
    let Some((_, pipe)) = folder().ok().and_then(|folder| connect(&folder, id)) else { return };
    drop(pipe.outgoing.try_send(ToTerminalProcess::Stop.encoded().into()));
    while pipe.incoming.recv_blocking().is_ok() {}
    held().remove(id);
}

/// Returns once all have ended.
pub fn stop_all() {
    let stopping: Vec<_> = list(None).into_iter().map(|terminal| thread::spawn(move || stop(&terminal.id))).collect();
    stopping.into_iter().for_each(|thread| drop(thread.join()));
}
