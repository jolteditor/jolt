// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/bootstrap/src/com/intellij/platform/ide/bootstrap/DirectoryLock.java.

//! Lets one Jolt run for each pair of folders for settings and caches. A second start gives its command line to the first and
//! ends with the answer.
//!
//! Where IntelliJ looks whether the process whose number is in the lock file still runs, this locks the file itself: the
//! system lets go of that when the process ends, however it does, and no other process can be taken for it.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

/// `SpecialConfigFiles.LOCK_FILE` and `PORT_FILE`.
const LOCK_FILE: &str = ".lock";
const PORT_FILE: &str = ".port";
const PID_FILE: &str = ".pid";
/// The longest path of a socket is a little over 100 bytes.
const UDS_PATH_LENGTH_LIMIT: usize = 100;
const MARKER: u32 = 0xFACADE;
/// Nobody else writes to the socket, but a length that makes no sense must not take all the memory.
const LONGEST_PACKET: u32 = 16 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(50);
const SERVER_THREAD_NAME: &str = "External Command Listener";
const ACK: &str = "<<ACK>>";

/// `CliResult`: what a command line came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub code: u8,
    /// For the terminal.
    pub message: String,
}

/// A command line of another start, with the folder it was given in.
pub struct Request {
    pub folder: PathBuf,
    pub arguments: Vec<OsString>,
    answer: std::sync::mpsc::Sender<Answer>,
}

impl Request {
    pub fn answer(self, answer: Answer) {
        // The other process may be gone.
        let _ = self.answer.send(answer);
    }
}

/// How a start goes on.
pub enum Start {
    /// This is the only Jolt, until it drops the lock.
    First(Lock),
    /// Another one has done what the command line asks for.
    Other(Answer),
    /// Another one has the lock, and doesn't answer.
    Stuck { process: Option<u32> },
}

pub type Requests = futures::channel::mpsc::UnboundedReceiver<Request>;

/// What the only Jolt has.
pub struct Lock {
    /// Goes first, so that its files can't be those of a Jolt that starts then.
    pub listening: Listening,
    pub requests: Requests,
    /// Locked as long as it is open.
    pub file: File,
}

/// Others find the socket while this is there.
pub struct Listening {
    port_file: PathBuf,
    /// Where the socket is, if the path of `port_file` is too long for one.
    redirected: Option<PathBuf>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        for path in self.redirected.iter().chain([&self.port_file]) {
            let _ = fs::remove_file(path);
        }
    }
}

struct Folders<'a> {
    config: &'a Path,
    caches: &'a Path,
}

impl Folders<'_> {
    fn port_file(&self) -> PathBuf {
        self.caches.join(PORT_FILE)
    }

    /// `tryListen`, with the lock already held.
    fn listen(&self, file: File) -> io::Result<Lock> {
        let port_file = self.port_file();
        // What a Jolt that was killed left behind.
        if let Ok(path) = redirection(&port_file) {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_file(&port_file);
        fs::write(self.caches.join(PID_FILE), std::process::id().to_string())?;

        let redirected = is_long(&port_file).then(|| {
            // Not the user's folder for temporary files, whose path may be long too.
            let folder = if cfg!(windows) { std::env::temp_dir() } else { PathBuf::from("/tmp") };
            folder.join(format!(".jolt_redirected_port_{}", std::process::id()))
        });
        let address = redirected.as_ref().unwrap_or(&port_file);
        if redirected.is_some() {
            let _ = fs::remove_file(address);
        }
        let listener = UnixListener::bind(address)?;
        #[cfg(unix)]
        fs::set_permissions(address, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        if let Some(address) = &redirected {
            fs::write(&port_file, address.to_string_lossy().as_bytes())?;
        }

        let (sender, requests) = futures::channel::mpsc::unbounded();
        std::thread::Builder::new().name(SERVER_THREAD_NAME.into()).spawn(move || accept(&listener, &sender))?;
        Ok(Lock { listening: Listening { port_file, redirected }, requests, file })
    }

    /// `tryConnect`.
    fn connect(&self, folder: &Path, arguments: &[OsString]) -> io::Result<Answer> {
        let port_file = self.port_file();
        let address = if is_long(&port_file) { redirection(&port_file)? } else { port_file };
        let mut stream = UnixStream::connect(address)?;
        stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        allow_activation();
        let folder = folder.as_os_str().to_owned();
        send(&mut stream, std::iter::once(&folder).chain(arguments))?;
        if receive(&mut stream)? != [ACK] {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "malformed acknowledgement"));
        }
        // The answer may take as long as the other Jolt is busy. macOS refuses this once the other end is closed, but then the
        // answer is there already, and asking again would do everything twice.
        let _ = stream.set_read_timeout(None);
        let answer = receive(&mut stream)?;
        let [code, message] = answer.as_slice() else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "malformed answer"));
        };
        let code = code.to_str().and_then(|code| code.parse().ok()).unwrap_or(1);
        Ok(Answer { code, message: message.to_string_lossy().into_owned() })
    }

    /// `lockOrActivate`.
    fn lock_or_activate(&self, folder: &Path, arguments: &[OsString], longest: Duration) -> io::Result<Start> {
        fs::create_dir_all(self.config)?;
        fs::create_dir_all(self.caches)?;
        let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(self.config.join(LOCK_FILE))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return self.listen(file).map(Start::First),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => return Err(error),
            }
            if let Ok(answer) = self.connect(folder, arguments) {
                return Ok(Start::Other(answer));
            }
            // It is starting up and doesn't listen yet, or shutting down and lets go of the lock in a moment.
            if start.elapsed() >= longest {
                let process = fs::read_to_string(self.caches.join(PID_FILE)).ok().and_then(|process| process.parse().ok());
                return Ok(Start::Stuck { process });
            }
            std::thread::sleep(POLL);
        }
    }
}

/// The folders that this Jolt is the only one to use.
fn with_folders<T>(run: impl FnOnce(Folders) -> io::Result<T>) -> io::Result<T> {
    let missing = || io::Error::other("no home folder");
    let (config, caches) = (jolt_settings::config_dir().ok_or_else(missing)?, jolt_settings::caches_dir().ok_or_else(missing)?);
    run(Folders { config: &config, caches: &caches })
}

/// Becomes the only Jolt, or gives the command line to the one there is.
pub fn lock_or_activate(folder: &Path, arguments: &[OsString]) -> io::Result<Start> {
    with_folders(|folders| folders.lock_or_activate(folder, arguments, CONNECT_TIMEOUT))
}

/// `bootstrap.error.still.running`, for the user.
pub fn still_running(process: Option<u32>) -> String {
    let process = process.map_or_else(String::new, |process| format!(" ({process})"));
    format!(
        "Process \"{}\"{process} is still running and does not respond.\n\nIf it is starting up or shutting down, please try again later.\n\
         If the process seems stuck, please try killing it (WARNING: unsaved data might be lost).",
        crate::updates::product()
    )
}

/// Gives the command line to the Jolt that runs or is starting, if there is one that answers.
#[cfg(target_os = "macos")]
pub fn activate(folder: &Path, arguments: &[OsString]) -> Option<Answer> {
    let start = Instant::now();
    loop {
        if let Ok(answer) = with_folders(|folders| folders.connect(folder, arguments)) {
            return Some(answer);
        }
        if !is_running() || start.elapsed() >= CONNECT_TIMEOUT {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// Waits for the Jolt that was started, so that the next command finds it. That takes long when macOS checks a new version.
#[cfg(target_os = "macos")]
pub fn wait_until_running() {
    let start = Instant::now();
    while !is_running() && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(POLL);
    }
}

/// Whether a Jolt has the lock.
#[cfg(target_os = "macos")]
fn is_running() -> bool {
    let locked =
        with_folders(|folders| Ok(matches!(File::open(folders.config.join(LOCK_FILE))?.try_lock(), Err(TryLockError::WouldBlock))));
    locked.unwrap_or(false)
}

fn is_long(path: &Path) -> bool {
    path.as_os_str().len() > UDS_PATH_LENGTH_LIMIT
}

/// The path that the file at `port_file` names. Where that is the socket itself, it can't be read.
fn redirection(port_file: &Path) -> io::Result<PathBuf> {
    fs::read_to_string(port_file).map(PathBuf::from)
}

/// Windows doesn't let a program come to the front by itself, but the one in front may let others do so.
pub fn allow_activation() {
    // SAFETY: it takes no pointers.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// `acceptConnections`.
fn accept(listener: &UnixListener, requests: &futures::channel::mpsc::UnboundedSender<Request>) {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let requests = requests.clone();
                std::thread::spawn(move || {
                    if let Err(error) = handle(stream, &requests) {
                        log::warn!("cannot answer another start of the program: {error}");
                    }
                });
            }
            Err(error) => {
                log::warn!("cannot accept another start of the program: {error}");
                std::thread::sleep(POLL);
            }
        }
    }
}

/// `handleConnection`.
fn handle(mut stream: UnixStream, requests: &futures::channel::mpsc::UnboundedSender<Request>) -> io::Result<()> {
    stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
    let mut lines = receive(&mut stream)?.into_iter();
    let folder = PathBuf::from(lines.next().unwrap_or_default());
    send(&mut stream, &[ACK.into()])?;
    let (answer, answered) = std::sync::mpsc::channel();
    let sent = requests.unbounded_send(Request { folder, arguments: lines.collect(), answer });
    // Nobody answers once Jolt quits.
    let answer = sent.ok().and_then(|()| answered.recv().ok()).unwrap_or(Answer { code: 1, message: String::new() });
    send(&mut stream, &[answer.code.to_string().into(), answer.message.into()])
}

/// `sendLines`: the marker, the length of what follows, and each line after its own length.
fn send<'a>(stream: &mut impl Write, lines: impl IntoIterator<Item = &'a OsString>) -> io::Result<()> {
    let mut packet = Vec::new();
    for line in lines {
        let line = to_bytes(line);
        packet.extend((line.len() as u32).to_be_bytes());
        packet.extend(line);
    }
    let mut header = MARKER.to_be_bytes().to_vec();
    header.extend((packet.len() as u32).to_be_bytes());
    stream.write_all(&header)?;
    stream.write_all(&packet)?;
    stream.flush()
}

/// `receiveLines`.
fn receive(stream: &mut impl Read) -> io::Result<Vec<OsString>> {
    let invalid = |text: &str| io::Error::new(io::ErrorKind::InvalidData, text.to_owned());
    let mut number = [0; 4];
    stream.read_exact(&mut number)?;
    if u32::from_be_bytes(number) != MARKER {
        return Err(invalid("invalid marker"));
    }
    stream.read_exact(&mut number)?;
    let length = u32::from_be_bytes(number);
    if length > LONGEST_PACKET {
        return Err(invalid("too long a packet"));
    }
    let mut packet = vec![0; length as usize];
    stream.read_exact(&mut packet)?;
    let mut lines = Vec::new();
    let mut rest = packet.as_slice();
    while let Some((number, after)) = rest.split_first_chunk::<4>() {
        let (line, after) = after.split_at_checked(u32::from_be_bytes(*number) as usize).ok_or_else(|| invalid("a line is cut off"))?;
        lines.push(from_bytes(line));
        rest = after;
    }
    Ok(lines)
}

/// Paths are bytes on Unix. On Windows those that aren't valid Unicode are lost.
#[cfg(unix)]
fn to_bytes(text: &std::ffi::OsStr) -> Vec<u8> {
    std::os::unix::ffi::OsStrExt::as_bytes(text).to_vec()
}

#[cfg(windows)]
fn to_bytes(text: &std::ffi::OsStr) -> Vec<u8> {
    text.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
fn from_bytes(text: &[u8]) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(text.to_vec())
}

#[cfg(windows)]
fn from_bytes(text: &[u8]) -> OsString {
    String::from_utf8_lossy(text).into_owned().into()
}

#[cfg(test)]
mod tests {
    use futures::StreamExt as _;

    use super::*;

    const SHORT: Duration = Duration::from_millis(200);

    /// Folders that go with the test. On macOS those for temporary files have long paths.
    struct Test(PathBuf);

    impl Test {
        fn new(name: &str) -> Self {
            let base = if cfg!(windows) { std::env::temp_dir() } else { PathBuf::from("/tmp") };
            let folder = base.join(format!("jolt-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        fn start(&self, folder: &str, arguments: &[&str]) -> Start {
            let (config, caches) = (self.0.join("config"), self.0.join("caches"));
            let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
            Folders { config: &config, caches: &caches }.lock_or_activate(Path::new(folder), &arguments, SHORT).unwrap()
        }

        fn first(&self) -> Lock {
            match self.start("/", &[]) {
                Start::First(lock) => lock,
                Start::Other(answer) => panic!("another one answered {answer:?}"),
                Start::Stuck { process } => panic!("{process:?} is stuck"),
            }
        }
    }

    impl Drop for Test {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn answers_the_next(test: &Test) {
        let Lock { listening, mut requests, file } = test.first();
        let server = std::thread::spawn(move || {
            let request = futures::executor::block_on(requests.next()).unwrap();
            let seen = (request.folder.clone(), request.arguments.clone());
            request.answer(Answer { code: 3, message: "two\nlines, \u{e9}".into() });
            seen
        });
        let Start::Other(answer) = test.start("/some where", &["", "a b", "\u{e9}"]) else { panic!("it is the first") };
        assert_eq!(answer, Answer { code: 3, message: "two\nlines, \u{e9}".into() });
        let (folder, arguments) = server.join().unwrap();
        assert_eq!((folder, arguments), (PathBuf::from("/some where"), ["", "a b", "\u{e9}"].map(OsString::from).to_vec()));
        drop((listening, file));
        drop(test.first());
    }

    #[test]
    fn a_second_start_gets_the_answer_of_the_first() {
        answers_the_next(&Test::new("two"));
        // With a path that is too long for a socket.
        answers_the_next(&Test::new(&"long".repeat(25)));
    }

    #[test]
    fn what_a_killed_jolt_left_is_no_hindrance() {
        let test = Test::new("killed");
        let caches = test.0.join("caches");
        fs::create_dir_all(&caches).unwrap();
        // The socket stays in the folder, and nobody listens.
        drop(UnixListener::bind(caches.join(PORT_FILE)).unwrap());
        assert!(caches.join(PORT_FILE).symlink_metadata().is_ok());
        drop(test.first());
        assert!(caches.join(PORT_FILE).symlink_metadata().is_err());
    }

    #[test]
    fn one_that_does_not_answer_is_stuck() {
        let test = Test::new("stuck");
        let lock = test.first();
        fs::remove_file(&lock.listening.port_file).unwrap();
        assert!(matches!(test.start("/", &[]), Start::Stuck { process: Some(process) } if process == std::process::id()));
    }

    #[test]
    fn a_damaged_packet_is_refused() {
        let lines = [OsString::from("a"), OsString::from("bc")];
        let mut packet = Vec::new();
        send(&mut packet, &lines).unwrap();
        assert_eq!(receive(&mut packet.as_slice()).unwrap(), lines);
        assert!(receive(&mut &packet[..packet.len() - 1]).is_err());
        packet[11] = 200;
        assert!(receive(&mut packet.as_slice()).is_err());
        assert!(receive(&mut [0; 8].as_slice()).is_err());
    }
}
