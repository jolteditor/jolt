//! Time for programs without an executor that has timers: a thread that wakes what waits.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::BoxFuture;

use crate::session::Clock;

#[derive(Clone)]
pub struct Timers(Arc<Waiting>);

#[derive(Default)]
struct Waiting {
    /// By when they are to be woken, and a number to tell apart those of the same time.
    until: Mutex<(u64, BTreeMap<(Instant, u64), oneshot::Sender<()>>)>,
    added: Condvar,
}

impl Timers {
    /// The thread runs from now on.
    pub fn start() -> Self {
        let timers = Self(Arc::default());
        let waiting = timers.0.clone();
        std::thread::spawn(move || waiting.wake_all());
        timers
    }
}

impl Waiting {
    fn wake_all(&self) {
        let mut until = self.until.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let now = Instant::now();
            until = match until.1.first_key_value().map(|((time, _), _)| *time) {
                Some(time) if time <= now => {
                    let woken = until.1.pop_first();
                    drop(until);
                    // Nobody may wait any more.
                    _ = woken.map(|(_, wake)| wake.send(()));
                    self.until.lock().unwrap_or_else(PoisonError::into_inner)
                }
                Some(time) => self.added.wait_timeout(until, time - now).unwrap_or_else(PoisonError::into_inner).0,
                None => self.added.wait(until).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

impl Clock for Timers {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let (wake, woken) = oneshot::channel();
        let mut until = self.0.until.lock().unwrap_or_else(PoisonError::into_inner);
        until.0 += 1;
        let key = (Instant::now() + duration, until.0);
        until.1.insert(key, wake);
        drop(until);
        self.0.added.notify_one();
        woken.map(|_| ()).boxed()
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;

    #[test]
    fn those_that_wait_are_woken_in_time() {
        let (timers, start) = (Timers::start(), Instant::now());
        let waits = [60, 20, 40].map(|milliseconds| timers.wait(Duration::from_millis(milliseconds)).map(move |()| milliseconds));
        drop(timers.wait(Duration::from_millis(10)));
        let mut woken = Vec::new();
        block_on(async {
            let mut waits = futures::stream::FuturesUnordered::from_iter(waits);
            while let Some(milliseconds) = futures::StreamExt::next(&mut waits).await {
                assert!(start.elapsed() >= Duration::from_millis(milliseconds));
                woken.push(milliseconds);
            }
        });
        assert_eq!(woken, [20, 40, 60]);
    }
}
