//! Sessions, which outlive the connections that carry their messages. Each side numbers its messages, and keeps them until the
//! other has confirmed them. After a connection dropped, Jolt makes another one, and each side sends what the other lacks.
//!
//! What uses a session sees a [`Pipe`], which lasts for as long as the session. A connection is a pipe too, but its messages are
//! frames, and it ends when it drops.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_channel::{Receiver, Sender};
use futures::FutureExt as _;
use futures::future::{BoxFuture, Either, select};
use prost::Message as _;

use crate::pipe::{Message, Pipe, pipe};
use crate::sending::{Assembly, Part, Priority, Queue, Window};
use crate::wire::{Frame, MessagePriority, NumberedMessage, OpenSession, SessionEnded, SessionOpened, SessionUnknown, frame::Kind};

/// How often each side says what it has received, also if that is nothing.
const SIGN_OF_LIFE: Duration = Duration::from_secs(5);
/// A connection that is silent for this long is lost.
const LOST_AFTER: Duration = Duration::from_secs(20);
/// The same once this side has asked for a sign of life, as after the computer slept.
const LOST_AFTER_ASKING: Duration = Duration::from_secs(5);
/// How long Jolt waits before each try to connect, and before all later ones the last.
const RETRIES: [u64; 9] = [0, 5, 5, 10, 10, 10, 10, 10, 30];

/// How long to wait before an attempt to connect, after that many that failed.
pub fn retry_after(attempts: usize) -> Duration {
    Duration::from_secs(RETRIES[attempts.min(RETRIES.len() - 1)])
}

/// How long a worker keeps a session without a connection.
const KEPT_FOR: Duration = Duration::from_secs(3 * 60 * 60);
/// How much either side keeps while there is no connection. Beyond that the session ends.
const KEPT_SIZE: usize = 64 << 20;
/// What has been received is confirmed at once when it is this much, so that the other side needn't keep more.
const CONFIRMED_SIZE: usize = 1 << 20;

/// The time, as whatever runs the sessions has it.
pub trait Clock: Clone + Send + Sync + 'static {
    fn now(&self) -> Instant;
    fn wait(&self, duration: Duration) -> BoxFuture<'static, ()>;

    /// That of the computer, which goes on while it sleeps.
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }
}

type SessionId = Vec<u8>;

/// Jolt tells sessions apart by it. It need not be secret, as only the user's own programs reach a worker.
fn new_id() -> SessionId {
    // Each has other keys, which are random.
    (0..2).flat_map(|_| RandomState::new().build_hasher().finish().to_le_bytes()).collect()
}

/// One side of a session.
struct Session<C> {
    clock: C,
    /// The other end of what uses the session.
    user: Pipe,
    /// The number of the last message of this side, and those that aren't confirmed.
    sent: u64,
    kept: VecDeque<(u64, Part)>,
    kept_size: usize,
    /// What has no number yet.
    queue: Queue,
    window: Window,
    /// The number of the last message of the other side.
    received: u64,
    assembly: Assembly,
    /// The size of what hasn't been confirmed.
    unconfirmed: usize,
}

/// Why messages aren't carried any more.
#[derive(Debug, PartialEq, Eq)]
enum Stopped {
    /// Another connection can go on.
    Dropped,
    /// One of the two sides is done, or too much is kept.
    Over,
}

impl<C: Clock> Session<C> {
    /// And the pipe for what uses it.
    fn new(clock: C) -> (Self, Pipe) {
        let (user, theirs) = pipe();
        let session = Self {
            clock,
            user: theirs,
            sent: 0,
            kept: VecDeque::new(),
            kept_size: 0,
            queue: Queue::default(),
            window: Window::default(),
            received: 0,
            assembly: Assembly::default(),
            unconfirmed: 0,
        };
        (session, user)
    }

    fn frame(&mut self, kind: Option<Kind>) -> Message {
        self.unconfirmed = 0;
        Frame { received: self.received, asks: false, kind }.encode_to_vec().into()
    }

    fn message(&mut self, number: u64, Part { bytes, priority, goes_on }: Part) -> Message {
        self.unconfirmed = 0;
        let asks = self.window.sends(number, bytes.len(), self.kept_size, self.clock.now());
        let priority = match priority {
            Priority::Urgent => MessagePriority::Urgent,
            Priority::Normal => MessagePriority::Normal,
            Priority::Bulk => MessagePriority::Bulk,
        };
        let kind = Some(Kind::Message(NumberedMessage { number, envelope: bytes, priority: priority.into(), goes_on }));
        Frame { received: self.received, asks, kind }.encode_to_vec().into()
    }

    /// Sends what is in the queue, as far as the window has room for it. Fails if there is no connection.
    fn send_queued(&mut self, link: &Pipe, is_last: bool) -> Result<(), Stopped> {
        while let Some(part) = self.queue.next(is_last || self.window.has_room(self.kept_size)) {
            self.sent += 1;
            self.kept_size += part.bytes.len();
            self.kept.push_back((self.sent, part.clone()));
            let message = self.message(self.sent, part);
            link.outgoing.try_send(message).map_err(|_| Stopped::Dropped)?;
        }
        Ok(())
    }

    /// The other side has all messages up to `number`.
    fn confirm(&mut self, number: u64) {
        while let Some((_, part)) = self.kept.pop_front_if(|(kept, _)| *kept <= number) {
            self.kept_size -= part.bytes.len();
        }
        self.window.confirm(number, self.clock.now());
    }

    /// Whether the other side, which has all messages up to `received`, can be sent the others.
    fn can_resume(&self, received: u64) -> bool {
        let first_kept = self.kept.front().map_or(self.sent + 1, |(number, _)| *number);
        (first_kept - 1..=self.sent).contains(&received)
    }

    /// Sends what the other side lacks.
    fn resume(&mut self, received: u64, link: &Pipe) {
        self.window = Window::default();
        self.confirm(received);
        for (number, part) in self.kept.clone() {
            let message = self.message(number, part);
            drop(link.outgoing.try_send(message));
        }
    }

    /// Waits for `future`, and keeps what this side says meanwhile. `None` if the session is over.
    async fn meanwhile<T>(&mut self, future: impl Future<Output = T>) -> Option<T> {
        let mut future = Box::pin(future);
        loop {
            let said = self.user.incoming.clone();
            match select(&mut future, Box::pin(said.recv())).await {
                Either::Left((done, _)) => return Some(done),
                Either::Right((said, _)) => self.queue.push(said.ok()?),
            }
            let size = self.kept_size + self.queue.size;
            if size > KEPT_SIZE {
                log::error!("a session without a connection has {size} bytes to send, so it ends");
                return None;
            }
        }
    }

    /// Passes messages on until the connection drops. This may be dropped between two of them.
    async fn carry(&mut self, link: &Pipe) -> Stopped {
        let clock = self.clock.clone();
        let mut timer = clock.wait(SIGN_OF_LIFE).fuse();
        let (mut last_heard, mut lost_after, mut last_wall) = (clock.now(), LOST_AFTER, clock.wall());
        let mut last_tick = last_heard;
        let (incoming, said) = (link.incoming.clone(), self.user.incoming.clone());
        loop {
            if let Err(stopped) = self.send_queued(link, false) {
                return stopped;
            }
            futures::select_biased! {
                frame = incoming.recv().fuse() => {
                    let Ok(frame) = frame else { return Stopped::Dropped };
                    (last_heard, lost_after) = (clock.now(), LOST_AFTER);
                    match self.take(&frame, link) {
                        Ok(()) => {}
                        Err(stopped) => return stopped,
                    }
                }
                message = said.recv().fuse() => {
                    let Ok(message) = message else {
                        drop(self.send_queued(link, true));
                        let ended = self.frame(Some(Kind::Ended(SessionEnded {})));
                        drop(link.outgoing.try_send(ended));
                        return Stopped::Over;
                    };
                    self.queue.push(message);
                    // All that is there, as an urgent one may be last.
                    while let Ok(message) = said.try_recv() {
                        self.queue.push(message);
                    }
                }
                () = timer => {
                    let (now, wall) = (clock.now(), clock.wall());
                    if now.duration_since(last_heard) >= lost_after {
                        return Stopped::Dropped;
                    }
                    // A computer's clock goes on while it sleeps, the time for waiting doesn't.
                    let slept = wall.duration_since(last_wall).is_ok_and(|passed| passed > now.duration_since(last_tick) + SIGN_OF_LIFE);
                    if slept {
                        (last_heard, lost_after) = (now, LOST_AFTER_ASKING);
                    }
                    (last_tick, last_wall) = (now, wall);
                    let sign = Frame { received: self.received, asks: slept, kind: None };
                    self.unconfirmed = 0;
                    if link.outgoing.try_send(sign.encode_to_vec().into()).is_err() {
                        return Stopped::Dropped;
                    }
                    timer = clock.wait(SIGN_OF_LIFE).fuse();
                }
            }
        }
    }

    fn take(&mut self, frame: &Message, link: &Pipe) -> Result<(), Stopped> {
        let frame = Frame::decode(frame.bytes.clone()).map_err(|error| {
            log::error!("a frame can't be read: {error}");
            Stopped::Dropped
        })?;
        self.confirm(frame.received);
        match frame.kind {
            Some(Kind::Message(NumberedMessage { number, envelope, priority, goes_on })) => {
                // One that was sent again although it had arrived.
                if number <= self.received {
                    return Ok(());
                }
                if number > self.received + 1 {
                    log::error!("message {number} arrived after {}", self.received);
                    return Err(Stopped::Dropped);
                }
                self.received = number;
                self.unconfirmed += envelope.len();
                let priority = match MessagePriority::try_from(priority) {
                    Ok(MessagePriority::Urgent) => Priority::Urgent,
                    Ok(MessagePriority::Bulk) => Priority::Bulk,
                    Ok(MessagePriority::Normal) | Err(_) => Priority::Normal,
                };
                let message = self.assembly.add(Part { bytes: envelope, priority, goes_on }).map_err(|size| {
                    log::error!("a message of {size} bytes");
                    Stopped::Over
                })?;
                if let Some(message) = message {
                    // Whoever used the session is gone.
                    self.user.outgoing.try_send(message).map_err(|_| Stopped::Over)?;
                }
            }
            Some(Kind::Ended(_)) => return Err(Stopped::Over),
            // Those that start a connection were read before, and a later version may have more.
            Some(Kind::Open(_) | Kind::Opened(_) | Kind::Unknown(_)) | None => {}
        }
        if frame.asks || self.unconfirmed >= CONFIRMED_SIZE {
            let sign = self.frame(None);
            drop(link.outgoing.try_send(sign));
        }
        Ok(())
    }
}

/// What a worker says about a session that is to be taken up.
enum Opening {
    Opened,
    Unknown,
    Dropped,
}

/// Jolt's side: makes connections with `connect`, which gives `None` if that failed, and has them carry a session. Gives its pipe, and
/// then those of the sessions that follow if the worker doesn't have it any more. The task has to run meanwhile, and ends once nobody uses
/// the last pipe.
pub fn sessions(
    clock: impl Clock,
    connect: impl Fn() -> BoxFuture<'static, Option<Pipe>> + Send + Sync + 'static,
) -> (Pipe, Receiver<Pipe>, impl Future<Output = ()> + Send + 'static) {
    let (mut session, first) = Session::new(clock.clone());
    let (later, pipes) = async_channel::unbounded();
    let task = async move {
        let (mut link, mut tries) = (None, 0);
        loop {
            if !stay_connected(&mut session, &mut link, &mut tries, &connect).await {
                return;
            }
            // What the worker had for the session is gone, so whoever uses it has to begin anew.
            let (next, user) = Session::new(clock.clone());
            session = next;
            if later.try_send(user).is_err() {
                return;
            }
        }
    };
    (first, pipes, task)
}

/// Has connections carry a session, starting with `link`. Tells whether another session is to follow it.
async fn stay_connected<C: Clock>(
    session: &mut Session<C>,
    link: &mut Option<Pipe>,
    tries: &mut usize,
    connect: &impl Fn() -> BoxFuture<'static, Option<Pipe>>,
) -> bool {
    let clock = session.clock.clone();
    let (id, mut is_new) = (new_id(), true);
    loop {
        let now = match link.take() {
            Some(link) => link,
            None => {
                let wait = retry_after(*tries);
                *tries += 1;
                let connecting = async {
                    if !wait.is_zero() {
                        clock.wait(wait).await;
                    }
                    connect().await
                };
                match session.meanwhile(connecting).await {
                    Some(Some(link)) => link,
                    Some(None) => continue,
                    None => return !session.user.incoming.is_closed(),
                }
            }
        };
        let open = session.frame(Some(Kind::Open(OpenSession { session: id.clone(), is_new })));
        drop(now.outgoing.try_send(open));
        match session.meanwhile(opened(&now, &clock)).await {
            Some((Opening::Opened, received)) if session.can_resume(received) => {
                (is_new, *tries) = (false, 0);
                session.resume(received, &now);
            }
            Some((Opening::Dropped, _)) => continue,
            Some((Opening::Opened | Opening::Unknown, _)) => {
                log::warn!("the worker doesn't have the session any more");
                *link = Some(now);
                return true;
            }
            None => return !session.user.incoming.is_closed(),
        }
        match session.carry(&now).await {
            Stopped::Dropped => log::info!("the connection to the worker dropped"),
            // If it isn't this side that is done, the worker is, such as with a message that it can't read. The next one may do the same,
            // so Jolt waits before it asks.
            Stopped::Over => {
                *tries = 1;
                return !session.user.incoming.is_closed();
            }
        }
    }
}

/// The answer of the worker, and the number of the last message that it has.
async fn opened(link: &Pipe, clock: &impl Clock) -> (Opening, u64) {
    let answer = async {
        while let Ok(frame) = link.incoming.recv().await {
            match Frame::decode(frame.bytes) {
                Ok(Frame { kind: Some(Kind::Opened(_)), received, .. }) => return (Opening::Opened, received),
                Ok(Frame { kind: Some(Kind::Unknown(_)), .. }) => return (Opening::Unknown, 0),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        (Opening::Dropped, 0)
    };
    match select(Box::pin(answer), clock.wait(LOST_AFTER)).await {
        Either::Left((answer, _)) => answer,
        Either::Right(_) => (Opening::Dropped, 0),
    }
}

/// The worker's side: the sessions of all the Jolts that are connected, or were a short time ago.
pub struct Sessions<C> {
    clock: C,
    /// Runs a task in the background.
    spawn: Box<dyn Fn(BoxFuture<'static, ()>) + Send + Sync>,
    /// Answers what comes through the pipe of a session until that is over.
    serve: Box<dyn Fn(Pipe) -> BoxFuture<'static, ()> + Send + Sync>,
    open: Mutex<HashMap<SessionId, Sender<Link>>>,
    /// When the last one ended, or the first could begin.
    last_end: Mutex<Instant>,
}

/// A connection that takes a session up, and the number of the last message that Jolt has.
struct Link {
    pipe: Pipe,
    received: u64,
}

impl<C: Clock> Sessions<C> {
    pub fn new(
        clock: C,
        spawn: impl Fn(BoxFuture<'static, ()>) + Send + Sync + 'static,
        serve: impl Fn(Pipe) -> BoxFuture<'static, ()> + Send + Sync + 'static,
    ) -> Arc<Self> {
        let last_end = Mutex::new(clock.now());
        Arc::new(Self { clock, spawn: Box::new(spawn), serve: Box::new(serve), open: Mutex::default(), last_end })
    }

    /// Has a connection carry the session that it asks for.
    pub async fn accept(self: Arc<Self>, link: Pipe) {
        while let Ok(frame) = link.incoming.recv().await {
            let (id, is_new, received) = match Frame::decode(frame.bytes) {
                Ok(Frame { kind: Some(Kind::Open(open)), received, .. }) => (open.session, open.is_new, received),
                Ok(_) => continue,
                Err(error) => return log::error!("a frame can't be read: {error}"),
            };
            match self.session(&id, is_new) {
                // If the session ends just now, the connection does too, and Jolt asks again.
                Some(links) => return drop(links.try_send(Link { pipe: link, received })),
                None => {
                    let unknown = Frame { kind: Some(Kind::Unknown(SessionUnknown {})), ..Frame::default() };
                    drop(link.outgoing.try_send(unknown.encode_to_vec().into()));
                }
            }
        }
    }

    /// Whether there has been no session for that long.
    pub fn are_none_since(&self, duration: Duration) -> bool {
        let last_end = *self.last_end.lock().unwrap_or_else(|e| e.into_inner());
        self.lock().is_empty() && self.clock.now().duration_since(last_end) >= duration
    }

    /// Ends all sessions, as if their time were up.
    pub fn end_all(&self) {
        self.lock().clear();
    }

    /// Where the connections of a session go. Makes it if it is new.
    fn session(self: &Arc<Self>, id: &SessionId, is_new: bool) -> Option<Sender<Link>> {
        let mut open = self.lock();
        if let Some(links) = open.get(id) {
            return Some(links.clone());
        }
        if !is_new {
            return None;
        }
        let (links, arriving) = async_channel::unbounded();
        open.insert(id.clone(), links.clone());
        drop(open);
        let (session, user) = Session::new(self.clock.clone());
        (self.spawn)((self.serve)(user));
        let (this, id) = (self.clone(), id.clone());
        (self.spawn)(Box::pin(async move {
            keep_up(session, &arriving).await;
            *this.last_end.lock().unwrap_or_else(|e| e.into_inner()) = this.clock.now();
            this.lock().remove(&id);
        }));
        Some(links)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Sender<Link>>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Has the connections that arrive carry a session, until it is over.
async fn keep_up<C: Clock>(mut session: Session<C>, arriving: &Receiver<Link>) {
    let clock = session.clock.clone();
    let mut next: Option<Link> = None;
    loop {
        let link = match next.take() {
            Some(link) => link,
            None => {
                let waiting = select(Box::pin(arriving.recv()), clock.wait(KEPT_FOR));
                match session.meanwhile(waiting).await {
                    Some(Either::Left((Ok(link), _))) => link,
                    _ => return,
                }
            }
        };
        if !session.can_resume(link.received) {
            log::error!("a session can't go on after message {}", link.received);
            return;
        }
        let opened = session.frame(Some(Kind::Opened(SessionOpened {})));
        drop(link.pipe.outgoing.try_send(opened));
        session.resume(link.received, &link.pipe);
        // Jolt may notice first that a connection dropped, and make another one.
        match select(Box::pin(session.carry(&link.pipe)), Box::pin(arriving.recv())).await {
            Either::Left((Stopped::Dropped, _)) => {}
            Either::Left((Stopped::Over, _)) | Either::Right((Err(_), _)) => return,
            Either::Right((Ok(link), _)) => next = Some(link),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::task::Poll;

    use futures::executor::{LocalPool, block_on};
    use futures::task::LocalSpawnExt as _;

    use super::*;
    use crate::{delay, drop_after};

    /// Time that passes on demand.
    #[derive(Clone)]
    struct TestClock(Arc<Mutex<(Instant, SystemTime)>>);

    impl TestClock {
        fn new() -> Self {
            Self(Arc::new(Mutex::new((Instant::now(), SystemTime::now()))))
        }

        fn pass(&self, duration: Duration) {
            let mut now = self.0.lock().unwrap();
            *now = (now.0 + duration, now.1 + duration);
        }

        fn sleep(&self, duration: Duration) {
            self.0.lock().unwrap().1 += duration;
        }
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            self.0.lock().unwrap().0
        }

        fn wall(&self) -> SystemTime {
            self.0.lock().unwrap().1
        }

        fn wait(&self, duration: Duration) -> BoxFuture<'static, ()> {
            let (clock, until) = (self.clone(), self.now() + duration);
            // Is asked again each time that a test runs what can run.
            futures::future::poll_fn(move |_| if clock.now() >= until { Poll::Ready(()) } else { Poll::Pending }).boxed()
        }
    }

    fn frame(message: &Message) -> Frame {
        Frame::decode(message.bytes.clone()).unwrap()
    }

    fn all(incoming: &Receiver<Message>) -> Vec<Message> {
        std::iter::from_fn(|| incoming.try_recv().ok()).collect()
    }

    fn numbers(messages: &[Message]) -> Vec<u64> {
        messages
            .iter()
            .filter_map(|message| match frame(message).kind {
                Some(Kind::Message(message)) => Some(message.number),
                _ => None,
            })
            .collect()
    }

    /// Polls a task, also if nothing woke it.
    fn run(task: &mut (impl Future<Output = ()> + Unpin)) -> bool {
        (0..50).any(|_| task.now_or_never().is_some())
    }

    /// Jolt's side, whose connections the test has the other end of.
    struct Jolt {
        clock: TestClock,
        pipe: Pipe,
        later: Receiver<Pipe>,
        task: BoxFuture<'static, ()>,
        /// The other ends of the connections that were made.
        links: Receiver<Pipe>,
    }

    impl Jolt {
        fn new() -> Self {
            let clock = TestClock::new();
            let (made, links) = async_channel::unbounded();
            let connect = move || {
                let (here, there) = pipe();
                made.try_send(there).unwrap();
                futures::future::ready(Some(here)).boxed()
            };
            let (pipe, later, task) = sessions(clock.clone(), connect);
            Self { clock, pipe, later, task: task.boxed(), links }
        }

        fn say(&self, text: &'static str) {
            self.pipe.outgoing.try_send(text.into()).unwrap();
        }

        fn link(&mut self) -> Pipe {
            run(&mut self.task);
            self.links.try_recv().expect("a connection")
        }
    }

    fn answer(link: &Pipe, received: u64, kind: Option<Kind>) {
        link.outgoing.try_send(Frame { received, asks: false, kind }.encode_to_vec().into()).unwrap();
    }

    fn opened_with(link: &Pipe, received: u64) {
        answer(link, received, Some(Kind::Opened(SessionOpened {})));
    }

    fn open(message: &Message) -> OpenSession {
        let Some(Kind::Open(open)) = frame(message).kind else { panic!("another frame") };
        open
    }

    #[test]
    fn nothing_is_sent_before_the_worker_has_the_session_nor_twice_after() {
        let mut jolt = Jolt::new();
        jolt.say("one");
        let link = jolt.link();
        let sent = all(&link.incoming);
        assert_eq!((sent.len(), open(&sent[0]).is_new), (1, true));
        // The connection drops before it is known whether the worker has the session.
        drop(link);
        run(&mut jolt.task);
        jolt.clock.pass(Duration::from_secs(5));
        let link = jolt.link();
        let again = all(&link.incoming);
        assert_eq!(open(&again[0]), open(&sent[0]));
        opened_with(&link, 0);
        run(&mut jolt.task);
        jolt.say("two");
        jolt.say("three");
        run(&mut jolt.task);
        assert_eq!(numbers(&all(&link.incoming)), [1, 2, 3]);

        // The first two arrived.
        drop(link);
        let link = jolt.link();
        let opened = open(&all(&link.incoming)[0]);
        assert_eq!((opened.session, opened.is_new), (open(&sent[0]).session, false));
        opened_with(&link, 2);
        run(&mut jolt.task);
        assert_eq!(numbers(&all(&link.incoming)), [3]);
        assert!(jolt.later.is_empty());
    }

    #[test]
    fn a_message_that_arrives_twice_is_passed_on_once() {
        let mut jolt = Jolt::new();
        let link = jolt.link();
        opened_with(&link, 0);
        let message =
            |number, text: &'static str| Some(Kind::Message(NumberedMessage { number, envelope: text.into(), ..Default::default() }));
        answer(&link, 0, message(1, "one"));
        answer(&link, 0, message(1, "one"));
        answer(&link, 0, message(2, "two"));
        run(&mut jolt.task);
        assert_eq!(all(&jolt.pipe.incoming), ["one", "two"]);
        // One is missing, so the connection isn't used any more.
        answer(&link, 0, message(4, "four"));
        let next = jolt.link();
        assert!(link.outgoing.is_closed() && all(&jolt.pipe.incoming).is_empty());
        assert_eq!(frame(&all(&next.incoming)[0]).received, 2);
    }

    #[test]
    fn silence_ends_a_connection_and_sleep_has_it_checked() {
        let mut jolt = Jolt::new();
        let link = jolt.link();
        opened_with(&link, 0);
        run(&mut jolt.task);
        all(&link.incoming);
        let mut pass = |seconds: u64, asleep: u64| {
            jolt.clock.sleep(Duration::from_secs(asleep));
            jolt.clock.pass(Duration::from_secs(seconds));
            run(&mut jolt.task);
        };
        // A sign of life every five seconds, and one from the other side.
        pass(5, 0);
        let signs = all(&link.incoming);
        assert_eq!(signs.iter().map(frame).collect::<Vec<_>>(), [Frame::default()]);
        pass(5, 0);
        answer(&link, 0, None);
        for _ in 0..4 {
            pass(0, 0);
            assert!(!link.outgoing.is_closed());
            pass(5, 0);
        }
        assert!(link.outgoing.is_closed(), "silent for 20 seconds");

        let link = jolt.link();
        opened_with(&link, 0);
        run(&mut jolt.task);
        all(&link.incoming);
        jolt.clock.sleep(Duration::from_secs(600));
        jolt.clock.pass(Duration::from_secs(5));
        run(&mut jolt.task);
        assert_eq!(all(&link.incoming).iter().map(|sign| frame(sign).asks).collect::<Vec<_>>(), [true]);
        jolt.clock.pass(Duration::from_secs(5));
        run(&mut jolt.task);
        assert!(link.outgoing.is_closed(), "no answer after sleep");
    }

    #[test]
    fn jolt_tries_again_later_and_later() {
        let clock = TestClock::new();
        let tries = Rc::new(RefCell::new(Vec::new()));
        let (made, attempts) = async_channel::unbounded();
        let (_pipe, _later, task) = sessions(clock.clone(), move || {
            made.try_send(()).unwrap();
            futures::future::ready(None).boxed()
        });
        let mut task = task.boxed();
        for second in 0..=95 {
            run(&mut task);
            if attempts.try_recv().is_ok() {
                tries.borrow_mut().push(second);
            }
            clock.pass(Duration::from_secs(1));
        }
        assert_eq!(*tries.borrow(), [0, 5, 10, 20, 30, 40, 50, 60, 90]);
    }

    #[test]
    fn another_session_follows_one_that_the_worker_does_not_have() {
        let mut jolt = Jolt::new();
        let link = jolt.link();
        opened_with(&link, 0);
        jolt.say("one");
        run(&mut jolt.task);
        drop(link);
        let link = jolt.link();
        let first = open(&all(&link.incoming)[0]);
        answer(&link, 0, Some(Kind::Unknown(SessionUnknown {})));
        run(&mut jolt.task);
        // Over the same connection.
        let second = open(&all(&link.incoming)[0]);
        assert!(second.is_new && second.session != first.session);
        assert!(jolt.links.is_empty() && jolt.pipe.incoming.is_closed());
        jolt.pipe = jolt.later.try_recv().unwrap();
        opened_with(&link, 0);
        jolt.say("two");
        run(&mut jolt.task);
        assert_eq!(numbers(&all(&link.incoming)), [1]);

        // Nobody uses it any more.
        jolt.pipe = pipe().0;
        assert!(run(&mut jolt.task));
        assert!(matches!(frame(&all(&link.incoming)[0]).kind, Some(Kind::Ended(_))));
    }

    #[test]
    fn what_was_received_is_confirmed() {
        let clock = TestClock::new();
        let (mut session, user) = Session::new(clock);
        let (link, other) = pipe();
        for text in ["one", "two", "three"] {
            user.outgoing.try_send(text.into()).unwrap();
        }
        assert!(session.carry(&link).now_or_never().is_none());
        assert_eq!((session.kept.len(), session.kept_size), (3, 11));
        answer(&other, 2, None);
        assert!(session.carry(&link).now_or_never().is_none());
        assert_eq!((session.kept.len(), session.kept_size), (1, 5));
        assert_eq!([1, 2, 3, 4].map(|received| session.can_resume(received)), [false, true, true, false]);
        // Much is confirmed at once.
        all(&other.incoming);
        let envelope = vec![0; CONFIRMED_SIZE].into();
        answer(&other, 2, Some(Kind::Message(NumberedMessage { number: 1, envelope, ..Default::default() })));
        assert!(session.carry(&link).now_or_never().is_none());
        assert_eq!(all(&other.incoming).iter().map(|sign| frame(sign).received).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn a_session_without_a_connection_keeps_so_much() {
        let (mut session, user) = Session::new(TestClock::new());
        let half = Message::from(vec![0; KEPT_SIZE / 2]);
        for _ in 0..2 {
            user.outgoing.try_send(half.clone()).unwrap();
        }
        assert!(session.meanwhile(futures::future::pending::<()>()).now_or_never().is_none());
        user.outgoing.try_send(half).unwrap();
        assert_eq!(session.meanwhile(futures::future::pending::<()>()).now_or_never(), Some(None));
    }

    /// Both sides, over connections that drop after few messages.
    #[test]
    fn all_arrives_once_and_in_order_however_often_the_connection_drops() {
        for seed in 1..=200_usize {
            let mut pool = LocalPool::new();
            let spawner = pool.spawner();
            let clock = TestClock::new();
            // The worker's sessions say each message again.
            let (tasks, new_tasks) = async_channel::unbounded::<BoxFuture<'static, ()>>();
            let ended = Arc::new(Mutex::new(0));
            let ends = ended.clone();
            let echo = move |pipe: Pipe| {
                let ends = ends.clone();
                async move {
                    while let Ok(message) = pipe.incoming.recv().await {
                        drop(pipe.outgoing.try_send(message));
                    }
                    *ends.lock().unwrap() += 1;
                }
                .boxed()
            };
            let links = tasks.clone();
            let worker = Sessions::new(clock.clone(), move |task| drop(tasks.try_send(task)), echo);
            let made = Arc::new(Mutex::new(0_usize));
            let count = made.clone();
            let connect = move || {
                let mut made = count.lock().unwrap();
                *made += 1;
                let (here, there) = pipe();
                let polls = move || {
                    let mut left = seed % 4;
                    futures::future::poll_fn(move |cx| {
                        cx.waker().wake_by_ref();
                        if left == 0 {
                            Poll::Ready(())
                        } else {
                            left -= 1;
                            Poll::Pending
                        }
                    })
                };
                let (slow, carries) = delay(here, polls);
                // At least the session is opened, or Jolt would wait before it tries again.
                let (drops, dropping) = drop_after(slow, 2 + (seed * 31 + *made * 17) % 9);
                links.try_send(carries.boxed()).unwrap();
                links.try_send(dropping.boxed()).unwrap();
                links.try_send(worker.clone().accept(there).boxed()).unwrap();
                futures::future::ready(Some(drops)).boxed()
            };
            let (jolt, later, task) = sessions(clock, connect);
            spawner.spawn_local(task).unwrap();
            let run_new = spawner.clone();
            spawner
                .spawn_local(async move {
                    while let Ok(task) = new_tasks.recv().await {
                        run_new.spawn_local(task).unwrap();
                    }
                })
                .unwrap();
            let messages: Vec<Message> = (0..60_u8).map(|number| vec![number; if number % 10 == 0 { 50_000 } else { 1 }].into()).collect();
            let heard = pool.run_until(async {
                let mut heard = Vec::new();
                for some in messages.chunks(7) {
                    some.iter().for_each(|message| jolt.outgoing.try_send(message.clone()).unwrap());
                    while heard.len() % 7 != 0 || heard.is_empty() || heard.len() < some[0][0] as usize + some.len() {
                        heard.push(jolt.incoming.recv().await.unwrap());
                        if heard.len() == messages.len() {
                            break;
                        }
                    }
                }
                heard
            });
            assert_eq!(heard, messages, "{seed}");
            assert!(*made.lock().unwrap() > 5 && later.is_empty(), "{seed}");
            assert_eq!(*ended.lock().unwrap(), 0);
        }
    }

    #[test]
    fn a_worker_keeps_a_session_for_a_while() {
        let clock = TestClock::new();
        let served = Arc::new(Mutex::new(Vec::new()));
        let tasks = Arc::new(Mutex::new(Vec::<BoxFuture<'static, ()>>::new()));
        let (spawned, pipes) = (tasks.clone(), served.clone());
        let serve = move |pipe| {
            pipes.lock().unwrap().push(pipe);
            futures::future::ready(()).boxed()
        };
        let worker = Sessions::new(clock.clone(), move |task| spawned.lock().unwrap().push(task), serve);
        let run_all = || {
            for _ in 0..3 {
                let mut now = std::mem::take(&mut *tasks.lock().unwrap());
                now.retain_mut(|task| task.now_or_never().is_none());
                tasks.lock().unwrap().extend(now);
            }
        };
        let connect = |is_new, received| {
            let (here, there) = pipe();
            answer(&here, received, Some(Kind::Open(OpenSession { session: b"one".to_vec(), is_new })));
            tasks.lock().unwrap().push(worker.clone().accept(there).boxed());
            run_all();
            here
        };
        let kinds = |link: &Pipe| all(&link.incoming).iter().map(|message| frame(message).kind.unwrap()).collect::<Vec<_>>();
        assert_eq!(kinds(&connect(false, 0)), [Kind::Unknown(SessionUnknown {})]);
        let first = connect(true, 0);
        served.lock().unwrap()[0].outgoing.try_send("one".into()).unwrap();
        run_all();
        let one = Kind::Message(NumberedMessage { number: 1, envelope: "one".into(), ..Default::default() });
        assert_eq!(kinds(&first), [Kind::Opened(SessionOpened {}), one.clone()]);
        // Another connection takes it up before the worker has noticed that the first one dropped.
        let second = connect(false, 0);
        assert!(first.outgoing.is_closed());
        assert_eq!(kinds(&second), [Kind::Opened(SessionOpened {}), one]);
        drop(second);
        run_all();
        clock.pass(KEPT_FOR - Duration::from_secs(1));
        let third = connect(false, 1);
        assert_eq!(kinds(&third), [Kind::Opened(SessionOpened {})]);
        drop(third);
        run_all();
        clock.pass(KEPT_FOR);
        run_all();
        assert_eq!(kinds(&connect(false, 1)), [Kind::Unknown(SessionUnknown {})]);
        assert!(served.lock().unwrap()[0].incoming.is_closed());
        assert_eq!(served.lock().unwrap().len(), 1);
        block_on(async {});
    }
}
