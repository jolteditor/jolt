//! The connections to the workers, which have the projects' files and run their programs (`docs/remote.md`). The one for this
//! computer's projects runs in Jolt.

use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui::{App, BackgroundExecutor, Context, Global, Task, Window};
use jolt_git::{Error, Progress};
use jolt_protocol::{Ask, Client, GitRepository, MachinePath, ReadGitRepositories, Watch, Watching, WorkerPath, pipe};

struct Workers {
    local: Client,
}

impl Global for Workers {}

/// How long the window may wait for an answer that is part of what it draws next. A worker on this computer takes less than a
/// millisecond for something small. What is far away is shown later.
const IN_TIME: Duration = Duration::from_millis(20);

/// Asks the worker that has the project at `root`. `request` is given the project's folder as that worker has it. There is no
/// answer if the connection ends.
pub(crate) fn ask<R: Ask>(root: &Path, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> BoxFuture<'static, Option<R::Answer>> {
    ask_local(request(folder(root)), cx)
}

/// The worker that has a project, to ask several things one after the other.
#[derive(Clone)]
pub(crate) struct ProjectWorker {
    client: Client,
    folder: WorkerPath,
}

impl ProjectWorker {
    /// The project's folder as the worker has it.
    pub fn folder(&self) -> WorkerPath {
        self.folder.clone()
    }

    /// There is no answer if the connection ends.
    pub async fn ask<R: Ask>(&self, request: R) -> Option<R::Answer> {
        self.client.ask(request).await.inspect_err(|error| log::error!("no answer from the worker: {error}")).ok()
    }

    /// Has something changed. It goes on to its end even if this is dropped; `progress` tells how it goes and cancels it.
    pub async fn change<R: Ask>(&self, request: R, progress: &Progress) -> Result<R::Answer, Error> {
        self.client.ask_with_progress(request, progress).await.map_err(no_answer)
    }
}

pub(crate) fn of_project(root: &Path, cx: &mut App) -> ProjectWorker {
    ProjectWorker { client: client(cx).clone(), folder: folder(root) }
}

/// Watches something of the project at `root`, for as long as what this gives is kept.
pub(crate) fn watch<R: Watch>(root: &Path, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> Watching<R> {
    client(cx).watch(request(folder(root)))
}

/// The folder of a project, or of another worktree, as its worker has it.
pub(crate) fn folder(root: &Path) -> WorkerPath {
    MachinePath::local(root).on_machine().clone()
}

/// The folders of projects on this computer as its worker has them.
pub(crate) fn folders(roots: &[PathBuf]) -> Vec<WorkerPath> {
    roots.iter().map(|root| folder(root)).collect()
}

/// The repository that the project at `root` is in, with its worktrees.
pub(crate) fn repository(root: &Path, with_commits: bool, cx: &mut App) -> BoxFuture<'static, Option<GitRepository>> {
    let answer = ask(root, |folder| ReadGitRepositories { folders: vec![folder], with_commits }, cx);
    Box::pin(async move { answer.await?.pop()? })
}

/// Has the worker that has the project at `root` change something. It is done though nobody may wait for the answer, unless
/// `progress` is cancelled.
pub(crate) fn change<R: Ask>(
    root: &Path,
    request: impl FnOnce(WorkerPath) -> R,
    progress: &Progress,
    cx: &mut App,
) -> BoxFuture<'static, Result<R::Answer, Error>> {
    let answer = client(cx).ask_with_progress(request(folder(root)), progress);
    Box::pin(async move { answer.await.map_err(no_answer) })
}

fn no_answer(error: impl std::fmt::Display) -> Error {
    Error(format!("No answer from the project's worker: {error}"))
}

fn client(cx: &mut App) -> &Client {
    if !cx.has_global::<Workers>() {
        cx.set_global(Workers { local: local(cx.background_executor()) });
    }
    &cx.global::<Workers>().local
}

/// Asks the worker for this computer's projects.
pub(crate) fn ask_local<R: Ask>(request: R, cx: &mut App) -> BoxFuture<'static, Option<R::Answer>> {
    let answer = client(cx).ask(request);
    Box::pin(async move { answer.await.inspect_err(|error| log::error!("no answer from the worker: {error}")).ok() })
}

/// The answer if it comes in time for what is drawn next, or else what waits for it.
pub(crate) fn in_time<T: 'static>(answer: BoxFuture<'static, T>, cx: &App) -> Result<T, impl Future<Output = T> + 'static> {
    cx.foreground_executor().block_with_timeout(IN_TIME, answer)
}

/// Has `this` go on with an answer: at once if that comes in time for what is drawn next. Otherwise this gives what waits for it,
/// which is over if that is dropped.
pub(crate) fn then<T: 'static, A: 'static>(
    answer: BoxFuture<'static, A>,
    this: &mut T,
    cx: &mut Context<T>,
    go_on: impl FnOnce(&mut T, A, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    let later = match in_time(answer, cx) {
        Ok(answer) => {
            go_on(this, answer, cx);
            return None;
        }
        Err(later) => later,
    };
    Some(cx.spawn(async move |this, cx| {
        let answer = later.await;
        this.update(cx, |this, cx| go_on(this, answer, cx)).ok();
    }))
}

/// The same for what needs its window.
pub(crate) fn then_in<T: 'static, A: 'static>(
    answer: BoxFuture<'static, A>,
    this: &mut T,
    window: &mut Window,
    cx: &mut Context<T>,
    go_on: impl FnOnce(&mut T, A, &mut Window, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    let later = match in_time(answer, cx) {
        Ok(answer) => {
            go_on(this, answer, window, cx);
            return None;
        }
        Err(later) => later,
    };
    Some(cx.spawn_in(window, async move |this, cx| {
        let answer = later.await;
        this.update_in(cx, |this, window, cx| go_on(this, answer, window, cx)).ok();
    }))
}

/// For what goes on whatever becomes of `this`.
pub(crate) fn detach(waiting: Option<Task<()>>) {
    if let Some(waiting) = waiting {
        waiting.detach();
    }
}

/// Numbers requests for the same thing, since a later one may be answered first. The answer to an earlier one is outdated then.
#[derive(Default)]
pub(crate) struct Order {
    asked: u64,
    answered: u64,
}

impl Order {
    /// The number of a new request.
    pub fn next(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// Whether the answer to a request is to be used.
    pub fn is_current(&mut self, number: u64) -> bool {
        let is_current = number > self.answered;
        self.answered = self.answered.max(number);
        is_current
    }
}

/// Starts the worker for this computer's projects. The messages to it are the same as to any other.
fn local(executor: &BackgroundExecutor) -> Client {
    let (mut here, there) = pipe();
    if let Some(milliseconds) = std::env::var("JOLT_WORKER_DELAY").ok().and_then(|delay| delay.parse().ok()) {
        let (slow, task) = jolt_protocol::delay(here, waiting(milliseconds, executor.clone()));
        executor.spawn(task).detach();
        here = slow;
    }
    let (client, read_answers) = Client::new(here);
    executor.spawn(read_answers).detach();
    let tasks = executor.clone();
    executor.spawn(jolt_worker::serve(there, move |task| tasks.spawn(task).detach())).detach();
    client
}

/// To try what a slow connection does (`JOLT_WORKER_DELAY`): waits as long as a message takes. Tests, whose clock stands still,
/// let all else that is ready run as many times instead.
fn waiting(milliseconds: u64, executor: BackgroundExecutor) -> impl Fn() -> BoxFuture<'static, ()> {
    move || {
        if !executor.is_test() {
            return Box::pin(executor.timer(Duration::from_millis(milliseconds)));
        }
        let mut turns = milliseconds;
        Box::pin(std::future::poll_fn(move |cx| {
            if turns == 0 {
                return Poll::Ready(());
            }
            turns -= 1;
            cx.waker().wake_by_ref();
            Poll::Pending
        }))
    }
}
