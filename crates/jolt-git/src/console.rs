// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/util/GitVcsConsoleWriter.java
// - platform/vcs-api/src/com/intellij/openapi/vcs/VcsConsoleLine.java
// - plugins/git4idea/backend/src/commands/GitCommandOutputConsolePrinter.kt
// - plugins/git4idea/backend/src/commands/GitImplBase.java (OutputCollectingPrinter)
// - plugins/git4idea/backend/src/commands/GitHandler.java (isSilent, isStdoutSuppressed)
// - plugins/git4idea/backend/src/commands/GitCommand.java (the locking policies)
// - plugins/git4idea/backend/src/commands/GitImpl.java (setSilent, setStdoutSuppressed)
// - plugins/git4idea/backend/src/commands/BufferingTextSplitter.java
// - platform/util/src/com/intellij/util/execution/ParametersListUtil.java (escape)

//! What the user sees of git's work: the commands that change something and what git says to them, for the Git window's Console.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use crate::ansi_escapes::{AnsiDecoder, TerminalColor};

/// `GitVcsConsoleWriter.MAX_CONSOLE_OUTPUT_SIZE`, in characters.
const MOST: usize = 10_000;

/// The color of text (`ConsoleViewContentType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleKind {
    /// A command that starts.
    System,
    /// What it prints.
    Normal,
    /// Its messages, which git also has its progress in.
    Error,
    /// One of a terminal's 16 colors, as [`TerminalColor::Named`].
    Terminal(u8),
}

/// A line for the Console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleLine {
    /// Where the command runs: its repository's root.
    pub folder: Arc<Path>,
    pub parts: Vec<(ConsoleKind, String)>,
}

type Listener = Box<dyn Fn(&ConsoleLine) -> bool + Send>;

static LISTENERS: Mutex<Vec<Listener>> = Mutex::new(Vec::new());

/// Tells `listener` every line from now on, in any thread, until it returns false.
pub fn listen_to_console(listener: impl Fn(&ConsoleLine) -> bool + Send + 'static) {
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner).push(Box::new(listener));
}

fn tell(line: &ConsoleLine) {
    LISTENERS.lock().unwrap_or_else(PoisonError::into_inner).retain(|listener| listener(line));
}

/// What shows of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    /// `GitHandler.setSilent(true)`.
    Nothing,
    /// The command and its messages; what it prints isn't meant for people (`setStdoutSuppressed(true)`).
    Messages,
    Everything,
}

/// What shows of the command with these arguments. One that only reads is silent, unless it goes to a remote or a caller of IntelliJ's
/// asks for it.
fn shown(mut arguments: &[&str]) -> Shown {
    while let ["-c", _, rest @ ..] = arguments {
        arguments = rest;
    }
    let [command, options @ ..] = arguments else { return Shown::Nothing };
    let lists = options.iter().any(|option| option.starts_with("--format") || option.starts_with("--points-at"));
    match (*command, options.first().copied()) {
        ("checkout" | "cherry-pick" | "commit" | "fetch" | "push", _)
        | ("remote", Some("prune"))
        | ("worktree", Some("add" | "remove" | "lock" | "unlock")) => Shown::Everything,
        ("branch", _) if !lists => Shown::Everything,
        ("tag", _) if !lists => Shown::Messages,
        ("stash", Some("list" | "show")) => Shown::Nothing,
        ("update-index", _) if options.contains(&"--refresh") => Shown::Nothing,
        ("add" | "merge" | "mv" | "pull" | "rebase" | "reset" | "revert" | "rm" | "stash" | "update-index" | "update-ref", _) => {
            Shown::Messages
        }
        _ => Shown::Nothing,
    }
}

/// An argument as the command's line has it (`ParametersListUtil.escape`).
fn escaped(argument: &str) -> String {
    let argument = argument.replace('"', "\\\"");
    if !argument.is_empty() && !argument.contains(|c: char| c.is_whitespace() || c == '|') {
        return argument;
    }
    let text = argument.trim_end_matches('\\');
    // Backslashes at the end come after the quote.
    format!("\"{text}\"{}", &argument[text.len()..])
}

/// The first and last part of a text of too many characters (`StringUtil.shortenPathWithEllipsis`).
fn shortened(text: String) -> String {
    let count = text.chars().count();
    if count <= MOST {
        return text;
    }
    let first: String = text.chars().take(MOST * 3 / 10 - "...".len()).collect();
    first + "..." + &text.chars().skip(count - MOST * 7 / 10).collect::<String>()
}

/// The same for text of several colors, somewhat longer (`GitVcsConsoleWriter.showMessage`).
fn shortened_parts(parts: Vec<(ConsoleKind, String)>) -> Vec<(ConsoleKind, String)> {
    let count: usize = parts.iter().map(|(_, text)| text.chars().count()).sum();
    if count <= MOST * 12 / 10 {
        return parts;
    }
    let (first, last) = (MOST * 3 / 10, count - MOST * 7 / 10);
    let (mut kept, mut start) = (Vec::new(), 0);
    for (kind, text) in parts {
        let end = start + text.chars().count();
        if start < first {
            let begins: String = text.chars().take(first - start).collect();
            kept.push((kind, if end > first { begins + "..." } else { begins }));
        }
        if end > last {
            kept.push((kind, text.chars().skip(last.saturating_sub(start)).collect()));
        }
        start = end;
    }
    kept
}

/// A command whose lines show in the Console.
pub(crate) struct Recording {
    folder: Arc<Path>,
    shown: Shown,
}

impl Recording {
    /// Of a command that has started, if it shows.
    pub(crate) fn of(command: &Command) -> Option<Self> {
        let arguments: Vec<_> = command.get_args().map(|argument| argument.to_string_lossy()).collect();
        let shown = shown(&arguments.iter().map(AsRef::as_ref).collect::<Vec<_>>());
        if shown == Shown::Nothing {
            return None;
        }
        let folder: Arc<Path> = command.get_current_dir()?.into();
        let arguments: String = arguments.iter().map(|argument| format!(" {}", escaped(argument))).collect();
        let time = chrono::Local::now().format("%H:%M:%S%.3f");
        let text = shortened(format!("{time}: [{}] git{arguments}", folder.display()));
        tell(&ConsoleLine { folder: folder.clone(), parts: vec![(ConsoleKind::System, text)] });
        Some(Self { folder, shown })
    }

    /// `GitRebaser.rebase`: with what the command prints, too.
    pub(crate) fn with_output(self) -> Self {
        Self { shown: Shown::Everything, ..self }
    }

    /// What takes the command's messages.
    pub(crate) fn messages(&self) -> Lines {
        Lines::new(Some(self.folder.clone()), ConsoleKind::Error)
    }

    /// What takes the text that it prints.
    pub(crate) fn printed(&self) -> Lines {
        let folder = (self.shown == Shown::Everything).then(|| self.folder.clone());
        Lines::new(folder, ConsoleKind::Normal)
    }
}

/// Shows the lines of one of a command's outputs as they come (`BufferingTextSplitter`).
pub(crate) struct Lines {
    /// None if they aren't shown.
    folder: Option<Arc<Path>>,
    kind: ConsoleKind,
    /// The start of a line that has yet to end.
    begun: Vec<u8>,
    colors: AnsiDecoder,
}

impl Lines {
    fn new(folder: Option<Arc<Path>>, kind: ConsoleKind) -> Self {
        Self { folder, kind, begun: Vec::new(), colors: AnsiDecoder::default() }
    }

    /// Those of a command that doesn't show.
    pub(crate) fn hidden() -> Self {
        Self::new(None, ConsoleKind::Normal)
    }

    pub(crate) fn take(&mut self, mut bytes: &[u8]) {
        if self.folder.is_none() {
            return;
        }
        while let Some(end) = bytes.iter().position(|byte| matches!(byte, b'\n' | b'\r')) {
            self.begun.extend_from_slice(&bytes[..end]);
            self.end_line();
            bytes = &bytes[end + 1..];
        }
        self.begun.extend_from_slice(bytes);
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.begun);
        let Some(folder) = self.folder.clone().filter(|_| !line.is_empty()) else { return };
        let kind = |color| match color {
            TerminalColor::None => self.kind,
            TerminalColor::Default => ConsoleKind::Normal,
            TerminalColor::Named(index) => ConsoleKind::Terminal(index),
        };
        let parts = self.colors.decode(&String::from_utf8_lossy(&line)).into_iter().map(|(color, text)| (kind(color), text));
        let mut parts = shortened_parts(parts.collect());
        // `VcsConsoleLine.create`, which thereby loses blanks between two colors, too.
        parts.retain(|(_, text)| !text.trim().is_empty());
        if !parts.is_empty() {
            tell(&ConsoleLine { folder, parts });
        }
    }

    /// Reads an output to its end.
    pub(crate) fn read(mut self, output: Option<impl Read>) -> Vec<u8> {
        let (mut all, mut buffer) = (Vec::new(), [0; 4096]);
        let Some(mut output) = output else { return all };
        while let Ok(count @ 1..) = output.read(&mut buffer) {
            all.extend_from_slice(&buffer[..count]);
            self.take(&buffer[..count]);
        }
        all
    }
}

impl Drop for Lines {
    /// The last line may have no end.
    fn drop(&mut self) {
        self.end_line();
    }
}

/// Shows a line as if a command in `folder` had printed it, for the debug port.
pub fn print_to_console(folder: &Path, kind: ConsoleKind, text: &str) {
    Lines::new(Some(folder.into()), kind).take(text.as_bytes());
}

/// How a command runs.
#[derive(Default)]
pub(crate) struct Run {
    /// What it reads.
    pub(crate) input: Option<Vec<u8>>,
    /// Shows what it prints even if commands like it don't.
    pub(crate) shows_output: bool,
}

/// Runs a command to its end (`Command::output`), showing it in the Console if it is one of those.
pub(crate) fn output(command: &mut Command) -> std::io::Result<Output> {
    run(command, Run::default())
}

pub(crate) fn run(command: &mut Command, how: Run) -> std::io::Result<Output> {
    let stdin = if how.input.is_some() { Stdio::piped() } else { Stdio::null() };
    let mut child = command.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let recording = Recording::of(command).map(|recording| if how.shows_output { recording.with_output() } else { recording });
    // Written and read beside each other: each could fill its pipe while it waits for the other.
    let written = child.stdin.take().zip(how.input).map(|(mut stdin, input)| thread::spawn(move || stdin.write_all(&input)));
    let messages = recording.as_ref().map_or_else(Lines::hidden, Recording::messages);
    let stderr = child.stderr.take();
    let stderr = thread::spawn(move || messages.read(stderr));
    let stdout = recording.as_ref().map_or_else(Lines::hidden, Recording::printed).read(child.stdout.take());
    let (stderr, status) = (stderr.join().unwrap_or_default(), child.wait()?);
    if let Some(Ok(Err(error))) = written.map(|written| written.join()) {
        // One that succeeded without reading everything didn't need it, and one that failed says why.
        if status.success() && error.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(error);
        }
    }
    Ok(Output { status, stdout, stderr })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_shows() {
        let of = |line: &str| shown(&line.split(' ').collect::<Vec<_>>());
        for line in [
            "-c a=b -c c=d push --porcelain origin",
            "branch -D old",
            "branch new main",
            "remote prune origin",
            "fetch origin",
            "worktree add ../a main",
        ] {
            assert_eq!(of(line), Shown::Everything, "{line}");
        }
        for line in ["merge main", "stash push -m x", "tag v1", "tag -d v1", "-c rebase.x=y rebase main", "update-ref ORIG_HEAD 1"] {
            assert_eq!(of(line), Shown::Messages, "{line}");
        }
        for line in [
            "status -z",
            "stash list",
            "tag --points-at HEAD",
            "branch --format=%(refname)",
            "remote",
            "update-index -q --refresh",
            "worktree list",
        ] {
            assert_eq!(of(line), Shown::Nothing, "{line}");
        }
    }

    #[test]
    fn a_command_as_text() {
        let texts = ["main", "", "two words", "a|b", "say \"hi\"", "a\"b", "end\\", "two \\\\"].map(escaped);
        assert_eq!(texts, ["main", "\"\"", "\"two words\"", "\"a|b\"", "\"say \\\"hi\\\"\"", "a\\\"b", "end\\", "\"two \"\\\\"]);
    }

    #[test]
    fn long_texts() {
        let long = "x".repeat(2_000) + &"\u{e9}".repeat(12_000);
        let text = shortened(long.clone());
        assert_eq!((text.chars().count(), text.contains("\u{e9}...\u{e9}")), (MOST, true));
        let (normal, red) = (ConsoleKind::Normal, ConsoleKind::Terminal(1));
        let lengths = |parts: Vec<(ConsoleKind, String)>| {
            shortened_parts(parts).iter().map(|(kind, text)| (*kind, text.chars().count())).collect::<Vec<_>>()
        };
        assert_eq!(lengths(vec![(normal, "x".repeat(12_000))]), [(normal, 12_000)]);
        assert_eq!(lengths(vec![(normal, long)]), [(normal, 3_003), (normal, 7_000)]);
        let parts = [(normal, 1_000), (red, 9_000), (normal, 4_000)].map(|(kind, count)| (kind, "x".repeat(count)));
        assert_eq!(lengths(parts.into()), [(normal, 1_000), (red, 2_003), (red, 3_000), (normal, 4_000)]);
    }

    /// The lines from commands in a folder from here on.
    fn lines_of(folder: &Path) -> Arc<Mutex<Vec<(ConsoleKind, String)>>> {
        let (lines, folder) = (Arc::new(Mutex::new(Vec::new())), folder.to_owned());
        let kept = Arc::downgrade(&lines);
        listen_to_console(move |line| {
            let Some(kept) = kept.upgrade() else { return false };
            if *line.folder == *folder {
                let text = line.parts.iter().map(|(_, text)| text.as_str()).collect();
                kept.lock().unwrap().push((line.parts[0].0, text));
            }
            true
        });
        lines
    }

    #[test]
    fn lines_as_they_come() {
        let folder = tempfile::tempdir().unwrap();
        let heard = lines_of(folder.path());
        let mut lines = Lines::new(Some(folder.path().into()), ConsoleKind::Error);
        lines.take(b"Counting: 1%\rCounting: ");
        assert_eq!(heard.lock().unwrap().len(), 1);
        lines.take(b"2%\r\n  \n\ncaf\xc3");
        lines.take(b"\xa9");
        drop(lines);
        let heard: Vec<_> = heard.lock().unwrap().iter().map(|(_, text)| text.clone()).collect();
        assert_eq!(heard, ["Counting: 1%", "Counting: 2%", "caf\u{e9}"]);
    }

    #[test]
    fn a_repository_s_commands() {
        let (folder, repository) = crate::checkout::tests::repository();
        let heard = lines_of(repository.root());
        repository.create_branch("side", "HEAD", false).unwrap();
        repository.status(false).unwrap();
        repository.checkout(&crate::Checkout::Reference("side".into()), false).unwrap();
        repository.create_tag("v1", false, "two words", "").unwrap();
        repository.checkout(&crate::Checkout::Reference("none".into()), false).unwrap_err();
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        // Without the time, the folder and the options that all have.
        let command = |text: &str| {
            let (time, rest) = text.split_at(12);
            assert!(
                time.chars().enumerate().all(|(at, c)| if [2, 5].contains(&at) { c == ':' } else { c == '.' || c.is_ascii_digit() }),
                "{time}"
            );
            let options = "git -c core.quotepath=false -c log.showSignature=false ";
            rest.strip_prefix(&format!(": [{}] {options}", folder.path().display())).unwrap_or(rest).to_owned()
        };
        let lines: Vec<_> =
            heard.iter().map(|(kind, text)| (*kind, if *kind == ConsoleKind::System { command(text) } else { text.clone() })).collect();
        use ConsoleKind::{Error, System};
        let expected = [
            (System, "branch side HEAD"),
            (System, "checkout side --"),
            (Error, "Switched to branch 'side'"),
            (System, "tag -a -F - v1"),
            (System, "checkout none --"),
            (Error, "fatal: invalid reference: none"),
        ];
        assert_eq!(lines, expected.map(|(kind, text)| (kind, text.to_owned())));
    }
}
