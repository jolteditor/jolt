//! Terminals of the worker program, with the system's `sh` as the shell.
#![cfg(unix)]

mod test_server;

use std::io::{Read as _, Write as _};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use jolt_protocol::{
    Client, ListTerminals, MachinePath, Pipe, ReadFile, ShowTerminal, Speaker, StartTerminal, StopTerminal, StopWorker, TerminalFileLink,
    TerminalInput, TerminalLook, TerminalOutput, TerminalSize, TerminalStarted, Watching, WorkerPath,
};
use jolt_terminal::{CellSize, Colors, CursorLook, Key, KeyEvent, Matches, Modifiers, Query, Rgb, Shown, Size};
use test_server::{TestServer, client, client_through, wait_until};

const PATIENCE: Duration = Duration::from_secs(20);

fn path(test: &TestServer) -> WorkerPath {
    MachinePath::new(test.folder.path()).on_machine()
}

fn size(columns: u16, rows: u16) -> TerminalSize {
    TerminalSize { screen: Size { columns, rows }, cell: CellSize { width: 8, height: 16 } }
}

/// Stops the terminal at the end of the test, as it would keep running.
struct Started(String, Client);

impl Drop for Started {
    fn drop(&mut self) {
        drop(block_on(self.1.ask(StopTerminal { id: self.0.clone() })));
    }
}

fn request(test: &TestServer) -> StartTerminal {
    let colors = Colors { foreground: Rgb(0, 0, 0), background: Rgb(255, 255, 255), ansi: [Rgb(1, 2, 3); 16], is_dark: false };
    let look = TerminalLook { colors, cursor: CursorLook::default() };
    StartTerminal { project: path(test), folder: path(test), size: size(80, 24), look, scrollback_bytes: 16 << 20 }
}

fn start(test: &TestServer, client: &Client) -> Started {
    match block_on(client.ask(request(test))).unwrap() {
        TerminalStarted::Started(id) => Started(id, client.clone()),
        TerminalStarted::Failed(error) => panic!("{error}"),
    }
}

fn list(test: &TestServer, client: &Client) -> Vec<String> {
    let terminals = block_on(client.ask(ListTerminals { project: Some(path(test)) })).unwrap();
    terminals.into_iter().map(|terminal| terminal.id).collect()
}

/// A terminal as a client shows it.
struct Terminal {
    received: Watching<ShowTerminal>,
    speaker: Speaker<ShowTerminal>,
    shown: Shown,
    updates: usize,
    matches: Matches,
    bells: usize,
    copied: Option<String>,
    exited: Option<Option<i32>>,
    is_missing: bool,
    files: Option<(u64, Vec<TerminalFileLink>)>,
}

impl Terminal {
    fn show(client: &Client, id: &str) -> Self {
        let (received, speaker) = client.talk(ShowTerminal { id: id.into() });
        let shown = Shown::default();
        Self {
            received,
            speaker,
            shown,
            updates: 0,
            matches: Matches::default(),
            bells: 0,
            copied: None,
            exited: None,
            is_missing: false,
            files: None,
        }
    }

    fn enter(&self, line: &str) {
        self.speaker.say(TerminalInput::Paste(line.into()));
        self.speaker.say(TerminalInput::Key(KeyEvent::typed(Key::Enter, "")));
    }

    /// Whether a command has written this. Its first line can be after the prompt.
    fn has_output(&self, text: &str) -> bool {
        self.lines().iter().any(|line| line.strip_prefix("$ ").unwrap_or(line) == text)
    }

    fn find_files(&mut self, line: u64, text: &str) -> (u64, Vec<TerminalFileLink>) {
        self.files = None;
        self.speaker.say(TerminalInput::FindFiles { line, text: text.into() });
        self.wait_until(|terminal| terminal.files.is_some());
        self.files.take().unwrap()
    }

    fn press_ctrl_c(&self) {
        let event = KeyEvent { modifiers: Modifiers::CONTROL, unshifted: Some('c'), ..KeyEvent::typed(Key::C, "") };
        self.speaker.say(TerminalInput::Key(event));
    }

    fn lines(&self) -> Vec<&str> {
        let extent = self.shown.extent();
        (extent.first..extent.end).filter_map(|number| Some(self.shown.line(number)?.text.trim_end())).collect()
    }

    fn take(&mut self, output: TerminalOutput) {
        match output {
            TerminalOutput::Update(mut update) => {
                self.updates += 1;
                let found = update.found.take();
                self.shown.apply(*update).unwrap();
                if let Some(found) = found {
                    self.matches.apply(found, self.shown.extent());
                }
            }
            TerminalOutput::Bell => self.bells += 1,
            TerminalOutput::Copy { text, .. } => self.copied = text,
            TerminalOutput::Exited(code) => self.exited = Some(code),
            TerminalOutput::Missing => self.is_missing = true,
            TerminalOutput::Files { line, links } => self.files = Some((line, links)),
        }
    }

    fn wait_until(&mut self, is_so: impl Fn(&Self) -> bool) {
        let until = Instant::now() + PATIENCE;
        while !is_so(self) {
            assert!(
                Instant::now() < until,
                "it didn't happen: {:#?} {:?} {:?} {} matches",
                self.lines(),
                self.shown.state,
                self.shown.extent(),
                self.matches.len()
            );
            let Some(output) = self.received.next_now() else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            let is_update = matches!(output, TerminalOutput::Update(_));
            self.take(output);
            if is_update {
                self.speaker.say(TerminalInput::Updated);
            }
        }
    }

    fn wait_for(&mut self, line: &str) {
        self.wait_until(|terminal| terminal.lines().contains(&line));
    }
}

fn is_running(process: &str) -> bool {
    Command::new("kill").args(["-0", process]).output().unwrap().status.success()
}

#[test]
fn a_shell_runs_and_exits() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    assert_eq!(list(&test, &client), [id.0.as_str()]);
    let mut terminal = Terminal::show(&client, &id.0);
    terminal.enter("echo sum $((1 + 1)) $TERM $TERM_PROGRAM; pwd");
    terminal.wait_for("sum 2 xterm-256color Jolt");
    terminal.wait_for(&test.folder.path().canonicalize().unwrap().display().to_string());

    terminal.speaker.say(TerminalInput::Resize(size(100, 30)));
    terminal.enter("stty size");
    terminal.wait_for("30 100");
    assert_eq!(terminal.shown.state.size, Size { columns: 100, rows: 30 });

    // OSC 52 with "copied", and a bell.
    terminal.enter(r"printf '\033]52;c;Y29waWVk\007\007'");
    terminal.wait_until(|terminal| terminal.copied.as_deref() == Some("copied") && terminal.bells == 1);

    terminal.speaker.say(TerminalInput::Clear);
    terminal.wait_until(|terminal| !terminal.lines().contains(&"30 100") && !terminal.shown.state.runs_program);

    // Without line editing, as in dash, the shell takes the form feed for a part of the line.
    terminal.enter("");
    // `cat` leaves editing the line to the system. The echo is turned off long after the last output.
    terminal.enter("sh -c 'sleep 0.3; stty -echo; exec cat'");
    terminal.wait_until(|terminal| terminal.shown.state.hides_typing && terminal.shown.state.runs_program);
    terminal.press_ctrl_c();
    // Otherwise `cat` can read the next line before it ends.
    terminal.wait_until(|terminal| !terminal.shown.state.runs_program);
    terminal.enter("stty echo");
    terminal.wait_until(|terminal| !terminal.shown.state.hides_typing && !terminal.shown.state.runs_program);

    terminal.enter("exit 3");
    terminal.wait_until(|terminal| terminal.exited == Some(Some(3)));
    wait_until("the process ends", || list(&test, &client).is_empty());
    let mut terminal = Terminal::show(&client, &id.0);
    terminal.wait_until(|terminal| terminal.is_missing);
    let mut terminal = Terminal::show(&client, "../workers");
    terminal.wait_until(|terminal| terminal.is_missing);
}

/// With the shell integration, also for a user with an own prompt and hooks.
#[test]
fn the_shell_reports_its_commands() {
    for (shell, file, prompt) in
        [("bash", ".bashrc", r"PS1='two\nlines> '; PROMPT_COMMAND='true'"), ("zsh", ".zshrc", "PS1=$'two\nlines> '")]
    {
        let shell = std::path::Path::new("/bin").join(shell);
        if !shell.exists() {
            continue;
        }
        // Login shells of bash, as on macOS, only read the profile.
        let profile = "echo '. ~/.bashrc' > \"$HOME/.bash_profile\"";
        let before = format!("echo \"{}\" > \"$HOME/{file}\"; {profile}; export SHELL={}", prompt.replace('$', "\\$"), shell.display());
        let test = TestServer::new(&before);
        let (client, _) = client(&test);
        let id = start(&test, &client);
        let mut terminal = Terminal::show(&client, &id.0);
        let is_ready = |terminal: &Terminal| terminal.shown.blocks.active().is_typing();
        terminal.wait_until(is_ready);
        let first = terminal.shown.blocks.active().line;
        let run = |terminal: &mut Terminal, line: &str| {
            let before = terminal.shown.blocks.active().line;
            terminal.enter(line);
            terminal.wait_until(|terminal| terminal.shown.blocks.active().line > before && is_ready(terminal));
        };
        run(&mut terminal, "false");
        run(&mut terminal, "echo one; echo two");
        run(&mut terminal, "sh -c 'exit 7'");
        run(&mut terminal, "");
        let blocks: Vec<_> = terminal.shown.blocks.all().iter().filter(|block| block.line >= first).collect();
        let codes: Vec<_> = blocks.iter().map(|block| (block.is_started, block.exit_code)).collect();
        assert_eq!(codes, [(true, Some(1)), (true, Some(0)), (true, Some(7)), (false, None), (false, None)], "{shell:?}");
        for block in blocks {
            let command = block.command.unwrap();
            assert_eq!((command.line, command.cell), (block.line + 1, 7), "{shell:?}");
            assert_eq!(terminal.shown.line(block.line).unwrap().text.trim_end(), "two");
        }
        // The shell writes the prompt again.
        terminal.speaker.say(TerminalInput::Resize(size(50, 24)));
        terminal.enter("cd .; sleep 100");
        terminal.wait_until(|terminal| terminal.shown.blocks.active().is_started && terminal.shown.state.runs_program);
        let terminals = block_on(client.ask(ListTerminals { project: None })).unwrap();
        assert_eq!(terminals[0].command, "cd .; sleep 100", "{shell:?}");
        terminal.press_ctrl_c();
        terminal.wait_until(is_ready);
        let blocks = terminal.shown.blocks.all();
        assert_eq!(blocks[blocks.len() - 2].exit_code, Some(130), "{shell:?}");
    }
}

#[test]
fn files_are_found_in_a_line() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    std::fs::create_dir(test.folder.path().join("src")).unwrap();
    std::fs::write(test.folder.path().join("src/main.rs"), "").unwrap();
    let text = "error: src/main.rs:3:5, ~/ and none.rs";
    let (line, found) = terminal.find_files(7, text);
    let found: Vec<_> = found.iter().map(|link| (&text[link.range.clone()], link.is_folder, link.position)).collect();
    assert_eq!((line, found), (7, vec![("src/main.rs:3:5", false, Some((3, 5))), ("~/", true, None)]));
    assert_eq!(terminal.find_files(8, "none.rs"), (8, Vec::new()));
}

#[test]
fn programs_are_ended_by_sigterm() {
    // SAFETY: this sets no handler.
    unsafe { libc::signal(libc::SIGTERM, libc::SIG_IGN) };
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    terminal.enter("sh -c 'sleep 100 & kill $!; wait $!; echo status $?'");
    terminal.wait_for("status 143");
}

#[test]
fn a_terminal_outlives_the_worker() {
    let test = TestServer::new("");
    let id = {
        let (client, _) = client(&test);
        let mut started = start(&test, &client);
        let id = std::mem::take(&mut started.0);
        let mut terminal = Terminal::show(&client, &id);
        terminal.enter("kept=value; echo set");
        terminal.wait_for("set");
        terminal.speaker.say(TerminalInput::Rename("build".into()));
        terminal.wait_until(|terminal| terminal.shown.state.name == "build");
        id
    };
    wait_until("the worker ends", || !test.installed().join("socket").exists());

    let (client, _) = client(&test);
    let id = Started(id, client.clone());
    assert_eq!(list(&test, &client), [id.0.as_str()]);
    let mut terminal = Terminal::show(&client, &id.0);
    // The first update is complete.
    terminal.wait_for("set");
    assert_eq!(terminal.shown.state.name, "build");
    let terminals = block_on(client.ask(ListTerminals { project: Some(path(&test)) })).unwrap();
    assert_eq!(terminals[0].name, "build");
    assert_eq!(terminal.updates, 1);
    terminal.enter("echo again $kept");
    terminal.wait_for("again value");
    drop(id);
    assert!(list(&test, &client).is_empty());
}

#[test]
fn a_search_follows_the_output() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    let count = |last: u32| (1..=last).map(|number| number.to_string().matches("77").count()).sum::<usize>();
    terminal.enter("seq 1 3000");
    terminal.wait_for("3000");
    terminal.speaker.say(TerminalInput::Search(Query { number: 1, text: "77".into(), ..Query::default() }));
    terminal.wait_until(|terminal| terminal.matches.len() == count(3000) && terminal.matches.have_searched(0));
    terminal.enter("seq 1 4000");
    terminal.wait_until(|terminal| terminal.matches.len() == count(3000) + count(4000));
    terminal.speaker.say(TerminalInput::Search(Query::default()));
    terminal.enter("echo 77 again");
    terminal.wait_for("77 again");
    assert_eq!(terminal.matches.len(), count(3000) + count(4000));
}

#[test]
fn much_output_is_skipped() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    // This one doesn't confirm its updates, so there is only one.
    let mut stuck = Terminal::show(&client, &id.0);
    terminal.enter("echo ready; yes 0123456789");
    terminal.wait_for("0123456789");
    let (start, updates) = (Instant::now(), terminal.updates);
    terminal.wait_until(|_| start.elapsed() > Duration::from_secs(1));
    let updates = terminal.updates - updates;
    assert!((5..=51).contains(&updates), "{updates}");
    assert!(terminal.shown.extent().end > 10_000, "{:?}", terminal.shown.extent());

    let start = Instant::now();
    terminal.press_ctrl_c();
    terminal.enter("echo stopped");
    terminal.wait_until(|terminal| terminal.has_output("stopped"));
    assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
    let end = terminal.shown.extent().end;

    while let Some(output) = stuck.received.next_now() {
        stuck.take(output);
    }
    assert_eq!(stuck.updates, 1);
    // It gets the latest screen next.
    stuck.speaker.say(TerminalInput::Updated);
    stuck.wait_until(|stuck| stuck.shown.extent().end == end);
    assert_eq!(stuck.updates, 2);
    assert!(stuck.has_output("stopped"));
}

#[test]
fn stopping_ends_all_programs() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    // The program in the foreground ignores SIGHUP.
    terminal.enter("echo shell=$$; sh -c 'trap \"\" HUP; echo child=$$; while :; do sleep 1; done'");
    terminal.wait_until(|terminal| terminal.lines().iter().any(|line| line.starts_with("child=")));
    let process = |name: &str| terminal.lines().iter().find_map(|line| line.strip_prefix(name)).unwrap().to_owned();
    let processes = [process("shell="), process("child=")];
    assert!(processes.iter().all(|process| is_running(process)));
    drop(id);
    wait_until("the programs end", || !processes.iter().any(|process| is_running(process)));
    terminal.wait_until(|terminal| terminal.is_missing);
}

#[test]
fn a_list_tells_what_runs() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    let info = || block_on(client.ask(ListTerminals { project: None })).unwrap().remove(0);
    wait_until("the shell is ready", || !info().runs_program);
    terminal.enter("sh -c 'printf \"\\033]0;title\\007started\"; cat'");
    // Bash 3.2 writes it behind the command if that was typed before the prompt.
    terminal.wait_until(|terminal| terminal.lines().iter().any(|line| line.ends_with("started")));
    let running = info();
    assert_eq!((running.runs_program, running.title.as_str(), running.limit_seconds), (true, "title", None));
}

#[test]
fn a_stopped_worker_ends_its_terminals() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    terminal.enter("echo shell=$$");
    terminal.wait_until(|terminal| terminal.lines().iter().any(|line| line.starts_with("shell=")));
    let shell = terminal.lines().iter().find_map(|line| line.strip_prefix("shell=")).unwrap().to_owned();
    block_on(client.ask(StopWorker {})).unwrap();
    wait_until("the shell ends", || !is_running(&shell));
    client.leave();
    let log = test.installed().join("log");
    wait_until("the worker ends", || std::fs::read_to_string(&log).unwrap().contains("a client has stopped the worker"));
}

/// The process of a terminal without a worker, and its socket.
fn start_process(test: &TestServer, limit: Option<&str>) -> (Child, PathBuf) {
    let sockets = test.folder.path().join("t");
    std::fs::create_dir(&sockets).unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_jolt-worker"))
        .args(["--terminal-process".as_ref(), sockets.as_os_str(), "1".as_ref()])
        .args(limit)
        .env("HOME", test.folder.path())
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    process.stdin.take().unwrap().write_all(&request(test).encoded()).unwrap();
    process.stdout.take().unwrap().read_to_end(&mut Vec::new()).unwrap();
    (process, sockets.join("1"))
}

#[test]
fn a_terminal_with_a_limit_ends_without_connections() {
    let test = TestServer::new("");
    let (mut process, socket) = start_process(&test, Some("1"));
    let connection = UnixStream::connect(&socket).unwrap();
    thread::sleep(Duration::from_millis(1500));
    assert!(process.try_wait().unwrap().is_none());
    drop(connection);
    let dropped = Instant::now();
    assert!(process.wait().unwrap().success());
    assert!(dropped.elapsed() > Duration::from_millis(900), "{:?}", dropped.elapsed());
    assert!(!socket.exists());
}

#[test]
fn a_process_started_with_blocked_signals_ends_by_sigterm() {
    let start = || {
        // SAFETY: this only changes the mask of this thread.
        unsafe {
            let mut all = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, std::ptr::null_mut());
        }
        start_process(&TestServer::new(""), None).0
    };
    let mut process = thread::spawn(start).join().unwrap();
    assert!(Command::new("kill").arg(process.id().to_string()).status().unwrap().success());
    let start = Instant::now();
    while process.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "a measurement"]
fn throughput() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let id = start(&test, &client);
    let mut terminal = Terminal::show(&client, &id.0);
    for length in [1, 60, 500] {
        let line = "x".repeat(length) + "\n";
        std::fs::write(test.folder.path().join("lines"), line.repeat(100_000_000 / line.len())).unwrap();
        let start = Instant::now();
        terminal.enter(&format!("cat lines; echo done $((1 + {length}))"));
        terminal.wait_for(&format!("done {}", 1 + length));
        eprintln!("100 MB in lines of {length} characters: {:?}", start.elapsed());
    }
}

/// Messages arrive after `delay`, and take the time that `bytes_per_second` needs.
fn slowed(pipe: Pipe, delay: Duration, bytes_per_second: f64) -> Pipe {
    let (here, there) = jolt_protocol::pipe();
    let carry = move |from: Pipe, to: Pipe| {
        let Pipe { incoming, .. } = from;
        let Pipe { outgoing, .. } = to;
        let (sent, on_the_way) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut is_free_at = Instant::now();
            while let Ok(message) = incoming.recv_blocking() {
                is_free_at = is_free_at.max(Instant::now()) + Duration::from_secs_f64(message.len() as f64 / bytes_per_second);
                drop(sent.send((is_free_at + delay, message)));
            }
        });
        thread::spawn(move || {
            while let Ok((arrives_at, message)) = on_the_way.recv() {
                thread::sleep(arrives_at.saturating_duration_since(Instant::now()));
                drop(outgoing.try_send(message));
            }
        });
    };
    let copy = |pipe: &Pipe| Pipe { outgoing: pipe.outgoing.clone(), incoming: pipe.incoming.clone() };
    carry(copy(&pipe), copy(&there));
    carry(there, pipe);
    here
}

/// Run it with `--release --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn time_until_a_letter_shows() {
    for (what, delay, megabytes) in [("no delay", 0, 1000.), ("200 ms, 100 MB/s", 100, 100.), ("200 ms, 5 MB/s", 100, 5.)] {
        let test = TestServer::new("");
        std::fs::write(test.folder.path().join("large"), "0123456789abcde\n".repeat(20_000_000 / 16)).unwrap();
        let (client, _) = client_through(&test, move |pipe| slowed(pipe, Duration::from_millis(delay), megabytes * 1e6));
        let id = start(&test, &client);
        let mut terminal = Terminal::show(&client, &id.0);
        terminal.enter("PS1='> '; echo ready");
        terminal.wait_for("ready");
        for reads_file in [false, true] {
            let file = MachinePath::new(&test.folder.path().join("large")).on_machine();
            let reading = reads_file.then(|| client.ask(ReadFile { path: file, most: u64::MAX }));
            let (mut typed, mut times) = (String::new(), Vec::new());
            for letter in if reads_file { "abcdefghij" } else { "klmnopqrst" }.chars() {
                // Longer than the interval between updates, as with a person who types.
                thread::sleep(Duration::from_millis(30));
                typed.push(letter);
                let start = Instant::now();
                terminal.speaker.say(TerminalInput::Paste(letter.into()));
                terminal.wait_until(|terminal| terminal.lines().iter().any(|line| line.ends_with(&typed)));
                times.push(start.elapsed().as_millis());
            }
            terminal.press_ctrl_c();
            if let Some(reading) = reading {
                drop(block_on(reading));
            }
            eprintln!("{what}, reads a file of 20 MB: {reads_file}: {times:?} ms");
        }
        let (start, path) = (Instant::now(), MachinePath::new(&test.folder.path().join("large")).on_machine());
        block_on(client.ask(ReadFile { path, most: u64::MAX })).unwrap();
        eprintln!("{what}, the file alone: {} ms", start.elapsed().as_millis());
    }
}
