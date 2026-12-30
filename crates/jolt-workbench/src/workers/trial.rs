//! To try what slow connections do, and those that drop.

use std::sync::{Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use futures::future::BoxFuture;
use gpui::BackgroundExecutor;
use jolt_protocol::Pipe;

/// What is done to the connections to a worker.
pub(super) struct Trial {
    executor: BackgroundExecutor,
    /// How long a message takes in either direction (`JOLT_WORKER_DELAY`), in milliseconds.
    delay: Option<u64>,
    /// After how many messages a connection drops at the latest (`JOLT_WORKER_DROPS`).
    drops: Option<u64>,
    state: Mutex<State>,
}

struct State {
    /// The last of the numbers that look random.
    number: u64,
    /// Ends the connection.
    drop_now: Option<Box<dyn Fn() + Send>>,
}

fn setting(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok().filter(|number| *number > 0)
}

impl Trial {
    pub fn new(executor: BackgroundExecutor) -> Self {
        #[cfg_attr(not(test), allow(unused_mut))]
        let (mut delay, mut drops) = (setting("JOLT_WORKER_DELAY"), setting("JOLT_WORKER_DROPS"));
        #[cfg(test)]
        {
            delay = Some(TEST_DELAY.get()).filter(|turns| *turns > 0).or(delay);
            drops = Some(TEST_DROPS.get()).filter(|messages| *messages > 0).or(drops);
        }
        Self { executor, delay, drops, state: Mutex::new(State { number: 1, drop_now: None }) }
    }

    /// The connection as it is to be.
    pub fn impair(&self, mut pipe: Pipe) -> Pipe {
        if let Some(milliseconds) = self.delay {
            let (slow, task) = jolt_protocol::delay(pipe, waiting(milliseconds, self.executor.clone()));
            self.executor.spawn(task).detach();
            pipe = slow;
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(most) = self.drops {
            // Xorshift, the same each time.
            for shift in [13, -7, 17_i32] {
                state.number ^= if shift > 0 { state.number << shift } else { state.number >> -shift };
            }
            // Two open the session. Without them, Jolt would wait before it tries again.
            let messages = 3 + state.number % most;
            let (dropping, task) = jolt_protocol::drop_after(pipe, messages as usize);
            self.executor.spawn(task).detach();
            pipe = dropping;
        }
        let (outgoing, incoming) = (pipe.outgoing.clone(), pipe.incoming.clone());
        state.drop_now = Some(Box::new(move || _ = (outgoing.close(), incoming.close())));
        pipe
    }

    pub fn drop_now(&self) {
        if let Some(drop_now) = &self.state.lock().unwrap_or_else(PoisonError::into_inner).drop_now {
            drop_now();
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_DELAY: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static TEST_DROPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Has the workers that this thread's tests start from now on answer after so many turns ([`waiting`]). `in_time` waits for up to
/// a thousand.
#[cfg(test)]
pub(crate) fn delay_in_test(turns: u64) {
    TEST_DELAY.set(turns);
}

/// Has the connections to the workers that this thread's tests start from now on drop after at most so many messages.
#[cfg(test)]
pub(crate) fn drop_in_test(messages: u64) {
    TEST_DROPS.set(messages);
}

/// Waits as long as a message takes. Tests, whose clock stands still, let all else that is ready run as many times instead.
fn waiting(milliseconds: u64, executor: BackgroundExecutor) -> impl Fn() -> BoxFuture<'static, ()> {
    move || -> BoxFuture<'static, ()> {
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
