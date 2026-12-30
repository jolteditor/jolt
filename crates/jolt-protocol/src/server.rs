//! The worker's side of a connection.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use async_channel::Sender;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{BoxFuture, Shared};
use jolt_git::Progress;

use crate::convert::Field as _;
use crate::messages::{Answers, Greeting, Request, Response};
use crate::pipe::{Message, Pipe};
use crate::wire;

/// What a request is answered with.
#[doc(hidden)]
pub struct Answering {
    number: u64,
    progress: Progress,
    outgoing: Sender<Message>,
    requests: Arc<Mutex<Requests>>,
}

/// The requests of a connection.
#[derive(Default)]
struct Requests {
    /// Those that aren't answered, and those that watch something, by their numbers.
    running: HashMap<u64, Progress>,
    watching: HashSet<u64>,
    /// Whether the connection has ended.
    is_ended: bool,
}

impl Requests {
    fn remove(&mut self, number: u64) {
        self.running.remove(&number);
        self.watching.remove(&number);
    }
}

impl Answering {
    pub(crate) fn progress(&self) -> &Progress {
        &self.progress
    }

    /// For a request that watches something. `response` makes a response of what it is told.
    pub(crate) fn updates<T>(&self, response: fn(T) -> Response) -> Updates<T> {
        let is_ended = {
            let mut requests = lock(&self.requests);
            requests.watching.insert(self.number);
            requests.is_ended
        };
        if is_ended {
            self.progress.cancel();
        }
        let (number, progress) = (self.number, self.progress.clone());
        Updates { number, progress, outgoing: self.outgoing.clone(), requests: self.requests.clone(), response }
    }
}

/// Tells who watches something what it is like now. Nobody does any more once this is dropped.
pub struct Updates<T> {
    number: u64,
    progress: Progress,
    outgoing: Sender<Message>,
    requests: Arc<Mutex<Requests>>,
    response: fn(T) -> Response,
}

impl<T> Updates<T> {
    /// Whether somebody still wants to know.
    pub fn are_wanted(&self) -> bool {
        !self.progress.is_cancelled()
    }

    pub fn tell(&self, state: T) {
        if self.are_wanted() {
            drop(self.outgoing.try_send(response(self.number, (self.response)(state).encoded())));
        }
    }

    /// Has `end` called once nobody wants to know any more, or now if that is so already.
    pub fn on_end(&self, end: impl Fn() + Send + 'static) {
        self.progress.on_cancel(end);
    }
}

impl<T> Drop for Updates<T> {
    fn drop(&mut self) {
        lock(&self.requests).remove(self.number);
    }
}

/// Ends what is watched with the connection.
struct EndWatching(Arc<Mutex<Requests>>);

impl Drop for EndWatching {
    fn drop(&mut self) {
        let watching: Vec<Progress> = {
            let mut requests = lock(&self.0);
            requests.is_ended = true;
            requests.watching.iter().filter_map(|number| requests.running.get(number)).cloned().collect()
        };
        watching.iter().for_each(Progress::cancel);
    }
}

/// Answers requests until the connection ends. `spawn` runs the task that answers one, which may take long and blocks its
/// thread meanwhile.
pub async fn serve(pipe: Pipe, worker: Arc<impl Answers>, spawn: impl Fn(BoxFuture<'static, ()>)) {
    let Pipe { outgoing, incoming } = pipe;
    let ours = Greeting::of_worker();
    let requests = Arc::new(Mutex::new(Requests::default()));
    let _end = EndWatching(requests.clone());
    // The end of what went first so far.
    let mut saved: Option<Shared<BoxFuture<'static, ()>>> = None;
    // Sending fails if nobody is there any more to get it.
    drop(outgoing.try_send(wire::encoded(wire::envelope::Kind::Greeting(ours.clone().into_wire()))));
    while let Ok(message) = incoming.recv().await {
        let request = match wire::decoded(&message) {
            Ok(Some(wire::envelope::Kind::Request(request))) => request,
            // The other side has ours, and says it if the two don't fit.
            Ok(Some(wire::envelope::Kind::Greeting(client))) => match Greeting::from_wire(client) {
                Ok(client) if !ours.fits(&client) => return,
                _ => continue,
            },
            Ok(Some(wire::envelope::Kind::Cancel(wire::Cancel { number }))) => {
                let progress = lock(&requests).running.get(&number).cloned();
                if let Some(progress) = progress {
                    progress.cancel();
                }
                continue;
            }
            Ok(Some(wire::envelope::Kind::Response(_) | wire::envelope::Kind::Progress(_))) => return,
            // A newer Jolt can do without an answer to what isn't a request.
            Ok(None) => continue,
            Err(error) => return log::error!("a message can't be read: {error}"),
        };
        let number = request.number;
        let refuse = |kind| drop(outgoing.try_send(response(number, kind)));
        match request.kind.map_or(Ok(None), Request::decoded) {
            Ok(Some(request)) => {
                let progress = Progress::default();
                let reports = outgoing.clone();
                progress.on_line(move |line| {
                    let line = wire::Progress { number, line: line.to_owned() };
                    drop(reports.try_send(wire::encoded(wire::envelope::Kind::Progress(line))));
                });
                lock(&requests).running.insert(number, progress.clone());
                let worker = worker.clone();
                let before = saved.clone().filter(|saved| saved.peek().is_none());
                let ends = request.goes_first().then(|| {
                    let (ends, end) = oneshot::channel::<()>();
                    saved = Some(end.map(|_| ()).boxed().shared());
                    ends
                });
                let answering = Answering { number, progress, outgoing: outgoing.clone(), requests: requests.clone() };
                spawn(Box::pin(async move {
                    // Dropped once it is answered.
                    let _ends = ends;
                    if let Some(before) = before {
                        before.await;
                    }
                    let is_awaited = request.changes();
                    let is_wanted = || is_awaited || !answering.progress.is_cancelled();
                    // It may be cancelled before it starts.
                    let answer = if is_wanted() { worker.answer(request, &answering) } else { None };
                    let mut requests = lock(&answering.requests);
                    if answer.is_some() || !requests.watching.contains(&number) {
                        requests.remove(number);
                    }
                    drop(requests);
                    if let Some(answer) = answer.filter(|_| is_wanted()) {
                        drop(answering.outgoing.try_send(response(number, answer.encoded())));
                    }
                }));
            }
            Err(unknown) => {
                log::error!("a request has no valid {unknown}");
                refuse(wire::response::Kind::Invalid(wire::Invalid { what: unknown.to_string() }));
            }
            Ok(None) => refuse(wire::response::Kind::NotSupported(wire::NotSupported {})),
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

fn response(number: u64, kind: wire::response::Kind) -> Message {
    wire::encoded(wire::envelope::Kind::Response(wire::Response { number, kind: Some(kind) }))
}
