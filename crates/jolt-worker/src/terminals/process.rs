//! The process of a terminal. It runs the shell and the emulator, and sends updates to the clients that are connected.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::{env, iter, thread};

use jolt_emulator::{Clipboard, Contents, Emulator, Event as Emitted, Options};
use jolt_protocol::{
    FromTerminalProcess, StartTerminal, TerminalClipboard, TerminalFileLink, TerminalInfo, TerminalInput, TerminalLook, TerminalOutput,
    TerminalSize, TerminalStarted, ToTerminalProcess,
};
use jolt_terminal::{Key, KeyEvent, MouseAction, MouseButton, MouseEvent, MouseTracking, Viewer};

use jolt_util::machine_path::MachinePath;

use super::links;
use super::pty::Pty;
use super::searching::Searching;
use super::{shell, unix};

/// The arguments of the process, after [`super::unix::ARGUMENT`].
pub struct Arguments {
    /// The one of the sockets.
    pub folder: PathBuf,
    pub id: String,
    /// How long the terminal runs without a connection.
    pub limit: Option<Duration>,
}

/// The minimum time between two updates of a client. IntelliJ sends its output at the same interval.
const INTERVAL: Duration = Duration::from_millis(20);

/// How long a program can hold back the screen with mode 2026.
const HOLDS_AT_MOST: Duration = Duration::from_secs(1);

/// When to check the echo and the foreground program after output, which can change later: a program turns off the echo after its prompt,
/// or starts slowly. Each further check comes after four times the time.
const CHECKS_PTY_AFTER: Duration = Duration::from_millis(50);
const LAST_CHECK_AFTER: Duration = Duration::from_secs(10);

/// How long to wait for the rest of the output after the shell has exited. Its background processes can keep the PTY open.
const DRAINS_FOR: Duration = Duration::from_millis(500);

/// How long programs have to exit when the terminal is closed.
const EXITS_WITHIN: Duration = Duration::from_secs(1);

/// How long to wait for the clients to receive the last message.
const LEAVES_WITHIN: Duration = Duration::from_secs(5);

/// The end of a synchronized update (mode 2026).
const RELEASES_SCREEN: &[u8] = b"\x1b[?2026l";

/// Sends a message to a client.
type Send = Arc<dyn Fn(FromTerminalProcess) + std::marker::Send + Sync>;

enum Event {
    Output(Vec<u8>),
    /// All programs have closed the PTY.
    OutputEnded,
    /// With the exit code, if the shell has one.
    Exited(Option<i32>),
    Connected,
    /// Wants the output.
    Shows(u64, Send),
    Input(u64, TerminalInput),
    Disconnected(u64),
    Stop,
}

/// Programs inherit which signals are ignored and blocked. On macOS, applications ignore SIGTERM, and the threads of Grand Central Dispatch,
/// on which Jolt starts this process, block all signals.
fn reset_signals() {
    // SAFETY: `none` is initialized by `sigemptyset`.
    unsafe {
        let mut none = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
    }
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGALRM, libc::SIGTERM, libc::SIGCHLD] {
        // SAFETY: this sets the default action, not a handler.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
}

pub fn run(arguments: &Arguments) {
    // The process is independent of the worker that started it.
    _ = rustix::process::setsid();
    reset_signals();
    let started = start(arguments);
    let Arguments { folder, id, .. } = arguments;
    let answer = match &started {
        Ok(_) => TerminalStarted::Started(id.clone()),
        Err(error) => TerminalStarted::Failed(error.to_string()),
    };
    let mut output = io::stdout();
    drop(output.write_all(&answer.encoded()).and_then(|()| output.flush()));
    // The worker reads until the end.
    if let Ok(nothing) = File::options().read(true).write(true).open("/dev/null") {
        _ = rustix::stdio::dup2_stdin(&nothing);
        _ = rustix::stdio::dup2_stdout(&nothing);
    }
    if let Ok((terminal, events)) = started {
        terminal.run(&events);
        drop(fs::remove_file(folder.join(id)));
    }
}

fn start(Arguments { folder, id, limit }: &Arguments) -> io::Result<(Terminal, Receiver<Event>)> {
    let mut request = Vec::new();
    io::stdin().read_to_end(&mut request)?;
    let request = StartTerminal::decoded(&request).ok_or_else(|| io::Error::other("The request is invalid"))?;
    let StartTerminal { project, folder: working_directory, size, look, scrollback_bytes } = request;

    let history_bytes = usize::try_from(scrollback_bytes).unwrap_or(usize::MAX);
    let options = Options { size: size.screen, cell: size.cell, history_bytes, term: shell::TERM.into() };
    let emulator = Emulator::new(&options).map_err(|error| io::Error::other(format!("{error:?}")))?;
    let mut contents = Contents::new(emulator);
    contents.allow_copying(true);
    set_look(&mut contents, &look);

    let listener = unix::with_socket(folder, id, |path| UnixListener::bind(path))?;
    let command = shell::command(&working_directory.to_path_buf().unwrap_or_default(), id, &folder.with_file_name("shell"));
    let name = command.get_program().to_owned();
    let (pty, mut child) = Pty::start(command, size).map_err(|error| {
        drop(fs::remove_file(folder.join(id)));
        io::Error::new(error.kind(), format!("{}: {error}", name.display()))
    })?;

    // The limit makes the shell wait if it writes faster than the emulator reads, and input waits for a few chunks at most.
    let (events, received) = mpsc::sync_channel(8);
    let (typed, to_type) = mpsc::channel();
    let (reads, writes, shell) = (pty.file()?, pty.file()?, child.id());
    let output = events.clone();
    thread::spawn(move || read(reads, &output));
    thread::spawn(move || write(writes, &to_type));
    let exits = events.clone();
    thread::spawn(move || {
        let code = child.wait().ok().and_then(|status| status.code());
        drop(exits.send(Event::Exited(code)));
    });
    let (wants_files, wanted_files) = mpsc::channel();
    thread::spawn(move || find_files(&wanted_files));
    let info = TerminalInfo {
        id: id.clone(),
        project,
        folder: working_directory,
        started_at: SystemTime::now(),
        name: String::new(),
        runs_program: false,
        title: String::new(),
        command: String::new(),
        limit_seconds: limit.map(|limit| u32::try_from(limit.as_secs()).unwrap_or(u32::MAX)),
    };
    let info = Arc::new(Mutex::new(info));
    let (shared, checked) = (info.clone(), pty.try_clone()?);
    let describe = move || TerminalInfo { runs_program: checked.runs_program(shell), ..lock(&shared).clone() };
    thread::spawn(move || accept(&listener, &describe, &events));

    let terminal = Terminal {
        info,
        contents,
        pty,
        shell,
        typed,
        wants_files,
        clients: Vec::new(),
        connections: 0,
        limit: *limit,
        ends_at: limit.map(|limit| Instant::now() + limit),
        version: 0,
        active: None,
        size,
        held_since: None,
        checks_pty: None,
        pty_state: (false, false),
        exit: None,
    };
    Ok((terminal, received))
}

fn set_look(contents: &mut Contents, look: &TerminalLook) {
    contents.set_colors(&look.colors);
    contents.set_cursor_look(look.cursor);
}

fn read(mut pty: File, events: &SyncSender<Event>) {
    let mut buffer = vec![0; 64 << 10];
    loop {
        match pty.read(&mut buffer) {
            Ok(length) if length > 0 => {
                if events.send(Event::Output(buffer[..length].to_vec())).is_err() {
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Linux reports an error at the end.
            Ok(_) | Err(_) => break,
        }
    }
    drop(events.send(Event::OutputEnded));
}

/// Writing waits while the program doesn't read.
fn write(mut pty: File, typed: &Receiver<Vec<u8>>) {
    while let Ok(bytes) = typed.recv() {
        if pty.write_all(&bytes).is_err() {
            return;
        }
    }
}

/// A line in which paths of files are looked for.
struct WantedFiles {
    client: u64,
    send: Send,
    folder: PathBuf,
    line: u64,
    text: String,
}

/// Only answers the last request of each client.
fn find_files(wanted: &Receiver<WantedFiles>) {
    while let Ok(first) = wanted.recv() {
        let last: HashMap<u64, WantedFiles> = iter::once(first).chain(wanted.try_iter()).map(|wanted| (wanted.client, wanted)).collect();
        for WantedFiles { send, folder, line, text, .. } in last.into_values() {
            let found = links::find(&text, Some(&folder), env::home_dir().as_deref(), &links::kind_of);
            let links = found.into_iter().map(|links::Found { range, path, kind, position }| TerminalFileLink {
                range,
                path: MachinePath::new(&path).on_machine(),
                is_folder: kind == links::Kind::Folder,
                position,
            });
            send(FromTerminalProcess::Output(TerminalOutput::Files { line, links: links.collect() }));
        }
    }
}

fn lock(info: &Mutex<TerminalInfo>) -> MutexGuard<'_, TerminalInfo> {
    info.lock().unwrap_or_else(PoisonError::into_inner)
}

fn accept(listener: &UnixListener, describe: &impl Fn() -> TerminalInfo, events: &SyncSender<Event>) {
    for (number, socket) in (0..).zip(listener.incoming()) {
        let Ok(pipe) = socket.and_then(unix::over_socket) else { continue };
        let outgoing = pipe.outgoing.clone();
        let send = move |message: FromTerminalProcess| drop(outgoing.try_send(message.encoded().into()));
        send(FromTerminalProcess::Info(describe()));
        if events.send(Event::Connected).is_err() {
            return;
        }
        let events = events.clone();
        thread::spawn(move || {
            while let Ok(message) = pipe.incoming.recv_blocking() {
                let event = match ToTerminalProcess::decoded(&message) {
                    Some(ToTerminalProcess::Show) => Event::Shows(number, Arc::new(send.clone())),
                    Some(ToTerminalProcess::Input(input)) => Event::Input(number, input),
                    Some(ToTerminalProcess::Stop) => Event::Stop,
                    // From a newer worker.
                    None => continue,
                };
                if events.send(event).is_err() {
                    return;
                }
            }
            drop(events.send(Event::Disconnected(number)));
        });
    }
}

struct Terminal {
    info: Arc<Mutex<TerminalInfo>>,
    contents: Contents,
    pty: Pty,
    /// The process ID.
    shell: u32,
    /// Written to the PTY by another thread.
    typed: Sender<Vec<u8>>,
    /// Another thread looks them up, as a file system can be slow.
    wants_files: Sender<WantedFiles>,
    clients: Vec<Client>,
    /// Also those that don't show the output, with which a worker keeps the terminal running.
    connections: usize,
    limit: Option<Duration>,
    /// When the time limit is over, while there is no connection.
    ends_at: Option<Instant>,
    /// Increased by each change of `contents`.
    version: u64,
    /// The client that sent the last input. The terminal has its size and look.
    active: Option<u64>,
    size: TerminalSize,
    /// Since when a program has held back the screen.
    held_since: Option<Instant>,
    /// When, and how long after the check before.
    checks_pty: Option<(Instant, Duration)>,
    /// Whether the echo is turned off, and whether the shell runs a program.
    pty_state: (bool, bool),
    exit: Option<Exit>,
}

struct Exit {
    code: Option<i32>,
    /// When to stop waiting for output.
    until: Instant,
}

struct Client {
    number: u64,
    send: Send,
    viewer: Viewer,
    /// The `version` that it has.
    version: Option<u64>,
    /// The client hasn't confirmed the last update.
    is_busy: bool,
    updated_at: Option<Instant>,
    /// Sent with the next update, so that a slow client doesn't get more than one of each.
    has_bell: bool,
    copied: Option<TerminalOutput>,
    searching: Option<Searching>,
    /// When it can search more lines.
    searches_at: Instant,
    size: Option<TerminalSize>,
    look: Option<TerminalLook>,
}

impl Client {
    fn send(&self, output: TerminalOutput) {
        (self.send)(FromTerminalProcess::Output(output));
    }
}

impl Terminal {
    /// Returns after the shell has exited.
    fn run(mut self, events: &Receiver<Event>) {
        loop {
            let deadline = [self.send_updates(Instant::now()), self.ends_at].into_iter().flatten().min();
            let event = match deadline {
                Some(deadline) => events.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match event {
                Ok(Event::Output(output)) => self.write(&output),
                Ok(Event::OutputEnded) => {
                    if let Some(exit) = &mut self.exit {
                        exit.until = Instant::now();
                    }
                }
                Ok(Event::Exited(code)) => self.exit = Some(Exit { code, until: Instant::now() + DRAINS_FOR }),
                Ok(Event::Connected) => {
                    self.connections += 1;
                    self.ends_at = None;
                }
                Ok(Event::Shows(number, send)) => self.clients.push(Client {
                    number,
                    send,
                    viewer: Viewer::default(),
                    version: None,
                    is_busy: false,
                    updated_at: None,
                    has_bell: false,
                    copied: None,
                    searching: None,
                    searches_at: Instant::now(),
                    size: None,
                    look: None,
                }),
                Ok(Event::Input(number, input)) => self.take_input(number, input),
                Ok(Event::Disconnected(number)) => {
                    self.clients.retain(|client| client.number != number);
                    self.active = self.active.filter(|active| *active != number);
                    self.connections -= 1;
                    self.ends_at = self.limit.filter(|_| self.connections == 0).map(|limit| Instant::now() + limit);
                }
                Ok(Event::Stop) => return self.pty.end_programs(self.shell, EXITS_WITHIN),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if let Some(exit) = &self.exit
                && Instant::now() >= exit.until
            {
                let code = exit.code;
                return self.finish(events, code);
            }
            if self.ends_at.is_some_and(|end| Instant::now() >= end) {
                return self.pty.end_programs(self.shell, EXITS_WITHIN);
            }
        }
    }

    /// Sends the rest of the output and the exit code.
    fn finish(mut self, events: &Receiver<Event>, code: Option<i32>) {
        let screen = self.contents.screen();
        for client in &mut self.clients {
            loop {
                let update = client.viewer.update(&screen, |lines| self.contents.read(lines));
                if update.is_empty() {
                    break;
                }
                client.send(TerminalOutput::Update(Box::new(update)));
            }
            client.send(TerminalOutput::Exited(code));
        }
        // The worker disconnects after the last message.
        let until = Instant::now() + LEAVES_WITHIN;
        while !self.clients.is_empty() {
            match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Event::Disconnected(number)) => self.clients.retain(|client| client.number != number),
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }

    fn write(&mut self, output: &[u8]) {
        // Programs that draw all the time start the next synchronized update right after the last. So updates are sent in between.
        let released =
            self.contents.modes().holds_screen.then(|| output.windows(RELEASES_SCREEN.len()).position(|bytes| bytes == RELEASES_SCREEN));
        let rest = match released.flatten() {
            Some(start) => {
                let (held, rest) = output.split_at(start + RELEASES_SCREEN.len());
                self.write_part(held);
                self.send_updates(Instant::now());
                rest
            }
            None => output,
        };
        self.write_part(rest);
        self.checks_pty = Some((Instant::now() + CHECKS_PTY_AFTER, CHECKS_PTY_AFTER));
    }

    fn write_part(&mut self, output: &[u8]) {
        self.contents.write(output);
        self.version += 1;
        for event in self.contents.take_events() {
            match event {
                Emitted::Answer(answer) => self.type_bytes(answer),
                Emitted::Bell => self.clients.iter_mut().for_each(|client| client.has_bell = true),
                Emitted::Copy { to, text } => {
                    let clipboard = match to {
                        Clipboard::Standard => TerminalClipboard::Standard,
                        Clipboard::Primary => TerminalClipboard::Primary,
                    };
                    if let Some(client) = self.clients.iter_mut().find(|client| Some(client.number) == self.active) {
                        client.copied = Some(TerminalOutput::Copy { clipboard, text });
                    }
                }
            }
        }
    }

    fn type_bytes(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            drop(self.typed.send(bytes));
        }
    }

    fn take_input(&mut self, number: u64, input: TerminalInput) {
        let Some(at) = self.clients.iter().position(|client| client.number == number) else { return };
        match input {
            TerminalInput::Updated => self.clients[at].is_busy = false,
            TerminalInput::WantLines(lines) => self.clients[at].viewer.want(lines),
            TerminalInput::Search(query) => {
                self.clients[at].searching = Searching::new(&query);
                // Searches the screen.
                self.clients[at].version = None;
            }
            TerminalInput::Resize(size) => {
                self.clients[at].size = Some(size);
                self.follow_active(number, false);
            }
            TerminalInput::Look(look) => {
                self.clients[at].look = Some(look);
                self.follow_active(number, false);
            }
            TerminalInput::Focus(has_focus) => {
                if has_focus {
                    self.follow_active(number, true);
                }
                if self.contents.modes().wants_focus {
                    self.type_bytes(if has_focus { b"\x1b[I".into() } else { b"\x1b[O".into() });
                }
            }
            TerminalInput::Key(event) => {
                self.follow_active(number, true);
                let bytes = self.contents.encode_key(&event);
                self.type_bytes(bytes);
            }
            TerminalInput::Mouse(event) => {
                self.follow_active(number, true);
                let bytes = self.encode_mouse(&event);
                self.type_bytes(bytes);
            }
            // Ported from `GhosttyTerminalSession.handleClearBuffer`. With Ctrl+L, the shell writes its prompt again.
            TerminalInput::Clear if !self.contents.is_alternate() => {
                self.write_part(b"\x1b[2J\x1b[3J");
                self.type_bytes(b"\x0c".into());
            }
            TerminalInput::Clear => {}
            TerminalInput::Rename(name) => {
                lock(&self.info).name = name;
                self.version += 1;
            }
            TerminalInput::FindFiles { line, text } => {
                let started_in = lock(&self.info).folder.to_path_buf().unwrap_or_default();
                let folder = self.contents.folder().map_or(started_in, PathBuf::from);
                let send = self.clients[at].send.clone();
                drop(self.wants_files.send(WantedFiles { client: number, send, folder, line, text }));
            }
            TerminalInput::Paste(text) => {
                self.follow_active(number, true);
                self.type_bytes(pasted(&text, self.contents.modes().brackets_paste).into());
            }
        }
    }

    /// Applies the size and look of a client if it is the active one, if it is made active, or if there is no other.
    fn follow_active(&mut self, number: u64, activates: bool) {
        if self.active == Some(number) && activates {
            return;
        }
        if activates || self.active.is_none() {
            self.active = Some(number);
        }
        if self.active != Some(number) {
            return;
        }
        let Some(client) = self.clients.iter().find(|client| client.number == number) else { return };
        if let Some(look) = &client.look {
            set_look(&mut self.contents, look);
            self.version += 1;
        }
        if let Some(size) = client.size.filter(|size| *size != self.size) {
            // Not possible for a size of 0.
            if self.contents.resize(size.screen, size.cell).is_ok() {
                drop(self.pty.resize(size));
                self.size = size;
                self.version += 1;
            }
        }
    }

    /// Ported from `TerminalEmulatorMouseEventEncoder.encodeWheelEvent`: where programs don't track the mouse, the wheel sends arrow keys
    /// on the alternate screen. The client sends an event for each line.
    fn encode_mouse(&mut self, event: &MouseEvent) -> Vec<u8> {
        let modes = self.contents.modes();
        let arrow = match event.button {
            Some(MouseButton::WheelUp) => Key::ArrowUp,
            Some(MouseButton::WheelDown) => Key::ArrowDown,
            _ => return self.contents.encode_mouse(event),
        };
        if modes.mouse == MouseTracking::None {
            let sends_arrow = event.action == MouseAction::Press && modes.wheel_is_arrows && self.contents.is_alternate();
            return if sends_arrow { self.contents.encode_key(&KeyEvent::typed(arrow, "")) } else { Vec::new() };
        }
        self.contents.encode_mouse(event)
    }

    fn read_pty_state(&self) -> (bool, bool) {
        (self.pty.hides_typing(), self.pty.runs_program(self.shell))
    }

    /// Sends the updates that are due, and returns when to call this again.
    fn send_updates(&mut self, now: Instant) -> Option<Instant> {
        let mut next = self.exit.as_ref().map(|exit| exit.until);
        let mut wake_at = |at: Instant| next = Some(next.map_or(at, |next| next.min(at)));
        if self.contents.modes().holds_screen {
            let until = *self.held_since.get_or_insert(now) + HOLDS_AT_MOST;
            if now < until {
                wake_at(until);
                return next;
            }
        } else {
            self.held_since = None;
        }
        if let Some((at, after)) = self.checks_pty
            && now >= at
        {
            self.checks_pty = Some((now + after * 4, after * 4)).filter(|(_, after)| *after <= LAST_CHECK_AFTER);
            if self.read_pty_state() != self.pty_state {
                self.version += 1;
            }
        }
        if let Some((at, _)) = self.checks_pty {
            wake_at(at);
        }

        let version = self.version;
        let is_due = |client: &Client| !client.is_busy && client.updated_at.is_none_or(|at| now >= at + INTERVAL);
        let has_news = |client: &Client| {
            let has_found = client.searching.as_ref().is_some_and(Searching::has_found);
            client.version != Some(version) || client.viewer.has_more() || has_found
        };
        for client in self.clients.iter().filter(|client| has_news(client) && !client.is_busy && !is_due(client)) {
            client.updated_at.map(|at| at + INTERVAL).into_iter().for_each(&mut wake_at);
        }
        let is_searching = |client: &Client| client.searching.as_ref().is_some_and(|searching| !searching.is_complete());
        for client in self.clients.iter().filter(|client| is_searching(client) && now < client.searches_at) {
            wake_at(client.searches_at);
        }
        let can_search = |client: &Client| is_searching(client) && now >= client.searches_at;
        if !self.clients.iter().any(|client| has_news(client) && is_due(client) || can_search(client)) {
            return next;
        }
        self.pty_state = self.read_pty_state();
        let mut screen = self.contents.screen();
        (screen.state.hides_typing, screen.state.runs_program) = self.pty_state;
        {
            let mut info = lock(&self.info);
            screen.state.name.clone_from(&info.name);
            info.title.clone_from(&screen.state.title);
            info.command = self.contents.command().unwrap_or_default().to_owned();
        }
        for client in &mut self.clients {
            let is_due = is_due(client);
            if let Some(searching) = &mut client.searching {
                if is_due {
                    searching.follow(&screen, |lines| self.contents.read(lines))
                } else {
                    searching.skip(&screen)
                }
                if now >= client.searches_at {
                    searching.search_older(&screen, |lines| self.contents.read(lines));
                    client.searches_at = now + INTERVAL;
                }
                if !searching.is_complete() {
                    wake_at(client.searches_at);
                }
            }
            if !is_due {
                if client.searching.as_ref().is_some_and(Searching::has_found) {
                    wake_at(now + INTERVAL);
                }
                client.viewer.skip(&screen);
                continue;
            }
            client.version = Some(version);
            let mut update = client.viewer.update(&screen, |lines| self.contents.read(lines));
            update.found = client.searching.as_mut().and_then(Searching::take_found);
            if !update.is_empty() {
                client.send(TerminalOutput::Update(Box::new(update)));
                client.is_busy = true;
                client.updated_at = Some(now);
            }
            if std::mem::take(&mut client.has_bell) {
                client.send(TerminalOutput::Bell);
            }
            if let Some(copied) = client.copied.take() {
                client.send(copied);
            }
        }
        next
    }
}

/// `TerminalInput.sendText`, with `sanitizeLineSeparators` and `wrapInBracketedPaste` of IntelliJ.
fn pasted(text: &str, in_brackets: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\n', "\r");
    if in_brackets { format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "␛")) } else { text }
}
