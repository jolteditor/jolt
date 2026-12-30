//! Waiting for answers that usually come at once, but can take a while, such as those of a project's worker.

use std::cell::Cell;
use std::time::{Duration, Instant};

use gpui::{App, Context, ForegroundExecutor, Task, Window};

/// How long the window may wait for an answer that is part of what it draws next. A worker on this computer takes less than a
/// millisecond for something small. What is far away is shown later.
const IN_TIME: Duration = Duration::from_millis(20);

/// How long answers aren't waited for after a late one.
const AFTER_LATE: Duration = Duration::from_secs(1);

thread_local! {
    /// When an answer came late last.
    static LATE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The answer if it comes in time for what is drawn next, or else what waits for it. After one that didn't, the next ones aren't
/// waited for either for a moment, so that many of them don't add up.
pub fn in_time<T: 'static>(answer: impl Future<Output = T> + 'static, cx: &App) -> Result<T, impl Future<Output = T> + 'static> {
    in_time_on(answer, cx.foreground_executor(), cx.background_executor().is_test())
}

/// [`in_time`] where there is only the executor.
pub fn in_time_on<T: 'static>(
    answer: impl Future<Output = T> + 'static,
    executor: &ForegroundExecutor,
    is_test: bool,
) -> Result<T, impl Future<Output = T> + 'static> {
    let is_late = !is_test && LATE.get().is_some_and(|late| late.elapsed() < AFTER_LATE);
    let answer = executor.block_with_timeout(if is_late { Duration::ZERO } else { IN_TIME }, answer);
    if answer.is_err() && !is_late {
        LATE.set(Some(Instant::now()));
    }
    answer
}

/// Has `this` go on with an answer: at once if that comes in time for what is drawn next. Otherwise this gives what waits for it,
/// which is over if that is dropped.
pub fn then<T: 'static, A: 'static>(
    answer: impl Future<Output = A> + 'static,
    this: &mut T,
    cx: &mut Context<T>,
    go_on: impl FnOnce(&mut T, A, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    let later = match in_time(answer, cx) {
        Ok(answer) => {
            go_on(this, answer, cx);
            return None;
        }
        Err(later) => later,
    };
    Some(cx.spawn(async move |this, cx| {
        let answer = later.await;
        this.update(cx, |this, cx| go_on(this, answer, cx)).ok();
    }))
}

/// The same for what needs its window.
pub fn then_in<T: 'static, A: 'static>(
    answer: impl Future<Output = A> + 'static,
    this: &mut T,
    window: &mut Window,
    cx: &mut Context<T>,
    go_on: impl FnOnce(&mut T, A, &mut Window, &mut Context<T>) + 'static,
) -> Option<Task<()>> {
    let later = match in_time(answer, cx) {
        Ok(answer) => {
            go_on(this, answer, window, cx);
            return None;
        }
        Err(later) => later,
    };
    Some(cx.spawn_in(window, async move |this, cx| {
        let answer = later.await;
        this.update_in(cx, |this, window, cx| go_on(this, answer, window, cx)).ok();
    }))
}

/// For what goes on whatever becomes of `this`.
pub fn detach(waiting: Option<Task<()>>) {
    if let Some(waiting) = waiting {
        waiting.detach();
    }
}
