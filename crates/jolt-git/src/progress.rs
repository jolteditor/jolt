// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/fetch/GitFetchSupportImpl.kt (the progress listener in doFetch)
// - plugins/git4idea/backend/src/commands/GitTextHandler.java (MyOSProcessHandler)
// - plugins/git4idea/backend/src/commands/GitStandardProgressAnalyzer.java

//! A git command's run that tells how far it is and that can be stopped.

use std::io::{BufRead as _, BufReader, Read as _};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::console::{Lines, Recording};

/// How often it looks whether git has ended.
const INTERVAL: Duration = Duration::from_millis(10);

/// What `ProgressIndicator` is to a command.
#[derive(Clone, Default)]
pub struct Progress(Arc<State>);

#[derive(Default)]
struct State {
    cancelled: AtomicBool,
    line: Mutex<String>,
    child: Mutex<Option<Child>>,
    on_line: Mutex<Option<Box<dyn Fn(&str) + Send>>>,
    on_cancel: Mutex<Option<Box<dyn Fn() + Send>>>,
}

fn locked<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `KillableProcessHandler.destroyProcess`: asks it to end, so that git takes its locks away. That sends SIGINT, which a process
/// started from a shell's background ignores, and git with it.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    // SAFETY: the child hasn't been waited for, so its number is still its own.
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    #[cfg(not(unix))]
    jolt_env::kill_tree(child).ok();
}

/// Starts a command that signals reach. It gets the mask of the thread that starts it, and one of macOS's dispatch queues,
/// where background work runs, blocks nearly all of them.
fn spawn(command: &mut Command) -> std::io::Result<Child> {
    #[cfg(unix)]
    // SAFETY: the sets are initialized by the calls they are passed to, and only this thread's mask changes meanwhile.
    unsafe {
        let (mut none, mut own) = (std::mem::zeroed(), std::mem::zeroed());
        libc::sigemptyset(&mut none);
        libc::pthread_sigmask(libc::SIG_SETMASK, &none, &mut own);
        let child = command.spawn();
        libc::pthread_sigmask(libc::SIG_SETMASK, &own, std::ptr::null_mut());
        child
    }
    #[cfg(not(unix))]
    command.spawn()
}

impl Progress {
    /// Stops the command that runs and those still to come.
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(on_cancel) = locked(&self.0.on_cancel).as_ref() {
            on_cancel();
        }
        let state = self.0.clone();
        let end = move || {
            if let Some(child) = locked(&state.child).as_mut() {
                stop(child);
            }
        };
        // Windows takes a while for it, which whoever cancels shouldn't wait for.
        if cfg!(unix) {
            end();
        } else {
            thread::spawn(end);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }

    /// The last line git reported (`indicator.text2`).
    pub fn line(&self) -> String {
        locked(&self.0.line).clone()
    }

    /// Has `cancel` called when it is cancelled, or now if it is already: for what runs elsewhere.
    pub fn on_cancel(&self, cancel: impl Fn() + Send + 'static) {
        let mut on_cancel = locked(&self.0.on_cancel);
        if self.is_cancelled() {
            cancel();
        }
        *on_cancel = Some(Box::new(cancel));
    }

    /// Has `tell` called with each line that is reported.
    pub fn on_line(&self, tell: impl Fn(&str) + Send + 'static) {
        *locked(&self.0.on_line) = Some(Box::new(tell));
    }

    /// Sets the last line.
    pub fn report(&self, line: String) {
        if let Some(on_line) = locked(&self.0.on_line).as_ref() {
            on_line(&line);
        }
        *locked(&self.0.line) = line;
    }

    /// Runs a command to its end; none once cancelled.
    pub(crate) fn output(&self, command: &mut Command) -> std::io::Result<Option<Output>> {
        let read = |stdout: Option<ChildStdout>, lines: Lines| {
            let reader = thread::spawn(move || lines.read(stdout));
            move || reader.join().unwrap_or_default()
        };
        self.run(command, read)
    }

    /// Runs a command, telling `each` the lines it prints as they come, without their ends. What it returns has only the messages.
    pub(crate) fn lines(&self, command: &mut Command, mut each: impl FnMut(&[u8])) -> std::io::Result<Option<Output>> {
        let mut read = |stdout: Option<ChildStdout>| {
            let mut stdout = BufReader::with_capacity(1 << 16, stdout?);
            let mut line = Vec::new();
            while let Ok(1..) = stdout.read_until(b'\n', &mut line) {
                each(line.strip_suffix(b"\n").unwrap_or(&line));
                line.clear();
            }
            Some(())
        };
        self.run(command, |stdout, _| {
            read(stdout);
            Vec::new
        })
    }

    /// Runs a command. `read` takes what it prints, with what shows it in the Console, and gives that once it has ended.
    fn run<R: FnOnce() -> Vec<u8>>(
        &self,
        command: &mut Command,
        read: impl FnOnce(Option<ChildStdout>, Lines) -> R,
    ) -> std::io::Result<Option<Output>> {
        if self.is_cancelled() {
            return Ok(None);
        }
        let mut child = spawn(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()))?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        *locked(&self.0.child) = Some(child);
        let recording = Recording::of(command);
        let mut messages = recording.as_ref().map_or_else(Lines::hidden, Recording::messages);
        // What reports is told here, on the thread that runs the command.
        let (said, saying) = mpsc::channel();
        thread::spawn(move || {
            let mut buffer = [0; 4096];
            let Some(mut stderr) = stderr else { return };
            while let Ok(count @ 1..) = stderr.read(&mut buffer) {
                if said.send(buffer[..count].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut all_messages = Vec::new();
        let mut hear = |said: Vec<u8>| {
            messages.take(&said);
            all_messages.extend(said);
            if let Some(line) = last_line(&all_messages)
                && line != self.line()
            {
                self.report(line);
            }
        };
        // Cancelled before it was known here.
        if self.is_cancelled() {
            self.cancel();
        }
        let printed = read(stdout, recording.as_ref().map_or_else(Lines::hidden, Recording::printed));
        let status = loop {
            let ended = locked(&self.0.child).as_mut().map(Child::try_wait).transpose()?.flatten();
            match ended {
                Some(status) => break status,
                None => match saying.recv_timeout(INTERVAL) {
                    Ok(said) => hear(said),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(INTERVAL),
                },
            }
        };
        *locked(&self.0.child) = None;
        if self.is_cancelled() {
            // What it started may still hold the pipes.
            return Ok(None);
        }
        saying.into_iter().for_each(hear);
        Ok(Some(Output { status, stdout: printed(), stderr: all_messages }))
    }
}

/// What one of git's long commands does, one after the other, and how much of the whole each is.
const OPERATIONS: [(&str, f64); 4] =
    [("counting objects:", 0.05), ("compressing objects:", 0.1), ("(?:receiving|writing) objects:", 0.8), ("resolving deltas:", 0.05)];
/// How many objects are taken for all of them, as git used to count them without saying how many there are.
const COUNTED_OBJECTS: f64 = 5000.;

/// How far a command that transfers objects is, from 0 to 1, by a line of its messages
/// (`GitStandardProgressAnalyzer.analyzeProgress`). None for a line that says nothing about it.
pub fn transferred(line: &str) -> Option<f64> {
    let mut before = 0.;
    for (index, (operation, share)) in OPERATIONS.iter().enumerate() {
        // The first one's number is a count, that of the others a percentage.
        let (unit, whole) = if index == 0 { ("", COUNTED_OBJECTS) } else { ("%", 100.) };
        let pattern = regex::Regex::new(&format!(r"(?i){operation} +(\d+){unit}")).ok()?;
        if let Some(number) = pattern.captures(line).and_then(|captures| captures[1].parse::<f64>().ok()) {
            return Some((before + share * (number / whole).min(1.)).min(1.));
        }
        before += share;
    }
    None
}

/// The last whole line of git's messages, whose progress goes over the same line again (`\r`).
fn last_line(bytes: &[u8]) -> Option<String> {
    let is_end = |byte: &u8| matches!(byte, b'\r' | b'\n');
    let whole = &bytes[..=bytes.iter().rposition(is_end)?];
    let line = whole.split(is_end).rfind(|line| !line.trim_ascii().is_empty())?;
    Some(String::from_utf8_lossy(line).trim_end().to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn the_last_whole_line() {
        assert_eq!(last_line(b"Counting: 1%\rCounting: 2%\rCoun").as_deref(), Some("Counting: 2%"));
        assert_eq!(last_line(b"From x\n * main\n\n").as_deref(), Some(" * main"));
        assert_eq!(last_line(b"Coun"), None);
    }

    #[test]
    fn how_far_a_transfer_is() {
        let of = |line| transferred(line).map(|fraction| (fraction * 1000.).round());
        assert_eq!(of("remote: Counting objects: 2500, done."), Some(25.));
        assert_eq!(of("Compressing objects:  50% (5/10)"), Some(100.));
        assert_eq!(of("Writing objects: 100% (12/12), 1.10 KiB | 1.10 MiB/s, done."), Some(950.));
        assert_eq!(of("remote: Resolving deltas:  20% (1/5)"), Some(960.));
        assert_eq!(of("To /somewhere"), None);
    }

    #[test]
    fn runs_to_the_end() {
        let progress = Progress::default();
        let output = progress.output(&mut shell("echo out; echo one >&2; echo two >&2; exit 3")).unwrap().unwrap();
        assert_eq!((output.stdout.as_slice(), output.stderr.as_slice()), (&b"out\n"[..], &b"one\ntwo\n"[..]));
        assert_eq!((output.status.code(), progress.line().as_str()), (Some(3), "two"));
    }

    #[test]
    fn stops_at_once() {
        // As in a dispatch queue's threads.
        unsafe {
            let mut all = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, std::ptr::null_mut());
        }
        let progress = Progress::default();
        let (other, start) = (progress.clone(), std::time::Instant::now());
        let stopper = thread::spawn(move || {
            while other.line() != "started" {
                thread::sleep(INTERVAL);
            }
            other.cancel();
        });
        assert!(progress.output(&mut shell("echo started >&2; exec sleep 20")).unwrap().is_none());
        stopper.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(10));
        // Nor does another start.
        assert!(progress.output(&mut shell("exit 0")).unwrap().is_none());
    }
}
