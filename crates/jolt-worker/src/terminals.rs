//! Terminals. Each has its own process (`process`), which has the shell and the emulator and keeps running without a worker. The worker
//! passes messages on. See "Terminals and runs" in docs/remote.md.
//!
//! `~/.jolt/terminals` has a socket for each process, with the terminal's ID as its name. Workers of all versions use this folder.

#[cfg(unix)]
mod links;
#[cfg(unix)]
mod process;
#[cfg(unix)]
mod pty;
#[cfg(unix)]
mod searching;
#[cfg(unix)]
mod shell;
#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{hold_all, list, over_socket, run_if_asked, show, start, stop, stop_all};
#[cfg(not(unix))]
pub use unsupported::{hold_all, list, run_if_asked, show, start, stop, stop_all};

/// Windows needs ConPTY and named pipes instead of a PTY and sockets.
#[cfg(not(unix))]
mod unsupported {
    use std::time::Duration;

    use jolt_protocol::{Heard, ShowTerminal, StartTerminal, TerminalInfo, TerminalOutput, TerminalStarted, Updates, WorkerPath};

    pub fn run_if_asked() -> Option<std::process::ExitCode> {
        None
    }

    pub fn start(_: StartTerminal, _: Option<Duration>) -> TerminalStarted {
        TerminalStarted::Failed("Terminals are not supported on Windows".into())
    }

    pub fn hold_all() {}

    pub fn list(_: Option<&WorkerPath>) -> Vec<TerminalInfo> {
        Vec::new()
    }

    pub fn show(_: &str, updates: Updates<TerminalOutput>, _: Heard<ShowTerminal>) {
        updates.tell(TerminalOutput::Missing);
    }

    pub fn stop(_: &str) {}

    pub fn stop_all() {}
}
