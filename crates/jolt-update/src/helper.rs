//! The program that installs an update: a copy of Jolt's, so that it can go on while Jolt itself is replaced.

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::install::Install;
use crate::replace::Step;
use crate::state::{Outcome, State, remove};

/// The helper's only argument besides the plan's path.
const ARGUMENT: &str = "--install-update";
pub const PLAN: &str = "plan.json";
/// Held through a whole update, first by Jolt and then by the helper.
pub const LOCK: &str = "update";
const LOG: &str = "update.log";
pub const OPEN: &str = "/usr/bin/open";

const LONGEST_EXIT: Duration = Duration::from_secs(60);
/// How long the update's lock may stay taken once Jolt has quit.
const LONGEST_RELEASE: Duration = Duration::from_secs(10);
/// A version that runs for this long is kept, even if it didn't report. By then the user would have quit a stuck one.
const LONGEST_START: Duration = Duration::from_secs(5 * 60);
const POLL: Duration = Duration::from_millis(50);

#[derive(Serialize, Deserialize)]
pub struct Plan {
    from: Version,
    to: Version,
    root: PathBuf,
    program: PathBuf,
    step: Step,
    /// Starts the install, whichever version is there.
    start: Vec<OsString>,
    state: State,
}

impl Plan {
    pub fn new(install: &Install, from: &Version, to: &Version, step: Step, state: &State) -> Self {
        let Install { root, program } = install.clone();
        Self { from: from.clone(), to: to.clone(), root, program, step, start: Vec::new(), state: state.clone() }
    }

    pub fn start(mut self, arguments: Vec<OsString>, state: &State) -> Result<()> {
        self.start = Install { root: self.root.clone(), program: self.program.clone() }.command(arguments);
        let helper = copy_program(state)?;
        state.forget_started()?;
        state.write(PLAN, &self)?;
        let mut command = Command::new(helper);
        command.arg(ARGUMENT).arg(state.path(PLAN)).current_dir(&state.folder);
        detach(&mut command).spawn()?;
        Ok(())
    }
}

/// Copies this program out of the install. Only its bytes: with the attributes of a downloaded file, macOS would ask the
/// user whether to open the copy.
fn copy_program(state: &State) -> Result<PathBuf> {
    let folder = state.path("helper");
    remove(&folder)?;
    fs::create_dir_all(&folder)?;
    let path = folder.join(format!("jolt{}", std::env::consts::EXE_SUFFIX));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o755);
    let mut copy = options.open(&path)?;
    std::io::copy(&mut fs::File::open(std::env::current_exe()?)?, &mut copy)?;
    Ok(path)
}

/// Lets a program go on when this one, or the terminal it is in, ends.
fn detach(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    {
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
}

/// Installs an update if this program was started for that, and then has nothing else to do. Call it first of all.
pub fn run_if_asked() -> Option<ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next()? != ARGUMENT {
        return None;
    }
    let result = arguments.next().context("no plan").and_then(|plan| {
        let plan: Plan = serde_json::from_slice(&fs::read(plan)?)?;
        Helper { log: fs::File::create(plan.state.path(LOG))?, began: Instant::now(), plan }.run()
    });
    Some(if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

struct Helper {
    plan: Plan,
    log: fs::File,
    began: Instant,
}

impl Helper {
    fn note(&self, text: impl std::fmt::Display) {
        _ = writeln!(&self.log, "{:8.3} {text}", self.began.elapsed().as_secs_f32());
    }

    fn run(self) -> Result<()> {
        self.note(format_args!("updating {} from {} to {}", self.plan.root.display(), self.plan.from, self.plan.to));
        let running = match self.plan.state.wait_for_exit(LONGEST_EXIT) {
            Ok(running) => running,
            // The old version still runs, so there is nothing to start either.
            Err(error) => return self.finish(Some(error)),
        };
        self.note("Jolt has quit");
        // The system lets go of an ended program's locks one after the other, on Windows maybe a while later.
        let lock = self.plan.state.wait_for_lock(LOCK, LONGEST_RELEASE);
        let applied = match &lock {
            Ok(Some(_)) => self.plan.step.apply(&self.plan.root),
            Ok(None) => Err(anyhow!("Another update is under way")),
            Err(error) => Err(anyhow!("{error:#}")),
        };
        if let Err(error) = applied {
            self.note("the old version is still in place");
            drop(running);
            self.finish(Some(error))?;
            // It tells the user what went wrong.
            return self.start().map(drop);
        }
        self.note("the new version is in place");
        // The new version may ask as soon as it runs.
        self.set_outcome(None);
        drop(running);
        let started = self.start().and_then(|child| self.wait_for_start(child));
        // A failure before this leaves the package for another try.
        if let Err(error) = remove(&self.plan.state.path("package")) {
            self.note(format_args!("{error:#}"));
        }
        let Err(error) = started else { return self.finish(None) };

        self.note(format_args!("going back: {error:#}"));
        if let Err(error) = self.plan.state.set_broken(&self.plan.to) {
            self.note(format_args!("{error:#}"));
        }
        let running = self.plan.state.wait_for_exit(LONGEST_EXIT);
        let undone = self.plan.step.undo(&self.plan.root);
        drop(running);
        if let Err(error) = undone {
            self.note(format_args!("cannot go back: {error:#}"));
            return Err(error);
        }
        self.finish(Some(error))?;
        self.start().map(drop)
    }

    fn start(&self) -> Result<Child> {
        let [program, arguments @ ..] = &*self.plan.start else { bail!("nothing to start") };
        let mut command = Command::new(program);
        command.args(arguments);
        if let Some(home) = std::env::home_dir() {
            command.current_dir(home);
        }
        self.note(format_args!("starting {command:?}"));
        detach(&mut command);
        if program == OPEN {
            // What it says when it can't open the app. Jolt itself has a log of its own.
            command.stderr(self.log.try_clone()?);
        }
        command.spawn().context("Cannot start Jolt")
    }

    /// Until the new version reports that it works, or ends without doing so.
    fn wait_for_start(&self, mut child: Child) -> Result<()> {
        let start = Instant::now();
        loop {
            // Before looking for the report, as it may end right after that.
            let ended = child.try_wait()?;
            if self.plan.state.has_started() {
                self.note("the new version works");
                break;
            }
            // `open` may end before the app that it started.
            if let Some(status) = ended
                && !self.plan.state.is_running()?
            {
                // That of `open` tells nothing about the app.
                let status = if self.plan.start[0] == OPEN { String::new() } else { format!(" ({status})") };
                bail!("The new version ended before it showed a window{status}");
            }
            if start.elapsed() > LONGEST_START {
                self.note("the new version did not report, but runs");
                break;
            }
            std::thread::sleep(POLL);
        }
        if self.plan.start[0] == OPEN {
            // Only `open` itself, which would stay as long as Jolt does.
            _ = child.kill();
            _ = child.wait();
        }
        Ok(())
    }

    fn set_outcome(&self, failure: Option<String>) {
        let outcome = Outcome { from: self.plan.from.clone(), to: self.plan.to.clone(), failure };
        if let Err(error) = self.plan.state.set_outcome(&outcome) {
            self.note(format_args!("{error:#}"));
        }
    }

    fn finish(&self, failure: Option<anyhow::Error>) -> Result<()> {
        if let Some(failure) = failure {
            self.note(format_args!("failed: {failure:#}"));
            self.set_outcome(Some(format!("{failure:#}")));
        }
        let install = Install { root: self.plan.root.clone(), program: self.plan.program.clone() };
        // Whatever is left is removed when Jolt starts the next time.
        if let Err(error) = self.plan.step.clean_up(&install).and_then(|()| forget_plan(&self.plan.state)) {
            self.note(format_args!("{error:#}"));
        }
        self.note("done");
        Ok(())
    }
}

fn forget_plan(state: &State) -> Result<()> {
    remove(&state.path(PLAN))?;
    state.forget_started()
}

/// Removes what a helper that was stopped, and one that wasn't, left.
pub fn clean_up(install: &Install, state: &State) -> Result<()> {
    crate::replace::remove_leftovers(install, state)?;
    forget_plan(state)?;
    remove(&state.path("helper"))
}
