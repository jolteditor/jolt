//! The connections to the workers, which have the projects' files and run their programs (`docs/remote.md`). The one for this
//! computer's projects runs in Jolt.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui::{App, AsyncApp, BackgroundExecutor, Global};
use jolt_git::{Error, Progress};
use jolt_protocol::{Ask, Client, GitRepository, MachinePath, ReadGitRepositories, Speaker, Talk, Watch, Watching, WorkerPath, pipe};
pub(crate) use jolt_ui::answers::{detach, in_time, in_time_on, then, then_in};
use jolt_worker::ChangesOnDisk;

struct Workers {
    local: Client,
}

impl Global for Workers {}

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

/// The same for what is also told more later.
pub(crate) fn talk<R: Talk>(root: &Path, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> (Watching<R>, Speaker<R>) {
    client(cx).talk(request(folder(root)))
}

/// The folder of a project, or of another worktree, as its worker has it.
pub(crate) fn folder(root: &Path) -> WorkerPath {
    MachinePath::local(root).on_machine().clone()
}

/// A path of the worker's as it is known here.
pub(crate) fn path(path: &WorkerPath) -> PathBuf {
    path.to_path_buf().unwrap_or_default()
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
        let local = local(cx.background_executor());
        ANYWHERE.set(Some((local.clone(), cx.to_async())));
        jolt_ui::files::set(std::sync::Arc::new(crate::files::OfWorker(local.clone())), cx);
        cx.set_global(Workers { local });
    }
    &cx.global::<Workers>().local
}

/// Starts the worker for this computer's projects, which what can only ask it needs.
pub(crate) fn start(cx: &mut App) {
    client(cx);
}

/// Asks the worker for this computer's projects.
pub(crate) fn ask_local<R: Ask>(request: R, cx: &mut App) -> BoxFuture<'static, Option<R::Answer>> {
    let answer = client(cx).ask(request);
    Box::pin(async move { answer.await.inspect_err(|error| log::error!("no answer from the worker: {error}")).ok() })
}

/// The answer to a request, if it comes in time.
pub(crate) fn now<R: Ask>(request: R, cx: &App) -> Option<R::Answer> {
    let answer = cx.try_global::<Workers>()?.local.ask(request);
    in_time(answer, cx).ok()?.ok()
}

thread_local! {
    /// The worker and the app, for what answers without being told the app.
    static ANYWHERE: RefCell<Option<(Client, AsyncApp)>> = const { RefCell::new(None) };
}

/// Asks where the app isn't at hand. `answered` hears the answer at once if it comes in time, and later with the app. It gives whether it could ask:
/// another thread than the main one can't.
pub(crate) fn ask_from_anywhere<R: Ask>(request: R, answered: impl FnOnce(R::Answer, Option<&mut App>) + 'static) -> bool {
    let Some((client, app)) = ANYWHERE.with_borrow(Clone::clone) else { return false };
    match in_time_on(client.ask(request), app.foreground_executor(), app.background_executor().is_test()) {
        Ok(Ok(answer)) => answered(answer, None),
        Ok(Err(error)) => log::error!("no answer from the worker: {error}"),
        Err(later) => app
            .spawn(async move |cx| {
                if let Ok(answer) = later.await {
                    cx.update(|cx| answered(answer, Some(cx)));
                }
            })
            .detach(),
    }
    true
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
    let delay = std::env::var("JOLT_WORKER_DELAY").ok().and_then(|delay| delay.parse().ok());
    #[cfg(test)]
    let delay = Some(TEST_DELAY.get()).filter(|turns| *turns > 0).or(delay);
    if let Some(milliseconds) = delay {
        let (slow, task) = jolt_protocol::delay(here, waiting(milliseconds, executor.clone()));
        executor.spawn(task).detach();
        here = slow;
    }
    let (client, read_answers) = Client::new(here);
    executor.spawn(read_answers).detach();
    let tasks = executor.clone();
    let changes = if executor.is_test() { ChangesOnDisk::Ignored } else { ChangesOnDisk::Told };
    executor.spawn(jolt_worker::serve(there, changes, move |task| tasks.spawn(task).detach())).detach();
    client
}

#[cfg(test)]
thread_local! {
    static TEST_DELAY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Has the workers that this thread's tests start from now on answer after so many turns ([`waiting`]). [`in_time`] waits for up to
/// a thousand.
#[cfg(test)]
pub(crate) fn delay_in_test(turns: u64) {
    TEST_DELAY.set(turns);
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
