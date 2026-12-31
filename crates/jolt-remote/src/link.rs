//! Keeps the connection to a server: makes it, makes it again when it drops, and tells how it stands.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use futures::channel::oneshot;
use futures::future::{Either, select};
use jolt_protocol::{Clock, Pipe};

use crate::{Connector, Failure, Question, QuestionKind, Server, Step, Stop, lock};

/// How the connection to a server stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// `again` if there was one that dropped.
    Connecting {
        step: Step,
        again: bool,
    },
    Connected,
    /// It dropped, and couldn't be made again so far. The next attempt comes by itself after a time, or with [`Link::connect_now`].
    Waiting(Failure, Duration),
    /// There is none, and only [`Link::connect_now`] makes one.
    Failed(Failure),
}

/// What hears of a server, on any thread.
pub trait Listener: Send + Sync + 'static {
    fn changed(&self, state: State);
    fn asked(&self, question: Question);
}

pub struct Link<C> {
    server: Mutex<Server>,
    connector: Arc<Connector>,
    listener: Arc<dyn Listener>,
    clock: C,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    was_connected: bool,
    /// Whether the last attempt made a connection.
    is_connected: bool,
    is_closed: bool,
    /// Stops the attempt that is made, or ends the connection.
    stop: Option<Stop>,
    /// Ends the wait for the next one.
    wake: Option<oneshot::Sender<()>>,
    /// What the user has answered, by the question. It is kept in memory only.
    passwords: HashMap<String, String>,
}

impl<C: Clock + Clone> Link<C> {
    pub fn new(server: Server, connector: Arc<Connector>, listener: Arc<dyn Listener>, clock: C) -> Arc<Self> {
        Arc::new(Self { server: Mutex::new(server), connector, listener, clock, now: Mutex::default() })
    }

    /// Where the next attempt goes.
    pub fn set_server(&self, server: Server) {
        *lock(&self.server) = server;
        // They may be of another one.
        lock(&self.now).passwords.clear();
    }

    /// For [`jolt_protocol::sessions`]: a connection, however long it takes until there is one. `None` once it was closed.
    pub async fn connect(self: Arc<Self>) -> Option<Pipe> {
        let mut attempts = 0;
        loop {
            let again = {
                let now = lock(&self.now);
                if now.is_closed {
                    return None;
                }
                now.was_connected
            };
            let failure = match self.clone().attempt(again).await {
                Ok(pipe) => {
                    {
                        let mut now = lock(&self.now);
                        (now.was_connected, now.is_connected) = (true, true);
                    }
                    self.listener.changed(State::Connected);
                    return Some(pipe);
                }
                Err(failure) => failure,
            };
            let (wake, woken) = oneshot::channel();
            {
                let mut now = lock(&self.now);
                if now.is_closed {
                    return None;
                }
                now.wake = Some(wake);
            }
            // A name that is wrong stays wrong, and each attempt with a wrong password may be one too many.
            if again && !is_final(&failure) {
                attempts += 1;
                let after = jolt_protocol::retry_after(attempts);
                self.listener.changed(State::Waiting(failure, after));
                let waiting = self.clock.wait(after);
                if let Either::Left(_) = select(woken, waiting).await {
                    attempts = 0;
                }
            } else {
                self.listener.changed(State::Failed(failure));
                // The link is gone if this isn't sent.
                woken.await.ok()?;
                attempts = 0;
            }
        }
    }

    /// Doesn't wait for the next attempt.
    pub fn connect_now(&self) {
        if let Some(wake) = lock(&self.now).wake.take() {
            _ = wake.send(());
        }
    }

    /// Ends the connection, or the attempt that is made, for good. Who uses the connection has left it before
    /// ([`jolt_protocol::Client::leave`]), and what was said until then still goes to the server.
    pub fn close(&self) {
        let (stop, is_connected) = {
            let mut now = lock(&self.now);
            now.is_closed = true;
            now.wake = None;
            (now.stop.clone(), now.is_connected)
        };
        match stop {
            Some(stop) if is_connected => stop.stop_soon(),
            Some(stop) => stop.stop(),
            None => {}
        }
    }

    /// Whether nothing is left to send after [`Self::close`]. The `ssh` that has it goes on if Jolt ends now.
    pub fn has_sent_all(&self) -> bool {
        let now = lock(&self.now);
        !now.is_connected || now.stop.as_ref().is_none_or(Stop::has_sent_all)
    }

    async fn attempt(self: Arc<Self>, again: bool) -> Result<Pipe, Failure> {
        let (done, result) = oneshot::channel();
        let stop = Stop::default();
        {
            let mut now = lock(&self.now);
            if now.is_closed {
                return Err(Failure::Stopped);
            }
            now.is_connected = false;
            now.stop = Some(stop.clone());
        }
        let server = lock(&self.server).clone();
        thread::spawn(move || {
            let given = Arc::new(Mutex::new(HashMap::new()));
            let asked = {
                let (link, stop, given, used) = (self.clone(), stop.clone(), given.clone(), Mutex::new(HashSet::new()));
                move |question| link.asked(question, &stop, &given, &used)
            };
            let tell = |step| self.listener.changed(State::Connecting { step, again });
            let connected = self.connector.connect(&server, tell, Arc::new(asked), &stop);
            if connected.is_ok() {
                lock(&self.now).passwords.extend(lock(&given).drain());
            }
            // Nobody waits for it once the server was removed.
            drop(done.send(connected));
        });
        result.await.unwrap_or(Err(Failure::Stopped))
    }

    /// Answers a question that was answered in an earlier attempt, and passes on the others.
    fn asked(&self, question: Question, stop: &Stop, given: &Arc<Mutex<HashMap<String, String>>>, used: &Mutex<HashSet<String>>) {
        if question.kind == QuestionKind::Password {
            // What is asked twice was answered wrongly.
            let is_first = lock(used).insert(question.text.clone());
            let known = {
                let mut now = lock(&self.now);
                if is_first { now.passwords.get(&question.text).cloned() } else { now.passwords.remove(&question.text) }
            };
            if let Some(known) = known.filter(|_| is_first) {
                return question.answer(Some(known));
            }
        }
        let (stop, given, text, kind) = (stop.clone(), given.clone(), question.text.clone(), question.kind);
        self.listener.asked(question.heard(move |answer| match answer {
            Some(answer) if kind == QuestionKind::Password => _ = lock(&given).insert(text, answer.to_owned()),
            // `ssh` would ask again, or try another way.
            None if kind != QuestionKind::Notice => stop.stop(),
            _ => {}
        }));
    }
}

/// Whether it makes no sense to try again without the user.
fn is_final(failure: &Failure) -> bool {
    match failure {
        Failure::Refused(complaint) => ["Permission denied", "Host key verification failed", "Too many authentication failures"]
            .iter()
            .any(|refusal| complaint.contains(refusal)),
        Failure::NoSsh(_) | Failure::Unsupported { .. } | Failure::Stopped => true,
    }
}
