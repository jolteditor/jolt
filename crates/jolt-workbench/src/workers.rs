//! The connections to the workers, which have the projects' files and run their programs (`docs/remote.md`). The one for this
//! computer's projects runs in Jolt.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{App, AsyncApp, BackgroundExecutor, Global};
use jolt_git::{Error, Progress};
use jolt_protocol::{Ask, Client, Clock, GitRepository, ReadGitRepositories, Sessions, Speaker, Talk, Watch, Watching, WorkerPath, pipe};
pub(crate) use jolt_ui::answers::{detach, in_time, in_time_on, then, then_in};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_worker::ChangesOnDisk;

#[cfg(test)]
mod tests;
mod trial;

#[cfg(test)]
pub(crate) use trial::delay_in_test;
#[cfg(test)]
use trial::drop_in_test;

struct Workers {
    local: Client,
    /// Has the worker forget all that it was asked for.
    forget: Box<dyn Fn()>,
    trial: Arc<trial::Trial>,
}

impl Global for Workers {}

/// Is set each time that a worker has forgotten what it was asked for, as when its computer started again. What was watched has ended
/// then, and anything may have changed.
pub(crate) struct NewSession;

impl Global for NewSession {}

/// For the debug port: what happens to the connection to the worker.
pub fn disturb(how: &str, cx: &App) -> bool {
    let Some(workers) = cx.try_global::<Workers>() else { return false };
    match how {
        "drop" => workers.trial.drop_now(),
        "forget" => (workers.forget)(),
        _ => return false,
    }
    true
}

/// Asks the worker that has the project at `root`. `request` is given the project's folder as that worker has it. There is no
/// answer if the connection ends.
pub(crate) fn ask<R: Ask>(
    root: &MachinePath,
    request: impl FnOnce(WorkerPath) -> R,
    cx: &mut App,
) -> BoxFuture<'static, Option<R::Answer>> {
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

pub(crate) fn of_project(root: &MachinePath, cx: &mut App) -> ProjectWorker {
    ProjectWorker { client: client(cx).clone(), folder: folder(root) }
}

/// Watches something of the project at `root`, for as long as what this gives is kept.
pub(crate) fn watch<R: Watch>(root: &MachinePath, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> Watching<R> {
    client(cx).watch(request(folder(root)))
}

/// The same for what is also told more later.
pub(crate) fn talk<R: Talk>(root: &MachinePath, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> (Watching<R>, Speaker<R>) {
    client(cx).talk(request(folder(root)))
}

/// The folder of a project, or of another worktree, as its worker has it.
pub(crate) fn folder(root: &MachinePath) -> WorkerPath {
    root.on_machine()
}

/// A path of the worker's as it is known here.
pub(crate) fn path(path: &WorkerPath) -> MachinePathBuf {
    MachinePathBuf::on(&Machine::Local, path)
}

/// The folders of projects on this computer as its worker has them.
pub(crate) fn folders(roots: &[MachinePathBuf]) -> Vec<WorkerPath> {
    roots.iter().map(|root| folder(root)).collect()
}

/// The repository that the project at `root` is in, with its worktrees.
pub(crate) fn repository(root: &MachinePath, with_commits: bool, cx: &mut App) -> BoxFuture<'static, Option<GitRepository>> {
    let answer = ask(root, |folder| ReadGitRepositories { folders: vec![folder], with_commits }, cx);
    Box::pin(async move { answer.await?.pop()? })
}

/// Has the worker that has the project at `root` change something. It is done though nobody may wait for the answer, unless
/// `progress` is cancelled.
pub(crate) fn change<R: Ask>(
    root: &MachinePath,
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
        let trial = Arc::new(trial::Trial::new(cx.background_executor().clone()));
        let (local, worker) = local(cx.background_executor(), trial.clone());
        let (tell, mut told) = mpsc::unbounded();
        local.on_new_session(move || drop(tell.unbounded_send(())));
        cx.spawn(async move |cx| {
            while told.next().await.is_some() {
                cx.update(|cx| cx.set_global(NewSession));
            }
        })
        .detach();
        ANYWHERE.set(Some((local.clone(), cx.to_async())));
        jolt_ui::files::set(std::sync::Arc::new(crate::files::OfWorker(local.clone())), cx);
        cx.set_global(Workers { local, forget: Box::new(move || worker.end_all()), trial });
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
fn local(executor: &BackgroundExecutor, trial: Arc<trial::Trial>) -> (Client, Arc<Sessions<WorkerClock>>) {
    let changes = if executor.is_test() { ChangesOnDisk::Ignored } else { ChangesOnDisk::Told };
    let clock = WorkerClock(executor.clone());
    let tasks = executor.clone();
    let worker = jolt_worker::sessions(clock.clone(), changes, move |task| tasks.spawn(task).detach());
    let (tasks, connected) = (executor.clone(), worker.clone());
    let connect = move || {
        let (here, there) = pipe();
        tasks.spawn(connected.clone().accept(there)).detach();
        let here = trial.impair(here);
        std::future::ready(Some(here)).boxed()
    };
    let (pipe, later, connection) = jolt_protocol::sessions(clock, connect);
    let (client, read_answers) = Client::new(pipe, later);
    executor.spawn(connection).detach();
    executor.spawn(read_answers).detach();
    (client, worker)
}

#[derive(Clone)]
struct WorkerClock(BackgroundExecutor);

impl Clock for WorkerClock {
    fn now(&self) -> Instant {
        self.0.now()
    }

    fn wait(&self, duration: Duration) -> BoxFuture<'static, ()> {
        // A test's clock goes on to the next timer when nothing else is left to do, so with those that never end it would never stop.
        if self.0.is_test() { Box::pin(std::future::pending()) } else { Box::pin(self.0.timer(duration)) }
    }
}
