//! Jolt's side of a connection.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll, ready};

use async_channel::{Receiver, Sender};
use futures::channel::oneshot;
use jolt_git::Progress;

use crate::convert::Field as _;
use crate::messages::{Ask, Greeting, Request, Response, Talk, Watch};
use crate::pipe::{Message, Pipe};
use crate::wire;

/// Why a request has no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    /// The connection ended.
    Ended,
    /// The worker has forgotten the session, as when its computer started again. What a request was to change may have changed.
    Lost,
    /// The worker is of a version that doesn't know the request.
    NotSupported,
    /// The worker is of a version that this Jolt can't work with.
    OtherVersion(Greeting),
    /// One of the two can't read what the other sent.
    Unreadable(String),
}

impl fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended => f.write_str("the connection has ended"),
            Self::Lost => f.write_str("the connection to the worker was lost"),
            Self::NotSupported => f.write_str("not supported by the worker's version"),
            Self::OtherVersion(worker) => write!(f, "the worker's version is {}", worker.version),
            Self::Unreadable(error) => write!(f, "a message can't be read: {error}"),
        }
    }
}

impl std::error::Error for NoAnswer {}

/// Asks a worker. Its clones share the connection, which ends with the last of them.
#[derive(Clone)]
pub struct Client {
    connection: Arc<Mutex<Connection>>,
}

/// Reads an answer and passes it to who asked, or why there is none.
enum PassOn {
    Once(Box<dyn FnOnce(Received) + Send>),
    /// Also the answers that follow.
    Each(Box<dyn Fn(Received) + Send>),
}

type Received = Result<wire::response::Kind, NoAnswer>;

struct Waiting {
    pass_on: PassOn,
    /// The request, if another worker can be asked the same.
    again: Option<Message>,
    /// Is told what the worker reports.
    progress: Option<Progress>,
}

struct Connection {
    outgoing: Sender<Message>,
    /// What a worker is told before all else, by the requests' names.
    told_first: BTreeMap<&'static str, wire::request::Kind>,
    /// Is called once the worker has forgotten all that it was asked for before.
    on_new_session: Option<Box<dyn Fn() + Send>>,
    last_number: u64,
    /// Who waits for the answer to which request.
    waiting: HashMap<u64, Waiting>,
    worker: Option<Greeting>,
    /// Why there are no more answers.
    end: Option<NoAnswer>,
    /// Whether requests are left to end with the session.
    is_leaving: bool,
}

impl PassOn {
    fn pass_on(self, response: Received) {
        match self {
            Self::Once(pass_on) => pass_on(response),
            Self::Each(pass_on) => pass_on(response),
        }
    }
}

impl Connection {
    fn pass_on(&mut self, number: u64, response: Received) {
        match self.waiting.get(&number).map(|waiting| &waiting.pass_on) {
            // A request that isn't known has no more answers.
            Some(PassOn::Each(pass_on)) if !matches!(response, Ok(wire::response::Kind::NotSupported(_))) => pass_on(response),
            Some(_) => _ = self.waiting.remove(&number).map(|waiting| waiting.pass_on.pass_on(response)),
            None => {}
        }
    }
}

impl Connection {
    fn send(&self, kind: wire::envelope::Kind) {
        // This fails if nobody is there to get it. The connection ends then, which is the answer.
        drop(self.outgoing.try_send(wire::encoded(kind)));
    }

    /// Sends a request whose answer nobody waits for.
    fn tell(&mut self, kind: wire::request::Kind) {
        self.last_number += 1;
        self.send(wire::envelope::Kind::Request(wire::Request { number: self.last_number, kind: Some(kind) }));
    }

    /// Goes on with another session, whose worker knows nothing of this one. Gives those who won't get an answer.
    fn begin_anew(&mut self, outgoing: Sender<Message>) -> Vec<Waiting> {
        (self.outgoing, self.worker) = (outgoing, None);
        self.send(wire::envelope::Kind::Greeting(Greeting::of_client().into_wire()));
        for kind in self.told_first.clone().into_values() {
            self.tell(kind);
        }
        let mut waiting: Vec<_> = std::mem::take(&mut self.waiting).into_iter().collect();
        waiting.sort_by_key(|(number, _)| *number);
        let mut lost = Vec::new();
        for (number, mut waiting) in waiting {
            // Only once, as the request may be why the worker is gone.
            match waiting.again.take() {
                Some(request) => {
                    drop(self.outgoing.try_send(request));
                    self.waiting.insert(number, waiting);
                }
                None => lost.push(waiting),
            }
        }
        lost
    }
}

/// Reads the answers of a session until it ends. Tells why.
async fn read_answers(incoming: Receiver<Message>, connection: &Weak<Mutex<Connection>>) -> NoAnswer {
    while let Ok(message) = incoming.recv().await {
        let Some(connection) = connection.upgrade() else { break };
        match wire::decoded(&message) {
            Ok(Some(wire::envelope::Kind::Response(wire::Response { number, kind }))) => {
                let kind = kind.ok_or_else(|| NoAnswer::Unreadable("a response of an unknown kind".to_owned()));
                lock(&connection).pass_on(number, kind);
            }
            Ok(Some(wire::envelope::Kind::Progress(wire::Progress { number, line }))) => {
                let progress = lock(&connection).waiting.get(&number).and_then(|waiting| waiting.progress.clone());
                if let Some(progress) = progress {
                    progress.report(line);
                }
            }
            Ok(Some(wire::envelope::Kind::Greeting(worker))) => {
                let Ok(worker) = Greeting::from_wire(worker) else { continue };
                if !Greeting::of_client().fits(&worker) {
                    return NoAnswer::OtherVersion(worker);
                }
                lock(&connection).worker = Some(worker);
            }
            // What a newer worker says without being asked.
            Ok(_) => {}
            Err(error) => return NoAnswer::Unreadable(error.to_string()),
        }
    }
    NoAnswer::Ended
}

impl Client {
    /// Jolt is about to quit. Requests that nobody waits for any more aren't cancelled from now on, but end with the session. So the
    /// worker knows that Jolt has left ([`End::Left`](crate::End::Left)).
    pub fn prepare_to_leave(&self) {
        lock(&self.connection).is_leaving = true;
    }

    /// Nothing is asked any more, not by its clones either. The worker hears it and ends the session, where it would wait for another
    /// connection otherwise.
    pub fn leave(&self) {
        lock(&self.connection).outgoing.close();
    }

    /// Asks through `pipe`, and if that ends through the next one of `later`, whose worker has forgotten what it was asked before. Gives
    /// also the task that reads the answers, which has to run for as long as there is a client.
    pub fn new(pipe: Pipe, later: Receiver<Pipe>) -> (Self, impl Future<Output = ()> + Send + 'static) {
        let Pipe { outgoing, mut incoming } = pipe;
        let connection = Connection {
            outgoing,
            told_first: BTreeMap::new(),
            on_new_session: None,
            last_number: 0,
            waiting: HashMap::new(),
            worker: None,
            end: None,
            is_leaving: false,
        };
        connection.send(wire::envelope::Kind::Greeting(Greeting::of_client().into_wire()));
        let client = Self { connection: Arc::new(Mutex::new(connection)) };
        // The task doesn't keep the connection.
        let connection = Arc::downgrade(&client.connection);
        let task = async move {
            loop {
                let end = read_answers(incoming, &connection).await;
                let next = if end == NoAnswer::Ended { later.recv().await.ok() } else { None };
                let Some(connection) = connection.upgrade() else { return };
                let mut now = lock(&connection);
                let Some(next) = next else {
                    now.end = Some(end.clone());
                    let waiting = std::mem::take(&mut now.waiting);
                    drop(now);
                    return waiting.into_values().for_each(|waiting| waiting.pass_on.pass_on(Err(end.clone())));
                };
                incoming = next.incoming;
                let lost = now.begin_anew(next.outgoing);
                if let Some(tell) = &now.on_new_session {
                    tell();
                }
                drop(now);
                lost.into_iter().for_each(|waiting| waiting.pass_on.pass_on(Err(NoAnswer::Lost)));
            }
        };
        (client, task)
    }

    /// The same for a pipe that no other follows.
    pub fn over(pipe: Pipe) -> (Self, impl Future<Output = ()> + Send + 'static) {
        Self::new(pipe, async_channel::unbounded().1)
    }

    /// Has `tell` called each time that the worker has forgotten what it was asked for. It must not ask anything itself. What was watched
    /// has ended then, and what a request was to change may have changed. Requests that only read are asked again.
    pub fn on_new_session(&self, tell: impl Fn() + Send + 'static) {
        lock(&self.connection).on_new_session = Some(Box::new(tell));
    }

    /// Tells the worker what it has to know for later requests, now and again if it has forgotten the session. It takes the place of what
    /// it was told with a request of the same type.
    pub fn tell_first<R: Ask<Answer = ()>>(&self, request: R) {
        let kind = request.into().encoded();
        let mut connection = lock(&self.connection);
        connection.told_first.insert(R::NAME, kind.clone());
        connection.tell(kind);
    }

    /// Whether the worker knows a request. Until it has said what it knows, it is assumed to.
    pub fn supports<R: Ask>(&self) -> bool {
        lock(&self.connection).worker.as_ref().is_none_or(|worker| worker.requests.iter().any(|name| name == R::NAME))
    }

    /// Sends a request at once, so that requests arrive in the order that they were made in. Answers may come in another order.
    /// If what this returns is dropped before, one that only reads is cancelled.
    pub fn ask<R: Ask>(&self, request: R) -> Asked<R> {
        self.send(request, None)
    }

    /// The same for what takes long: `progress` is told what the worker reports, and cancels the request.
    pub fn ask_with_progress<R: Ask>(&self, request: R, progress: &Progress) -> Asked<R> {
        const { assert!(R::CHANGES, "one that only reads gets no answer once it is cancelled") };
        let asked = self.send(request, Some(progress.clone()));
        if let Some((client, number)) = asked.open.clone() {
            progress.on_cancel(move || client.cancel(number));
        }
        asked
    }

    fn send<R: Ask>(&self, request: R, progress: Option<Progress>) -> Asked<R> {
        let (answer, answered) = oneshot::channel();
        let pass_on = PassOn::Once(Box::new(move |response| {
            // Whoever asked may have lost interest.
            drop(answer.send(response.and_then(|answer| read(answer, R::answer))));
        }));
        let number = self.wait_for(request.into(), !R::CHANGES, pass_on, progress);
        Asked { answered, open: number.map(|number| (self.clone(), number)) }
    }

    /// Has the worker tell what something is like, now and each time that it changes, until what this returns is dropped.
    pub fn watch<R: Watch>(&self, request: R) -> Watching<R> {
        let (tell, told) = async_channel::unbounded();
        let pass_on = PassOn::Each(Box::new(move |response| {
            drop(tell.try_send(response.and_then(|state| read(state, R::state))));
        }));
        let number = self.wait_for(request.into(), false, pass_on, None);
        Watching { told, open: number.map(|number| (self.clone(), number)) }
    }

    /// The same for a request that is told more later.
    pub fn talk<R: Talk>(&self, request: R) -> (Watching<R>, Speaker<R>) {
        let watching = self.watch(request);
        let speaker = Speaker { open: watching.open.clone(), request: PhantomData };
        (watching, speaker)
    }

    /// Sends a request that is waited for, with its number. `None` if there will be no answer.
    fn wait_for(&self, request: Request, is_repeatable: bool, pass_on: PassOn, progress: Option<Progress>) -> Option<u64> {
        let kind = Some(request.encoded());
        let mut connection = lock(&self.connection);
        if let Some(end) = connection.end.clone() {
            drop(connection);
            pass_on.pass_on(Err(end));
            return None;
        }
        connection.last_number += 1;
        let number = connection.last_number;
        let request = wire::encoded(wire::envelope::Kind::Request(wire::Request { number, kind }));
        let again = is_repeatable.then(|| request.clone());
        connection.waiting.insert(number, Waiting { pass_on, again, progress });
        // While it is locked, so that all go to the session that they wait for, in the order of their numbers.
        drop(connection.outgoing.try_send(request));
        Some(number)
    }

    /// Has the worker stop what it does for a request, unless that is answered.
    fn cancel(&self, number: u64) {
        let connection = lock(&self.connection);
        if !connection.is_leaving && connection.waiting.contains_key(&number) {
            connection.send(wire::envelope::Kind::Cancel(wire::Cancel { number }));
        }
    }
}

/// The answer to a request, once it is there.
pub struct Asked<R: Ask> {
    answered: oneshot::Receiver<Result<R::Answer, NoAnswer>>,
    /// The request's number, until it is answered.
    open: Option<(Client, u64)>,
}

impl<R: Ask> Future for Asked<R> {
    type Output = Result<R::Answer, NoAnswer>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = ready!(Pin::new(&mut self.answered).poll(cx));
        self.open = None;
        Poll::Ready(answer.unwrap_or(Err(NoAnswer::Ended)))
    }
}

impl<R: Ask> Drop for Asked<R> {
    fn drop(&mut self) {
        if let Some((client, number)) = self.open.take().filter(|_| !R::CHANGES) {
            client.cancel(number);
            lock(&client.connection).waiting.remove(&number);
        }
    }
}

/// What a worker tells about something that is watched, as a stream. After an error there is nothing more.
pub struct Watching<R: Watch> {
    told: async_channel::Receiver<Result<R::State, NoAnswer>>,
    /// The request's number, unless there is no connection.
    open: Option<(Client, u64)>,
}

impl<R: Watch> Watching<R> {
    /// What it is like now, once that is known, and then what it has become each time. `None` if there is nothing more.
    pub async fn next(&mut self) -> Option<R::State> {
        let told = self.told.recv().await.ok()?;
        told.inspect_err(|error| log::error!("{}: {error}", R::NAME)).ok()
    }

    /// The next of these if it is there already.
    pub fn next_now(&mut self) -> Option<R::State> {
        self.told.try_recv().ok()?.ok()
    }
}

impl<R: Watch> Drop for Watching<R> {
    fn drop(&mut self) {
        if let Some((client, number)) = self.open.take() {
            client.cancel(number);
            lock(&client.connection).waiting.remove(&number);
        }
    }
}

/// Tells a request more, for as long as its answers are heard.
pub struct Speaker<R: Talk> {
    /// The request's number, unless there is no connection.
    open: Option<(Client, u64)>,
    request: PhantomData<fn(R)>,
}

impl<R: Talk> Speaker<R> {
    /// This is sent at once, so that all arrives in its order.
    pub fn say(&self, said: R::Said) {
        let Some((client, number)) = &self.open else { return };
        let connection = lock(&client.connection);
        if connection.waiting.contains_key(number) {
            connection.send(wire::envelope::Kind::Said(wire::Said { number: *number, kind: Some(said.into().encoded()) }));
        }
    }
}

/// What `of` takes from a response.
fn read<T>(response: wire::response::Kind, of: impl FnOnce(Response) -> Option<T>) -> Result<T, NoAnswer> {
    match response {
        wire::response::Kind::NotSupported(_) => Err(NoAnswer::NotSupported),
        wire::response::Kind::Invalid(wire::Invalid { what }) => Err(NoAnswer::Unreadable(what)),
        answer => {
            let response = Response::decoded(answer).map_err(|unknown| NoAnswer::Unreadable(unknown.to_string()))?;
            response.and_then(of).ok_or_else(|| NoAnswer::Unreadable("the answer to another request".to_owned()))
        }
    }
}

fn lock(connection: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    connection.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use futures::FutureExt;
    use futures::executor::block_on;
    use jolt_git::{CheckedOut, RepositoryState};

    use super::*;
    use crate::{MachinePath, ReadGitChanges, ReadGitCheckedOut, pipe};

    fn request(folder: &str) -> ReadGitCheckedOut {
        ReadGitCheckedOut { folder: MachinePath::new(folder).on_machine() }
    }

    fn checked_out(branch: &str) -> Option<CheckedOut> {
        Some(CheckedOut { state: RepositoryState::Normal, branch: Some(branch.to_owned()), detached_hash: None, tag: None })
    }

    fn respond(worker: &Pipe, number: u64, kind: wire::response::Kind) {
        let response = wire::envelope::Kind::Response(wire::Response { number, kind: Some(kind) });
        worker.outgoing.try_send(wire::encoded(response)).unwrap();
    }

    fn greet(worker: &Pipe, greeting: Greeting) {
        worker.outgoing.try_send(wire::encoded(wire::envelope::Kind::Greeting(greeting.into_wire()))).unwrap();
    }

    #[test]
    fn each_gets_the_answer_to_its_own_request() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let asked = ["/first", "/second"].map(request);
        let (first, second) = (client.ask(asked[0].clone()), client.ask(asked[1].clone()));
        let mut requests = Vec::new();
        while let Ok(message) = there.incoming.try_recv() {
            match wire::decoded(&message).unwrap().unwrap() {
                wire::envelope::Kind::Greeting(greeting) => assert_eq!(Greeting::from_wire(greeting), Ok(Greeting::of_client())),
                wire::envelope::Kind::Request(wire::Request { number, kind: Some(request) }) => {
                    let Ok(Some(Request::ReadGitCheckedOut(request))) = Request::decoded(request) else { panic!("another request") };
                    requests.push((number, request));
                }
                other => panic!("{other:?}"),
            }
        }
        let numbers: Vec<u64> = requests.iter().map(|(number, _)| *number).collect();
        assert_eq!(requests.into_iter().map(|(_, request)| request).collect::<Vec<_>>(), asked);
        // The second is answered first.
        for (number, branch) in numbers.iter().zip(["/first", "/second"]).rev() {
            respond(&there, *number, Response::ReadGitCheckedOut(checked_out(branch)).encoded());
        }
        // One that nobody waits for.
        respond(&there, 99, Response::ReadGitCheckedOut(None).encoded());
        drop(there);
        block_on(read_answers);
        assert_eq!(block_on(first), Ok(checked_out("/first")));
        assert_eq!(block_on(second), Ok(checked_out("/second")));
    }

    #[test]
    fn nobody_waits_after_the_connection_ended() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let mut before = Box::pin(client.ask(request("/a")));
        assert!((&mut before).now_or_never().is_none());
        drop(there);
        block_on(read_answers);
        assert_eq!(block_on(before), Err(NoAnswer::Ended));
        assert_eq!(block_on(client.ask(request("/a"))), Err(NoAnswer::Ended));
    }

    #[test]
    fn another_session_goes_on_with_what_only_reads() {
        let (here, there) = pipe();
        let (next, later) = async_channel::unbounded();
        let (client, read_answers) = Client::new(here, later);
        let mut read_answers = Box::pin(read_answers);
        let anew = Arc::new(Mutex::new(0));
        let told = anew.clone();
        client.on_new_session(move || *told.lock().unwrap() += 1);
        let folder = request("/a").folder;
        let delete = crate::DeleteGitWorktree { folder: folder.clone(), worktree: folder.clone(), files_first: false };
        let (read, changed) = (client.ask(request("/a")), client.ask(delete));
        let mut watching = client.watch(crate::WatchGitLog { folder });
        drop(client.ask(request("/dropped")));

        let numbers = |worker: &Pipe| {
            let sent = std::iter::from_fn(|| worker.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
            let number = |kind| match kind {
                wire::envelope::Kind::Greeting(_) => 0,
                wire::envelope::Kind::Request(wire::Request { number, .. }) => number,
                other => panic!("{other:?}"),
            };
            sent.filter(|kind| !matches!(kind, wire::envelope::Kind::Cancel(_))).map(number).collect::<Vec<_>>()
        };
        assert_eq!(numbers(&there), [0, 1, 2, 3, 4]);
        drop(there);
        let mut change_session = || {
            let (here, there) = pipe();
            next.try_send(here).unwrap();
            assert!((&mut read_answers).now_or_never().is_none());
            there
        };
        let there = change_session();
        assert_eq!((block_on(changed), block_on(watching.next())), (Err(NoAnswer::Lost), None));
        // One that is made now has another number than all before.
        let later = client.ask(request("/b"));
        assert_eq!(numbers(&there), [0, 1, 5]);
        respond(&there, 5, Response::ReadGitCheckedOut(checked_out("later")).encoded());
        drop(there);
        let there = change_session();
        assert_eq!(block_on(later), Ok(checked_out("later")));
        assert_eq!(block_on(read), Err(NoAnswer::Lost), "it was repeated once");
        assert_eq!((numbers(&there), *anew.lock().unwrap()), (vec![0], 2));
    }

    #[test]
    fn nothing_is_cancelled_when_jolt_quits() {
        let (here, there) = pipe();
        let (client, _read_answers) = Client::over(here);
        let asked = client.ask(request("/a"));
        client.prepare_to_leave();
        drop(asked);
        let sent = std::iter::from_fn(|| there.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
        assert!(!sent.into_iter().any(|message| matches!(message, wire::envelope::Kind::Cancel(_))));
    }

    #[test]
    fn what_nobody_waits_for_is_cancelled() {
        let (here, there) = pipe();
        let (client, _read_answers) = Client::over(here);
        drop(client.ask(request("/a")));
        let sent = std::iter::from_fn(|| there.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
        assert_eq!(sent.last(), Some(wire::envelope::Kind::Cancel(wire::Cancel { number: 1 })));
    }

    #[test]
    fn what_changes_something_is_stopped_on_purpose_only() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let folder = MachinePath::new("/a").on_machine();
        let delete = crate::DeleteGitWorktree { folder: folder.clone(), worktree: folder, files_first: false };
        let sent = || std::iter::from_fn(|| there.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
        drop(client.ask(delete.clone()));
        assert!(matches!(sent().last(), Some(wire::envelope::Kind::Request(wire::Request { number: 1, .. }))));

        let progress = Progress::default();
        let asked = client.ask_with_progress(delete, &progress);
        progress.cancel();
        assert_eq!(sent().last(), Some(wire::envelope::Kind::Cancel(wire::Cancel { number: 2 })));
        // The worker still says what has become of it.
        let line = wire::Progress { number: 2, line: "Deleting".into() };
        there.outgoing.try_send(wire::encoded(wire::envelope::Kind::Progress(line))).unwrap();
        respond(&there, 2, Response::DeleteGitWorktree(Ok(())).encoded());
        drop(there);
        block_on(read_answers);
        assert_eq!((block_on(asked), progress.line().as_str()), (Ok(Ok(())), "Deleting"));
    }

    #[test]
    fn what_is_watched_is_told_until_nobody_watches() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let folder = MachinePath::new("/a").on_machine();
        let mut watching = client.watch(crate::WatchGitLog { folder: folder.clone() });
        let mut unknown = client.watch(crate::WatchGitLog { folder });
        let state = |reading| Some(crate::GitLogState { reading, ..Default::default() });
        for reading in 1..=2 {
            respond(&there, 1, Response::WatchGitLog(state(reading)).encoded());
        }
        respond(&there, 2, wire::response::Kind::NotSupported(wire::NotSupported {}));
        let mut read_answers = Box::pin(read_answers);
        assert!((&mut read_answers).now_or_never().is_none());
        assert_eq!((block_on(watching.next()), block_on(watching.next())), (Some(state(1)), Some(state(2))));
        assert_eq!((block_on(unknown.next()), block_on(unknown.next())), (None, None));
        assert!(watching.next().now_or_never().is_none());
        drop(watching);
        let sent = std::iter::from_fn(|| there.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
        assert_eq!(sent.last(), Some(wire::envelope::Kind::Cancel(wire::Cancel { number: 1 })));
        assert!(lock(&client.connection).waiting.is_empty());

        let mut last = client.watch(crate::WatchGitLog { folder: request("/a").folder });
        drop(there);
        block_on(read_answers);
        assert_eq!(block_on(last.next()), None, "the connection has ended");
    }

    #[test]
    fn a_request_is_talked_to_until_nobody_hears_it() {
        let (here, there) = pipe();
        let (client, _read_answers) = Client::over(here);
        let server = crate::LanguageServerId { plugin: "rust".into(), server: "a".into() };
        let request = crate::RunLanguageServer { folder: request("/a").folder, server, default_exclusions: Vec::new() };
        let (told, speaker) = client.talk(request);
        speaker.say(crate::ToLanguageServer(b"one".to_vec()));
        speaker.say(crate::ToLanguageServer(b"two".to_vec()));
        let sent = || std::iter::from_fn(|| there.incoming.try_recv().ok()).map(|message| wire::decoded(&message).unwrap().unwrap());
        let said = |text: &[u8]| {
            wire::envelope::Kind::Said(wire::Said { number: 1, kind: Some(wire::said::Kind::ToLanguageServer(text.to_vec())) })
        };
        assert_eq!(sent().skip(2).collect::<Vec<_>>(), [said(b"one"), said(b"two")]);
        drop(told);
        speaker.say(crate::ToLanguageServer(b"three".to_vec()));
        assert_eq!(sent().collect::<Vec<_>>(), [wire::envelope::Kind::Cancel(wire::Cancel { number: 1 })]);
    }

    #[test]
    fn an_older_worker_says_what_it_does_not_know() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let unknown = client.ask(request("/a"));
        assert!(client.supports::<ReadGitCheckedOut>());
        greet(&there, Greeting { requests: vec![ReadGitChanges::NAME.to_owned()], ..Greeting::of_worker() });
        respond(&there, 1, wire::response::Kind::NotSupported(wire::NotSupported {}));
        drop(there);
        block_on(read_answers);
        assert_eq!(block_on(unknown), Err(NoAnswer::NotSupported));
        assert!(client.supports::<ReadGitChanges>() && !client.supports::<ReadGitCheckedOut>());
    }

    #[test]
    fn versions_too_far_apart_do_not_work_together() {
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let worker = Greeting { version: 9, oldest: 8, requests: Vec::new() };
        greet(&there, worker.clone());
        block_on(read_answers);
        assert_eq!(block_on(client.ask(request("/a"))), Err(NoAnswer::OtherVersion(worker)));
    }

    /// Messages of a newer version, written by hand: a field 1000 isn't in the .proto files.
    #[test]
    fn a_worker_answers_a_newer_jolt() {
        let (here, there) = pipe();
        // A kind of message, a feature and a request about Git that are unknown, the latter two with the numbers 6 and 7.
        here.outgoing.try_send(vec![0xc2, 0x3e, 0x00].into()).unwrap();
        here.outgoing.try_send(vec![0x12, 0x05, 0x08, 0x06, 0xc2, 0x3e, 0x00].into()).unwrap();
        here.outgoing.try_send(vec![0x12, 0x07, 0x08, 0x07, 0x12, 0x03, 0xc2, 0x3e, 0x00].into()).unwrap();
        // One without its folder.
        let incomplete = wire::git_request::Kind::ReadGitCheckedOut(wire::ReadGitCheckedOut::default());
        let incomplete = wire::request::Kind::Git(wire::GitRequest { kind: Some(incomplete) });
        let incomplete = wire::Request { number: 8, kind: Some(incomplete) };
        here.outgoing.try_send(wire::encoded(wire::envelope::Kind::Request(incomplete))).unwrap();
        here.outgoing.close();
        block_on(crate::serve(there, Arc::new(crate::messages::Unasked), |_| panic!("nothing to do")));
        let mut kinds = Vec::new();
        while let Ok(message) = here.incoming.try_recv() {
            if let Some(wire::envelope::Kind::Response(response)) = wire::decoded(&message).unwrap() {
                kinds.push((response.number, response.kind.unwrap()));
            }
        }
        let invalid = wire::response::Kind::Invalid(wire::Invalid { what: "folder".to_owned() });
        let not_supported = || wire::response::Kind::NotSupported(wire::NotSupported {});
        assert_eq!(kinds, [(6, not_supported()), (7, not_supported()), (8, invalid)]);
    }
}
