//! The worker's side of a connection.

use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, MutexGuard};

use async_channel::Sender;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::{BoxFuture, Shared};
use jolt_git::Progress;

use crate::convert::Field as _;
use crate::messages::{Answers, Greeting, Request, Response, Said, Talk};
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
    /// Of those that are talked to.
    ears: HashMap<u64, Arc<Mutex<Ear>>>,
    /// Whether the connection has ended.
    is_ended: bool,
}

/// Where what is said to a request goes.
enum Ear {
    /// Nobody listens. This was said meanwhile.
    Waiting(Vec<Said>),
    Listening(Box<dyn FnMut(Said) + Send>),
}

impl Ear {
    fn hear(&mut self, said: Said) {
        match self {
            Self::Waiting(waiting) => waiting.push(said),
            Self::Listening(listen) => listen(said),
        }
    }
}

impl Requests {
    /// What this gives must be dropped once the requests aren't locked any more: who listens may have the request's [`Updates`].
    #[must_use]
    fn remove(&mut self, number: u64) -> Option<Arc<Mutex<Ear>>> {
        self.running.remove(&number);
        self.watching.remove(&number);
        self.ears.remove(&number)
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

    /// For a request that is talked to.
    pub(crate) fn heard<R: Talk>(&self) -> Heard<R> {
        Heard { ear: lock(&self.requests).ears.get(&self.number).cloned(), request: PhantomData }
    }
}

/// What is said to a request after it was sent.
pub struct Heard<R: Talk> {
    /// `None` once the request is over.
    ear: Option<Arc<Mutex<Ear>>>,
    request: PhantomData<fn() -> R>,
}

impl<R: Talk> Heard<R> {
    /// Has `listen` called for all that is said, in its order and one after the other, until the request is over. It is on the thread
    /// that reads messages, so it must not take long.
    pub fn each(self, mut listen: impl FnMut(R::Said) + Send + 'static) {
        let Some(ear) = self.ear else { return };
        let mut listen = move |said| {
            if let Some(said) = R::said(said) {
                listen(said);
            }
        };
        let mut ear = lock(&ear);
        if let Ear::Waiting(waiting) = &mut *ear {
            std::mem::take(waiting).into_iter().for_each(&mut listen);
        }
        *ear = Ear::Listening(Box::new(listen));
    }
}

/// Why nobody watches something any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// It was said.
    Cancelled,
    /// The connection has ended, as when Jolt quits.
    Left,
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
    pub fn on_end(&self, end: impl Fn(End) + Send + 'static) {
        // The requests keep `end` until this one is over.
        let requests = Arc::downgrade(&self.requests);
        self.progress.on_cancel(move || {
            let has_left = requests.upgrade().is_none_or(|requests| lock(&requests).is_ended);
            end(if has_left { End::Left } else { End::Cancelled });
        });
    }
}

impl<T> Drop for Updates<T> {
    fn drop(&mut self) {
        let ear = lock(&self.requests).remove(self.number);
        drop(ear);
    }
}

/// Ends what is watched with the connection.
struct EndWatching(Arc<Mutex<Requests>>);

impl Drop for EndWatching {
    fn drop(&mut self) {
        let (watching, ears): (Vec<Progress>, _) = {
            let mut requests = lock(&self.0);
            requests.is_ended = true;
            let watching = requests.watching.iter().filter_map(|number| requests.running.get(number)).cloned().collect();
            (watching, std::mem::take(&mut requests.ears))
        };
        drop(ears);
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
                let (progress, ear) = {
                    let mut requests = lock(&requests);
                    (requests.running.get(&number).cloned(), requests.ears.remove(&number))
                };
                if let Some(progress) = progress {
                    progress.cancel();
                }
                drop(ear);
                continue;
            }
            Ok(Some(wire::envelope::Kind::Said(wire::Said { number, kind }))) => {
                let ear = lock(&requests).ears.get(&number).cloned();
                // A newer Jolt may say what this version doesn't know.
                if let (Some(ear), Some(said)) = (ear, kind) {
                    match Said::decoded(said) {
                        Ok(said) => lock(&ear).hear(said),
                        Err(error) => log::warn!("unknown input for request {number}: {error}"),
                    }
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
                {
                    let mut requests = lock(&requests);
                    requests.running.insert(number, progress.clone());
                    if request.talks() {
                        requests.ears.insert(number, Arc::new(Mutex::new(Ear::Waiting(Vec::new()))));
                    }
                }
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
                    let is_over = answer.is_some() || !requests.watching.contains(&number);
                    let ear = if is_over { requests.remove(number) } else { None };
                    drop(requests);
                    drop(ear);
                    if let Some(answer) = answer.filter(|_| is_wanted()) {
                        drop(answering.outgoing.try_send(response(number, answer.encoded()).in_bulk_if_long()));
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
