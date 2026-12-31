//! The connections to the workers, which have the projects' files and run their programs (`docs/remote.md`): one for each computer.
//! The worker of this computer runs in Jolt.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::{FutureExt as _, StreamExt as _};
use gpui::{App, AsyncApp, BackgroundExecutor, Global};
use jolt_git::{Error, Progress};
use jolt_protocol::{
    Ask, Client, Clock, GitRepository, Pipe, ReadGitRepositories, Sessions, Speaker, Talk, TrustFolders, Watch, Watching, WorkerPath, pipe,
};
use jolt_remote::Link;
use jolt_settings::trusted_projects::{self, TrustChanged};
pub(crate) use jolt_ui::answers::{detach, in_time, in_time_on, then, then_in};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_worker::{ChangesOnDisk, Settings};

pub(crate) mod servers;
#[cfg(test)]
mod tests;
mod trial;

pub(crate) use servers::is_connected;
#[cfg(test)]
pub(crate) use trial::delay_in_test;
#[cfg(test)]
use trial::drop_in_test;

#[derive(Default)]
struct Workers(HashMap<Machine, Worker>);

impl Global for Workers {}

struct Worker {
    /// No other one has had it since Jolt started.
    number: usize,
    client: Client,
    host: Host,
    trial: Arc<trial::Trial>,
}

/// Where a worker runs.
enum Host {
    Jolt(Arc<Sessions<WorkerClock>>),
    Server(Arc<Link<WorkerClock>>),
}

/// Is set each time that a worker has forgotten what it was asked for, as when its computer started again. What was watched has ended
/// then, and anything may have changed.
pub(crate) struct NewSession(Machine);

impl Global for NewSession {}

impl NewSession {
    /// Whether it is about the worker that has the project at `root`.
    pub fn concerns(root: &MachinePath, cx: &App) -> bool {
        cx.global::<Self>().0 == root.machine()
    }
}

/// For the debug port: what happens to the connections to the workers.
pub fn disturb(how: &str, cx: &App) -> bool {
    let Some(workers) = cx.try_global::<Workers>() else { return false };
    for worker in workers.0.values() {
        match (how, &worker.host) {
            ("drop", _) => worker.trial.drop_now(),
            ("forget", Host::Jolt(sessions)) => sessions.end_all(),
            ("forget", Host::Server(_)) => {}
            _ => return false,
        }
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
    ask_on(&root.machine(), request(folder(root)), cx)
}

/// The worker that has a project, to ask several things one after the other.
#[derive(Clone)]
pub(crate) struct ProjectWorker {
    client: Client,
    machine: Machine,
    folder: WorkerPath,
}

impl ProjectWorker {
    /// The project's folder as the worker has it.
    pub fn folder(&self) -> WorkerPath {
        self.folder.clone()
    }

    /// Where the project is, which tells what the worker's paths are.
    pub fn machine(&self) -> &Machine {
        &self.machine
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
    let machine = root.machine();
    ProjectWorker { client: client(&machine, cx), machine, folder: folder(root) }
}

/// Watches something of the project at `root`, for as long as what this gives is kept.
pub(crate) fn watch<R: Watch>(root: &MachinePath, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> Watching<R> {
    client(&root.machine(), cx).watch(request(folder(root)))
}

/// The same for what is also told more later.
pub(crate) fn talk<R: Talk>(root: &MachinePath, request: impl FnOnce(WorkerPath) -> R, cx: &mut App) -> (Watching<R>, Speaker<R>) {
    client(&root.machine(), cx).talk(request(folder(root)))
}

/// The folder of a project, or of another worktree, as its worker has it.
pub(crate) fn folder(root: &MachinePath) -> WorkerPath {
    root.on_machine()
}

/// The folders of projects as the workers that have them know them.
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
    let answer = client(&root.machine(), cx).ask_with_progress(request(folder(root)), progress);
    Box::pin(async move { answer.await.map_err(no_answer) })
}

fn no_answer(error: impl std::fmt::Display) -> Error {
    Error(format!("No answer from the project's worker: {error}"))
}

/// The connection to a computer's worker. One to a server is made when it is first needed.
fn client(machine: &Machine, cx: &mut App) -> Client {
    if !cx.has_global::<Workers>() {
        cx.set_global(Workers::default());
        cx.on_app_quit(|cx| {
            // The windows close after this, and before what is awaited below.
            prepare_to_leave(cx);
            let link =
                |worker: &Worker| if let Host::Server(link) = &worker.host { Some((worker.client.clone(), link.clone())) } else { None };
            let links: Vec<_> = cx.try_global::<Workers>().into_iter().flat_map(|workers| workers.0.values().filter_map(link)).collect();
            let timers = cx.background_executor().clone();
            async move {
                // Everything else has said by now what it wants to. A server keeps a session for hours that it hears nothing more of.
                for (client, link) in &links {
                    client.leave();
                    link.close();
                }
                while !links.iter().all(|(_, link)| link.has_sent_all()) {
                    timers.timer(Duration::from_millis(5)).await;
                }
            }
        })
        .detach();
        jolt_ui::files::set(Arc::new(crate::files::OfWorkers), cx);
        cx.set_global(jolt_ui::browse_field::ServerChooser(crate::open_folder_dialog::choose));
        cx.observe_global::<TrustChanged>(|cx| {
            for (machine, worker) in &cx.global::<Workers>().0 {
                worker.client.tell_first(trusted(machine));
            }
        })
        .detach();
    }
    if let Some(worker) = cx.global::<Workers>().0.get(machine) {
        return worker.client.clone();
    }
    let (events, mut told) = mpsc::unbounded();
    let trial = Arc::new(trial::Trial::new(cx.background_executor().clone()));
    let clock = WorkerClock(cx.background_executor().clone());
    let (client, host) = match machine {
        Machine::Local => local(cx.background_executor(), clock, trial.clone()),
        Machine::Server(name) => {
            let link = servers::link(name, events.clone(), clock.clone(), cx);
            let (link_now, impair) = (link.clone(), trial.clone());
            let connect = move || {
                let (link, trial) = (link_now.clone(), impair.clone());
                async move { link.connect().await.map(|pipe| trial.impair(pipe)) }.boxed()
            };
            (connected(clock, connect, cx.background_executor()), Host::Server(link))
        }
    };
    client.tell_first(trusted(machine));
    client.on_new_session(move || drop(events.unbounded_send(servers::Event::NewSession)));
    ANYWHERE.with_borrow_mut(|clients| clients.insert(machine.clone(), (client.clone(), cx.to_async())));
    static NUMBER: AtomicUsize = AtomicUsize::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    cx.global_mut::<Workers>().0.insert(machine.clone(), Worker { number, client: client.clone(), host, trial });
    let of = machine.clone();
    cx.spawn(async move |cx| {
        while let Some(event) = told.next().await {
            cx.update(|cx| {
                // Another one may have taken its place.
                if cx.global::<Workers>().0.get(&of).is_none_or(|worker| worker.number != number) {
                    return;
                }
                match (event, &of) {
                    (servers::Event::NewSession, _) => cx.set_global(NewSession(of.clone())),
                    (event, Machine::Server(name)) => servers::take(name, event, cx),
                    (_, Machine::Local) => {}
                }
            });
        }
    })
    .detach();
    client
}

/// Starts the worker for this computer's projects, which what can only ask it needs.
pub(crate) fn start(cx: &mut App) {
    client(&Machine::Local, cx);
}

/// Whether there is a connection to the computer's worker, or one is being made. Lists don't connect to servers.
pub(crate) fn is_used(machine: &Machine, cx: &App) -> bool {
    *machine == Machine::Local || cx.try_global::<Workers>().is_some_and(|workers| workers.0.contains_key(machine))
}

/// Connects to a server, now if Jolt waits with the next attempt.
pub(crate) fn connect(machine: &Machine, cx: &mut App) {
    match link(machine, cx) {
        Some(link) => link.connect_now(),
        None => _ = client(machine, cx),
    }
}

fn link(machine: &Machine, cx: &App) -> Option<Arc<Link<WorkerClock>>> {
    match &cx.try_global::<Workers>()?.0.get(machine)?.host {
        Host::Server(link) => Some(link.clone()),
        Host::Jolt(_) => None,
    }
}

/// To be called when Jolt quits, before its views are gone.
pub(crate) fn prepare_to_leave(cx: &App) {
    cx.try_global::<Workers>().into_iter().flat_map(|workers| workers.0.values()).for_each(|worker| worker.client.prepare_to_leave());
}

/// Ends the connection to a server, whose projects are closed.
pub(crate) fn disconnect(machine: &Machine, cx: &mut App) {
    let (Machine::Server(name), Some(link)) = (machine, link(machine, cx)) else { return };
    cx.global::<Workers>().0[machine].client.leave();
    link.close();
    ANYWHERE.with_borrow_mut(|clients| clients.remove(machine));
    cx.global_mut::<Workers>().0.remove(machine);
    servers::forget(name, cx);
}

/// What the user has said about the folders of a computer.
fn trusted(machine: &Machine) -> TrustFolders {
    let Some(folders) = trusted_projects::on_machine(machine) else { return TrustFolders { everything: true, ..Default::default() } };
    let answered =
        |answer: bool| folders.projects.iter().filter(|(_, trusted)| **trusted == answer).map(|(path, _)| folder(path)).collect();
    TrustFolders {
        everything: false,
        trusted: answered(true),
        not_trusted: answered(false),
        locations: self::folders(&folders.locations),
        with_worktrees: folders.worktrees.iter().map(|shared| folder(shared)).collect(),
    }
}

/// Asks a computer's worker.
pub(crate) fn ask_on<R: Ask>(machine: &Machine, request: R, cx: &mut App) -> BoxFuture<'static, Option<R::Answer>> {
    let answer = client(machine, cx).ask(request);
    Box::pin(async move { answer.await.inspect_err(|error| log::error!("no answer from the worker: {error}")).ok() })
}

/// The answer to a request, if it comes in time.
pub(crate) fn now<R: Ask>(machine: &Machine, request: R, cx: &App) -> Option<R::Answer> {
    let answer = cx.try_global::<Workers>()?.0.get(machine)?.client.ask(request);
    in_time(answer, cx).ok()?.ok()
}

thread_local! {
    /// The workers and the app, for what answers without being told the app.
    static ANYWHERE: RefCell<HashMap<Machine, (Client, AsyncApp)>> = RefCell::default();
}

/// The connection to a worker where the app isn't at hand. There is none on another thread than the main one, and none to a server that nothing
/// has connected to.
pub(crate) fn from_anywhere(machine: &Machine) -> Option<Client> {
    ANYWHERE.with_borrow(|clients| clients.get(machine).map(|(client, _)| client.clone()))
}

/// Asks where the app isn't at hand. `answered` hears the answer at once if it comes in time, and later with the app. It gives whether it could
/// ask, see [`from_anywhere`].
pub(crate) fn ask_from_anywhere<R: Ask>(
    machine: &Machine,
    request: R,
    answered: impl FnOnce(R::Answer, Option<&mut App>) + 'static,
) -> bool {
    let Some((client, app)) = ANYWHERE.with_borrow(|clients| clients.get(machine).cloned()) else { return false };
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

/// The paths by the computers that they are on, this one first.
pub(crate) fn by_machine(paths: impl IntoIterator<Item = MachinePathBuf>) -> BTreeMap<Machine, Vec<MachinePathBuf>> {
    let mut machines = BTreeMap::<_, Vec<_>>::new();
    paths.into_iter().for_each(|path| machines.entry(path.machine()).or_default().push(path));
    machines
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

/// How long terminals run after Jolt has ended without closing them, as over an update.
const TERMINAL_LIMIT: Duration = Duration::from_secs(5 * 60);

/// Starts the worker for this computer's projects. The messages to it are the same as to any other.
fn local(executor: &BackgroundExecutor, clock: WorkerClock, trial: Arc<trial::Trial>) -> (Client, Host) {
    let settings = match executor.is_test() {
        true => Settings { changes_on_disk: ChangesOnDisk::Ignored, ..Settings::default() },
        false => Settings { terminal_limit: Some(TERMINAL_LIMIT), ..Settings::default() },
    };
    let tasks = executor.clone();
    let worker = jolt_worker::sessions(clock.clone(), settings, move |task| tasks.spawn(task).detach());
    let (tasks, accepts) = (executor.clone(), worker.clone());
    let connect = move || {
        let (here, there) = pipe();
        tasks.spawn(accepts.clone().accept(there)).detach();
        std::future::ready(Some(trial.impair(here))).boxed()
    };
    (connected(clock, connect, executor), Host::Jolt(worker))
}

/// A client whose connections `connect` makes.
fn connected(
    clock: WorkerClock,
    connect: impl Fn() -> BoxFuture<'static, Option<Pipe>> + Send + Sync + 'static,
    executor: &BackgroundExecutor,
) -> Client {
    let (pipe, later, connection) = jolt_protocol::sessions(clock, connect);
    let (client, read_answers) = Client::new(pipe, later);
    executor.spawn(connection).detach();
    executor.spawn(read_answers).detach();
    client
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
