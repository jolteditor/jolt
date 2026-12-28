//! The program that installs an update: a copy of Jolt's, so that it can go on while Jolt itself is replaced.

use std::ffi::OsString;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::install::{Install, Updates};
use crate::replace::Step;
use crate::state::{Outcome, State, remove};
use crate::window::{News, Stage, Window};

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
/// The systems look through a program that they have not seen before.
pub const LONGEST_ANSWER: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
pub struct Plan {
    from: Version,
    to: Version,
    root: PathBuf,
    program: PathBuf,
    step: Step,
    /// A copy of this program.
    helper: PathBuf,
    /// Starts the install, whichever version is there.
    start: Vec<OsString>,
    state: State,
}

impl Plan {
    /// Has everything ready that takes a while, as nobody waits for it yet.
    pub fn new(install: &Install, from: &Version, to: &Version, step: Step, state: &State) -> Result<Self> {
        let Install { root, program } = install.clone();
        let helper = copy_program(state)?;
        // Windows and macOS look through it now, and not when the user waits for it.
        ask_version(&helper).context("Cannot run the updater")?;
        Ok(Self { from: from.clone(), to: to.clone(), root, program, step, helper, start: Vec::new(), state: state.clone() })
    }

    pub fn start(mut self, arguments: Vec<OsString>, state: &State) -> Result<()> {
        self.start = Install { root: self.root.clone(), program: self.program.clone() }.command(arguments);
        state.forget_started()?;
        state.write(PLAN, &self)?;
        let mut command = Command::new(&self.helper);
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

/// What a Jolt answers to `--version`.
pub fn ask_version(program: &Path) -> Result<String> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn()?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > LONGEST_ANSWER {
            _ = child.kill();
            _ = child.wait();
            bail!("no answer");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut answer = String::new();
    child.stdout.take().context("no output")?.read_to_string(&mut answer).ok();
    if !status.success() {
        bail!("{status}");
    }
    Ok(answer.trim().into())
}

/// Whether the program of a new version runs here at all, and is the version that the feed told of. If not, it would be found
/// out only after Jolt has quit, or offered as an update again and again.
pub fn check_new(new: &Install, version: &Version) -> Result<()> {
    // One that doesn't update itself would never be replaced again.
    if Updates::of(&new.program()) != Updates::Itself(new.clone()) {
        bail!("The update is not one that Jolt can install");
    }
    let answer = ask_version(&new.program()).context("The new version does not run on this system")?;
    if answer != format!("Jolt {version}") {
        bail!("The update is {answer:?}, not Jolt {version}");
    }
    Ok(())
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
        Helper { log: fs::File::create(plan.state.path(LOG))?, began: Instant::now(), window: None, plan }.run()
    });
    Some(if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

struct Helper {
    plan: Plan,
    log: fs::File,
    began: Instant,
    /// None if there can't be one, or it has failed.
    window: Option<Window>,
}

impl Helper {
    fn note(&self, text: impl std::fmt::Display) {
        _ = writeln!(&self.log, "{:8.3} {text}", self.began.elapsed().as_secs_f32());
    }

    fn tell(&mut self, news: News) {
        if let Some(window) = &mut self.window
            && let Err(error) = window.tell(&news)
        {
            self.window = None;
            self.note(format_args!("the window is gone: {error:#}"));
        }
    }

    /// Tells what became of the update, and waits until the user has read it: whether they have.
    fn tell_failure(&mut self, error: &anyhow::Error, back: bool) -> bool {
        self.tell(News::Failed { reason: format!("{error:#}"), back });
        self.window.as_ref().is_some_and(Window::is_read)
    }

    fn is_aborted(&self) -> bool {
        self.window.as_ref().is_some_and(Window::is_aborted)
    }

    fn close_window(&mut self) {
        if let Some(window) = self.window.take() {
            window.close();
        }
    }

    fn run(mut self) -> Result<()> {
        self.note(format_args!("updating {} from {} to {}", self.plan.root.display(), self.plan.from, self.plan.to));
        match Window::open(&self.plan.helper) {
            Ok(window) => self.window = Some(window),
            Err(error) => self.note(format_args!("no window: {error:#}")),
        }
        self.tell(News::Versions { from: self.plan.from.clone(), to: self.plan.to.clone() });
        self.tell(News::Stage(Stage::Waiting));
        let result = self.update();
        self.close_window();
        result
    }

    fn update(&mut self) -> Result<()> {
        let running = match self.plan.state.wait_for_exit(LONGEST_EXIT) {
            Ok(running) => running,
            // The old version still runs, so there is nothing to start either.
            Err(error) => return self.finish(Some(error)),
        };
        self.note("Jolt has quit");
        // The system lets go of an ended program's locks one after the other, on Windows maybe a while later.
        let lock = self.plan.state.wait_for_lock(LOCK, LONGEST_RELEASE);
        if self.is_aborted() {
            return self.abort(running);
        }
        self.tell(News::Stage(Stage::Installing));
        let applied = match &lock {
            Ok(Some(_)) => self.plan.step.apply(&self.plan.root, &|text| self.note(text)),
            Ok(None) => Err(anyhow!("Another update is under way")),
            Err(error) => Err(anyhow!("{error:#}")),
        };
        if let Err(error) = applied {
            self.note("the old version is still in place");
            drop(running);
            self.finish(Some(error))?;
            // It tells the user what went wrong, unless the window did.
            return self.start().map(drop);
        }
        self.note("the new version is in place");
        if self.is_aborted() {
            self.tell(News::Stage(Stage::Reverting));
            if let Err(error) = self.plan.step.undo(&self.plan.root) {
                return self.cannot_go_back(error);
            }
            return self.abort(running);
        }
        // The new version may ask as soon as it runs.
        self.set_outcome(None, false);
        drop(running);
        let started = self.start().and_then(|child| self.wait_for_start(child));
        // A failure before this leaves the package for another try.
        if let Err(error) = remove(&self.plan.state.path("package")) {
            self.note(format_args!("{error:#}"));
        }
        let Err(error) = started else { return self.finish(None) };

        self.note(format_args!("going back: {error:#}"));
        self.tell(News::Stage(Stage::Reverting));
        if let Err(error) = self.plan.state.set_broken(&self.plan.to) {
            self.note(format_args!("{error:#}"));
        }
        let running = self.plan.state.wait_for_exit(LONGEST_EXIT);
        let undone = self.plan.step.undo(&self.plan.root);
        drop(running);
        if let Err(error) = undone {
            return self.cannot_go_back(error);
        }
        self.finish(Some(error))?;
        self.start().map(drop)
    }

    /// The user has cancelled the update. The old version opens as if nothing had happened, and offers it again.
    fn abort(&mut self, running: fs::File) -> Result<()> {
        self.note("cancelled");
        drop(running);
        self.finish(None)?;
        self.start().map(drop)
    }

    fn cannot_go_back(&mut self, error: anyhow::Error) -> Result<()> {
        self.note(format_args!("cannot go back: {error:#}"));
        // There may be no Jolt that could tell it.
        self.tell_failure(&error, false);
        Err(error)
    }

    fn start(&mut self) -> Result<Child> {
        self.tell(News::Stage(Stage::Starting));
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

    fn set_outcome(&self, failure: Option<String>, told: bool) {
        let outcome = Outcome { from: self.plan.from.clone(), to: self.plan.to.clone(), failure, told };
        if let Err(error) = self.plan.state.set_outcome(&outcome) {
            self.note(format_args!("{error:#}"));
        }
    }

    fn finish(&mut self, failure: Option<anyhow::Error>) -> Result<()> {
        if let Some(failure) = failure {
            self.note(format_args!("failed: {failure:#}"));
            let told = self.tell_failure(&failure, true);
            self.set_outcome(Some(format!("{failure:#}")), told);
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
