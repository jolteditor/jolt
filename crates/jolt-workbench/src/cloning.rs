//! A repository on its way to this computer, which is a project of the window once it is there. Jolt's own: IntelliJ opens a clone
//! in another window, and shows how far it is on its welcome screen only.

use std::sync::mpsc;
use std::time::Duration;

use gpui::{AppContext as _, Context, Entity, EventEmitter, SharedString, Task};
use jolt_protocol::CloneGitRepository;
use jolt_ui::progress_bar::ProgressBar;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

/// How often it looks how far git is.
const UPDATES: Duration = Duration::from_millis(100);
/// How long Jolt stays when it is left, for git to end.
const LEAVING: Duration = Duration::from_secs(5);

/// What to clone, and where to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CloneRequest {
    pub url: String,
    pub folder: MachinePathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CloneState {
    Running,
    /// Why git gave up.
    Failed(SharedString),
    /// It isn't open yet.
    Done,
}

pub(crate) struct Cloning {
    request: CloneRequest,
    name: SharedString,
    git: jolt_git::Progress,
    state: CloneState,
    /// How much of it is done, of 1.
    done: f64,
    /// What git is doing.
    line: SharedString,
    bar: Entity<ProgressBar>,
    work: Task<()>,
    /// Closes when git has ended, and what a stopped one leaves is gone.
    running: mpsc::Receiver<()>,
}

/// All of it is there.
pub(crate) struct Cloned;

impl EventEmitter<Cloned> for Cloning {}

impl Cloning {
    pub fn new(request: CloneRequest, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            name: request.folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().into(),
            request,
            git: Default::default(),
            state: CloneState::Running,
            done: 0.,
            line: SharedString::default(),
            bar: cx.new(|_| ProgressBar::default()),
            work: Task::ready(()),
            running: mpsc::channel().1,
        };
        this.start(cx);
        this
    }

    /// Clones it, or tries that again.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.git = Default::default();
        (self.state, self.done) = (CloneState::Running, 0.);
        // Until git has got an answer.
        self.line = self.request.url.clone().into();
        self.bar.update(cx, |bar, cx| bar.set_value(None, cx));
        let (CloneRequest { url, folder }, git) = (self.request.clone(), self.git.clone());
        let (runs, running) = mpsc::channel();
        self.running = running;
        let clone = crate::workers::change(&folder, |folder| CloneGitRepository { folder, url }, &git, cx);
        let clone = cx.background_spawn(async move {
            let _runs: mpsc::Sender<()> = runs;
            clone.await.unwrap_or_else(|error| Some(Err(error)))
        });
        self.work = cx.spawn(async move |this, cx| {
            let updates = async {
                while this.update(cx, |this, cx| this.update_progress(cx)).is_ok() {
                    cx.background_executor().timer(UPDATES).await;
                }
            };
            let result = {
                use futures::future::{Either, select};
                match select(std::pin::pin!(clone), std::pin::pin!(updates)).await {
                    Either::Left((result, _)) => result,
                    Either::Right(((), clone)) => clone.await,
                }
            };
            this.update(cx, |this, cx| this.ended(result, cx)).ok();
        });
        cx.notify();
    }

    fn update_progress(&mut self, cx: &mut Context<Self>) {
        let line = self.git.line();
        let Some(done) = jolt_git::clone_fraction(&line) else { return };
        // A submodule starts from the beginning.
        let done = done.max(self.done);
        let line = shown_line(&line);
        if self.line.as_ref() != line || self.percent() != percent(done) {
            (self.line, self.done) = (line.into(), done);
            let percent = self.percent();
            self.bar.update(cx, |bar, cx| bar.set_value(Some(percent), cx));
            cx.notify();
        }
    }

    fn ended(&mut self, result: Option<jolt_git::Result<()>>, cx: &mut Context<Self>) {
        match result {
            Some(Ok(())) => {
                (self.state, self.done) = (CloneState::Done, 1.);
                cx.emit(Cloned);
            }
            Some(Err(error)) => self.state = CloneState::Failed(error.0.into()),
            // Whoever stops it lets go of it.
            None => {}
        }
        cx.notify();
    }

    pub fn request(&self) -> &CloneRequest {
        &self.request
    }

    pub fn folder(&self) -> &MachinePath {
        &self.request.folder
    }

    pub fn name(&self) -> &SharedString {
        &self.name
    }

    pub fn state(&self) -> &CloneState {
        &self.state
    }

    pub fn line(&self) -> &SharedString {
        &self.line
    }

    pub fn bar(&self) -> &Entity<ProgressBar> {
        &self.bar
    }

    fn percent(&self) -> i32 {
        percent(self.done)
    }

    /// How far it is, in a word.
    pub fn status(&self) -> SharedString {
        match self.state {
            CloneState::Running => format!("{}%", self.percent()).into(),
            CloneState::Failed(_) => "Failed".into(),
            CloneState::Done => "Cloned".into(),
        }
    }

    /// Has git end what it is doing. It has taken away what was there once the task is done.
    pub fn stop(&mut self) -> Task<()> {
        self.git.cancel();
        // The task tells, so there is nothing to wait for when this is dropped.
        self.running = mpsc::channel().1;
        std::mem::replace(&mut self.work, Task::ready(()))
    }

    /// Ends git before Jolt itself ends. On Windows it would go on, and leave what it has made.
    pub fn leave(&self) {
        self.git.cancel();
        if cfg!(windows) {
            self.running.recv_timeout(LEAVING).ok();
        }
    }
}

/// With the window, whose closing ends Jolt before it is told that it ends.
impl Drop for Cloning {
    fn drop(&mut self) {
        self.leave();
    }
}

fn percent(done: f64) -> i32 {
    (done * 100.) as i32
}

/// Git's line without who says it, and with one space where it lines up numbers.
fn shown_line(line: &str) -> String {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::shown_line;

    #[test]
    fn shows_what_git_says() {
        assert_eq!(shown_line("remote: Counting objects:   7% (1/12)   "), "Counting objects: 7% (1/12)");
        let receiving = "Receiving objects:  40% (4/10), 1.20 MiB | 2.40 MiB/s";
        assert_eq!(shown_line(receiving), "Receiving objects: 40% (4/10), 1.20 MiB | 2.40 MiB/s");
    }
}
