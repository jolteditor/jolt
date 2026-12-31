//! What becomes of a Jolt that fails: another copy of the program shows what happened, once this one has ended.
//!
//! The failing program is in no state to show a window. So its panic hook starts the program again with [`SHOW`] and writes the
//! panic to its standard input. That copy waits until the input ends, which it does with the first program, however that ends.
//! A panic doesn't have to end Jolt: if it goes on and quits as usual, it says so there, and nothing is shown.
//!
//! What ends the program without a panic isn't noticed, such as a fault in a graphics driver.

mod dialog;

use std::backtrace::Backtrace;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::sync::Mutex;

use jolt_util::machine_path::MachinePathBuf;
use serde_json::{Value, json};

use crate::updates;

/// On the command line of the copy that shows a crash.
const SHOW: &str = "--show-crash";
/// The line that says that Jolt has quit as usual.
const QUIT: &str = "quit";
/// Where people tell of problems.
const NEW_ISSUE: &str = "https://github.com/jolteditor/jolt/issues/new";
/// GitHub answers one of 8000 with an error, and one of 6000 is forgotten when the user has to sign in first (2026-12-26).
const LONGEST_ADDRESS: usize = 5000;
const POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// The input of the copy that has been told of a panic.
static LISTENER: Mutex<Option<ChildStdin>> = Mutex::new(None);
/// The open projects, for opening them again.
static PROJECTS: Mutex<Vec<MachinePathBuf>> = Mutex::new(Vec::new());

/// A panic as the dialog shows it.
#[derive(Clone, Debug, PartialEq)]
struct Crash {
    /// In seconds since 1970.
    time: i64,
    thread: String,
    message: String,
    /// The line of the source.
    place: String,
    backtrace: String,
    projects: Vec<MachinePathBuf>,
}

impl Crash {
    fn to_line(&self) -> String {
        let projects: Vec<_> = self.projects.iter().map(|project| project.to_stored()).collect();
        json!({
            "time": self.time, "thread": self.thread, "message": self.message, "place": self.place, "backtrace": self.backtrace,
            "projects": projects,
        })
        .to_string()
    }

    fn from_line(line: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(line).ok()?;
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        Some(Self {
            time: value["time"].as_i64()?,
            thread: text("thread"),
            message: text("message"),
            place: text("place"),
            backtrace: text("backtrace"),
            projects: value["projects"].as_array()?.iter().filter_map(|project| project.as_str().map(MachinePathBuf::from)).collect(),
        })
    }

    /// The text that the dialog shows, and that goes into a report.
    fn details(&self) -> String {
        let system = format!("{}, {}", crate::system::name(), crate::system::architecture());
        let details = format!(
            "{}\n    at {}, thread {}\n\n{} {} ({})\n{system}\n\n{}",
            self.message,
            self.place,
            self.thread,
            updates::product(),
            updates::VERSION,
            updates::COMMIT,
            self.backtrace
        );
        without_home(&details, std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned)).as_deref())
    }
}

/// `text` without the name of the user, which is part of the paths in their home folder.
fn without_home(text: &str, home: Option<&str>) -> String {
    match home.filter(|home| home.len() > 1) {
        Some(home) => text.replace(home, "~"),
        None => text.to_owned(),
    }
}

/// The frames of a backtrace from the one that panicked on: those before it belong to the panic itself. The standard library
/// marks where they end; the names of some are also under `main`, which it runs in `std::panicking::catch_unwind`.
fn frames(backtrace: &str) -> String {
    const OF_PANIC: [&str; 5] =
        ["core::panicking::", "std::panicking::", "rust_begin_unwind", "core::result::unwrap_failed", "core::option::"];
    let lines: Vec<&str> = backtrace.lines().collect();
    let is_frame = |line: &str| line.trim_start().split_once(": ").is_some_and(|(number, _)| number.parse::<usize>().is_ok());
    let frames: Vec<usize> = (0..lines.len()).filter(|&index| is_frame(lines[index])).collect();
    let has = |frame: usize, names: &[&str]| names.iter().any(|name| lines[frame].contains(name));
    let marked = frames.iter().position(|&frame| has(frame, &["__rust_end_short_backtrace"]));
    let Some(first) = marked.or_else(|| frames.iter().position(|&frame| has(frame, &OF_PANIC))) else {
        return backtrace.to_owned();
    };
    let start = frames[first + 1..].iter().find(|&&frame| !has(frame, &OF_PANIC));
    lines[start.copied().unwrap_or(0)..].join("\n")
}

/// Which of the panics ended the program: the first one of the thread that had the last one. Those that follow it there come
/// from cleaning up.
fn cause(crashes: &[Crash]) -> Option<&Crash> {
    let last = crashes.last()?;
    crashes.iter().find(|crash| crash.thread == last.thread)
}

/// The address of a new issue on GitHub with the report filled in. Nobody has sent it yet then.
fn issue(crash: &Crash, comment: &str) -> String {
    let title = crash.message.lines().next().unwrap_or_default().chars().take(120).collect::<String>();
    let title = without_home(&title, std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned)).as_deref());
    let comment = if comment.trim().is_empty() { "(What were you doing when it happened?)" } else { comment.trim() };
    let details = crash.details();
    let mut lines: Vec<&str> = details.lines().collect();
    loop {
        let body = format!("{comment}\n\n```\n{}\n```\n", lines.join("\n"));
        let address = format!("{NEW_ISSUE}?title={}&body={}", encoded(&format!("Crash: {title}")), encoded(&body));
        if address.len() <= LONGEST_ADDRESS || lines.len() <= 1 {
            return address;
        }
        lines.pop();
    }
}

/// `text` in a query of an address.
fn encoded(text: &str) -> String {
    let keep = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte);
    text.bytes().map(|byte| if keep(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// From now on, a panic that ends Jolt is shown.
pub fn watch() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let message = info.payload_as_str().unwrap_or("Jolt failed without saying why").to_owned();
        let crash = Crash {
            time: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64),
            thread: std::thread::current().name().unwrap_or("without a name").to_owned(),
            message,
            place: info.location().map(ToString::to_string).unwrap_or_default(),
            backtrace: frames(&Backtrace::force_capture().to_string()),
            projects: PROJECTS.try_lock().map(|projects| projects.clone()).unwrap_or_default(),
        };
        tell(&crash.to_line());
        log::error!("{}\n    at {}, thread {}\n{}", crash.message, crash.place, crash.thread, crash.backtrace);
        log::logger().flush();
    }));
}

/// Writes a line to the copy that shows crashes, which is started for the first one. There is nobody to tell of a failure here.
fn tell(line: &str) {
    let Ok(mut listener) = LISTENER.try_lock() else { return };
    if listener.is_none() {
        let Ok(program) = std::env::current_exe() else { return };
        let started = Command::new(program).arg(SHOW).stdin(Stdio::piped()).spawn();
        *listener = started.ok().and_then(|mut child| child.stdin.take());
    }
    if let Some(input) = listener.as_mut() {
        let _ = writeln!(input, "{line}").and_then(|()| input.flush());
    }
}

/// Keeps the open projects in mind, for opening them again after a crash.
pub fn remember_projects(cx: &mut gpui::App) {
    let projects = jolt_workbench::projects_to_reopen(cx);
    if let Ok(mut known) = PROJECTS.lock() {
        *known = projects;
    }
}

/// Jolt quits as usual: panics that it survived are not shown.
pub fn quitting() {
    if LISTENER.lock().is_ok_and(|listener| listener.is_some()) {
        tell(QUIT);
    }
}

/// Whether this copy of the program was started to show a crash.
pub fn is_asked_to_show() -> bool {
    std::env::args_os().nth(1).is_some_and(|argument| argument == SHOW)
}

/// Shows the crash that the other program tells of, once that has ended.
pub fn show() -> ExitCode {
    let mut crashes = Vec::new();
    for line in std::io::stdin().lock().lines() {
        // It isn't UTF-8 only where a path isn't.
        let Ok(line) = line else { break };
        if line == QUIT {
            return ExitCode::SUCCESS;
        }
        crashes.extend(Crash::from_line(&line));
    }
    if let Some(crash) = cause(&crashes) {
        dialog::run(crash.clone());
    }
    ExitCode::SUCCESS
}

/// Before the id of the dialog's process on the command line of the Jolt that it starts, and waits for.
pub const WAITS: &str = "--waits";

/// The file that is there until the Jolt that the dialog of process `dialog` started has a window.
fn sign(dialog: &str) -> PathBuf {
    let digits: String = dialog.chars().filter(char::is_ascii_digit).collect();
    std::env::temp_dir().join(format!("jolt-restart-{digits}"))
}

/// Jolt while it starts again.
struct Restarting {
    program: Child,
    sign: PathBuf,
}

#[derive(Debug, PartialEq)]
enum Progress {
    Starting,
    HasWindow,
    /// It ended before it had one.
    Ended,
}

impl Restarting {
    /// Starts Jolt again with the projects that were open.
    fn start(projects: &[MachinePathBuf]) -> std::io::Result<Self> {
        let dialog = std::process::id().to_string();
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(WAITS).arg(&dialog);
        if !projects.is_empty() {
            command.arg(updates::REOPEN).args(projects);
        }
        Self::run(command, sign(&dialog))
    }

    fn run(mut command: Command, sign: PathBuf) -> std::io::Result<Self> {
        std::fs::write(&sign, "")?;
        match command.stdin(Stdio::null()).spawn() {
            Ok(program) => Ok(Self { program, sign }),
            Err(error) => {
                let _ = std::fs::remove_file(&sign);
                Err(error)
            }
        }
    }

    fn progress(&mut self) -> Progress {
        if !self.sign.exists() {
            Progress::HasWindow
        } else if matches!(self.program.try_wait(), Ok(Some(_))) {
            Progress::Ended
        } else {
            Progress::Starting
        }
    }
}

impl Drop for Restarting {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.sign);
    }
}

/// Tells the dialog of process `dialog` once Jolt has a window.
pub fn tell_window(dialog: &std::ffi::OsStr, cx: &mut gpui::App) {
    let sign = sign(&dialog.to_string_lossy());
    cx.spawn(async move |cx| {
        while cx.update(|cx| cx.windows().is_empty()) {
            cx.background_executor().timer(POLL).await;
        }
        let _ = std::fs::remove_file(sign);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash(thread: &str, message: &str) -> Crash {
        let projects = vec![PathBuf::from("/some/folder")];
        Crash {
            time: 1,
            thread: thread.into(),
            message: message.into(),
            place: "src/a.rs:1:2".into(),
            backtrace: "0: a\n1: b".into(),
            projects: projects.into_iter().map(Into::into).collect(),
        }
    }

    #[test]
    fn a_crash_survives_the_way_to_the_other_program() {
        let crash = crash("main", "two\nlines \"quoted\"");
        assert!(!crash.to_line().contains('\n'));
        assert_eq!(Crash::from_line(&crash.to_line()), Some(crash));
        assert_eq!(Crash::from_line("something else"), None);
    }

    #[test]
    fn the_first_panic_of_the_last_thread_is_the_cause() {
        let crashes = [crash("worker", "survived"), crash("main", "the cause"), crash("main", "while cleaning up")];
        assert_eq!(cause(&crashes).unwrap().message, "the cause");
        assert_eq!(cause(&[]), None);
    }

    #[test]
    fn frames_start_where_it_panicked() {
        let trace = "   0: std::backtrace::Backtrace::force_capture\n             at /rustc/a.rs:1\n   1: std::panicking::begin\n   2: core::panicking::panic_fmt\n             at /rustc/b.rs:1\n   3: jolt::main\n             at ./crates/jolt/src/main.rs:9\n   4: start";
        assert_eq!(frames(trace), "   3: jolt::main\n             at ./crates/jolt/src/main.rs:9\n   4: start");
        assert_eq!(frames("no frames"), "no frames");
        // On Windows, where `main` runs in a function of the same module.
        let trace = "   0: std::panicking::panic_with_hook\n   1: std::sys::backtrace::__rust_end_short_backtrace<x>\n   2: core::panicking::panic_fmt\n   3: jolt::main\n   4: std::panicking::catch_unwind\n   5: main";
        assert_eq!(frames(trace), "   3: jolt::main\n   4: std::panicking::catch_unwind\n   5: main");
    }

    #[test]
    fn the_dialog_waits_for_a_window() {
        assert_eq!(sign("12"), sign("../1/2"));
        let sign = |name: &str| std::env::temp_dir().join(format!("jolt-restart-test-{name}-{}", std::process::id()));
        // This program with an unknown option ends at once.
        let mut ends = Command::new(std::env::current_exe().unwrap());
        ends.arg("--no-such-option").stdout(Stdio::null()).stderr(Stdio::null());
        let mut restarting = Restarting::run(ends, sign("ends")).unwrap();
        assert!(sign("ends").exists());
        restarting.program.wait().unwrap();
        assert_eq!(restarting.progress(), Progress::Ended);
        std::fs::remove_file(sign("ends")).unwrap();
        assert_eq!(restarting.progress(), Progress::HasWindow);
        assert!(Restarting::run(Command::new("/no/such/program"), sign("missing")).is_err());
        assert!(!sign("missing").exists());
    }

    #[test]
    fn a_report_has_no_home_folder_and_is_not_too_long() {
        assert_eq!(without_home("at /Users/someone/code/a.rs", Some("/Users/someone")), "at ~/code/a.rs");
        assert_eq!(without_home("at /a.rs", Some("/")), "at /a.rs");
        let mut long = crash("main", "a & b = \u{e9}?");
        long.backtrace = "  12: some::function::with_a_name\n".repeat(2000);
        let address = issue(&long, "I pressed #1");
        assert!(address.len() <= LONGEST_ADDRESS && address.len() > LONGEST_ADDRESS - 200, "{}", address.len());
        assert!(address.starts_with("https://github.com/jolteditor/jolt/issues/new?title=Crash%3A%20a%20%26%20b%20%3D%20%C3%A9%3F&body=I%20pressed%20%231%0A%0A%60%60%60%0Aa%20%26"));
        assert!(address.ends_with("%60%60%60%0A"));
    }
}
