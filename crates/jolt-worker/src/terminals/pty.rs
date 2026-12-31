//! The pseudo-terminal of a shell.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use jolt_protocol::TerminalSize;
use rustix::fs::{Mode, OFlags};
use rustix::io::FdFlags;
use rustix::process::{Pid, Signal};
use rustix::pty::OpenptFlags;
use rustix::termios::{InputModes, LocalModes, OptionalActions, Winsize};

/// The controlling side. The shell and its programs have the other.
pub struct Pty(File);

impl Pty {
    /// Starts a program with a new pseudo-terminal as its controlling terminal.
    pub fn start(mut command: Command, size: TerminalSize) -> io::Result<(Self, Child)> {
        let controller = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
        rustix::io::fcntl_setfd(&controller, FdFlags::CLOEXEC)?;
        rustix::pty::grantpt(&controller)?;
        rustix::pty::unlockpt(&controller)?;
        let name = rustix::pty::ptsname(&controller, Vec::new())?;
        let terminal: OwnedFd = rustix::fs::open(name, OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty())?;
        // So that Backspace deletes whole characters where the system edits the line.
        let mut modes = rustix::termios::tcgetattr(&terminal)?;
        modes.input_modes |= InputModes::IUTF8;
        rustix::termios::tcsetattr(&terminal, OptionalActions::Now, &modes)?;
        let pty = Self(controller.into());
        pty.resize(size)?;
        command.stdin(terminal.try_clone()?).stdout(terminal.try_clone()?).stderr(terminal);
        // SAFETY: only system calls, which are allowed between `fork` and `exec`.
        unsafe {
            command.pre_exec(|| {
                rustix::process::setsid()?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            });
        }
        let child = command.spawn()?;
        Ok((pty, child))
    }

    pub fn resize(&self, TerminalSize { screen, cell }: TerminalSize) -> io::Result<()> {
        let pixels = |cells: u16, size: u32| u16::try_from(u32::from(cells) * size).unwrap_or(0);
        let size = Winsize {
            ws_row: screen.rows,
            ws_col: screen.columns,
            ws_xpixel: pixels(screen.columns, cell.width),
            ws_ypixel: pixels(screen.rows, cell.height),
        };
        Ok(rustix::termios::tcsetwinsize(&self.0, size)?)
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        self.file().map(Self)
    }

    /// For another thread.
    pub fn file(&self) -> io::Result<File> {
        self.0.try_clone()
    }

    /// Whether a program reads a line without echo, as for passwords. Shells also turn off the echo, but read single characters.
    pub fn hides_typing(&self) -> bool {
        rustix::termios::tcgetattr(&self.0)
            .is_ok_and(|modes| modes.local_modes.contains(LocalModes::ICANON) && !modes.local_modes.contains(LocalModes::ECHO))
    }

    /// Whether the shell runs a program in the foreground.
    pub fn runs_program(&self, shell: u32) -> bool {
        let foreground = rustix::termios::tcgetpgrp(&self.0).ok();
        foreground.is_some_and(|foreground| i32::try_from(shell).ok().and_then(Pid::from_raw) != Some(foreground))
    }

    /// Ends the shell and the program in the foreground, with their child processes. Those that are still running after `within` are killed.
    pub fn end_programs(&self, shell: u32, within: Duration) {
        let shell = i32::try_from(shell).ok().and_then(Pid::from_raw);
        let foreground = rustix::termios::tcgetpgrp(&self.0).ok().filter(|foreground| Some(*foreground) != shell);
        let mut running: Vec<_> = [foreground, shell].into_iter().flatten().collect();
        for group in &running {
            _ = rustix::process::kill_process_group(*group, Signal::HUP);
        }
        let until = Instant::now() + within;
        loop {
            running.retain(|group| rustix::process::test_kill_process_group(*group).is_ok());
            if running.is_empty() {
                return;
            }
            if Instant::now() > until {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        for group in running {
            _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
}
