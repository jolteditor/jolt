// Copyright 2000-2020 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/scroll/LatchingScroll.java.

//! Keeps a swipe to one direction in a pane that scrolls both ways, so that a slanted one doesn't drift.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui::{Axis, Pixels, Point, point, px};

/// `idea.latching.scrolling.time`: how long a movement counts.
const EXPIRE_AFTER: Duration = Duration::from_millis(200);

/// What a pane was scrolled by lately. At `idea.latching.scrolling.angle`'s 45 degrees the direction
/// in which it was scrolled further is the only one that moves.
#[derive(Clone, Debug, Default)]
pub struct LatchingScroll {
    events: VecDeque<(Instant, Axis, f32)>,
}

impl LatchingScroll {
    /// What of a swipe's `delta` moves a pane that scrolls the ways `scrolls` says. A way in which it doesn't
    /// isn't counted (`JBMouseWheelListener` asks for a visible bar), and keeps its part for a pane around it.
    pub fn keep(&mut self, delta: Point<Pixels>, scrolls: Point<bool>, now: Instant) -> Point<Pixels> {
        // The two directions come one after the other, as events of their own.
        let mut keep = |axis, by: Pixels, scrolls: bool| {
            if by == px(0.) || !scrolls || !self.should_be_ignored(axis, f32::from(by).abs(), now) { by } else { px(0.) }
        };
        let y = keep(Axis::Vertical, delta.y, scrolls.y);
        point(keep(Axis::Horizontal, delta.x, scrolls.x), y)
    }

    fn should_be_ignored(&mut self, axis: Axis, by: f32, now: Instant) -> bool {
        self.events.push_back((now, axis, by));
        self.events.retain(|(when, ..)| now.duration_since(*when) <= EXPIRE_AFTER);
        let sum = |of: Axis| self.events.iter().filter(|(_, axis, _)| *axis == of).map(|(.., by)| by).sum::<f32>();
        // Neither way moves on the diagonal itself.
        sum(axis) <= sum(axis.invert())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: Point<bool> = Point { x: true, y: true };

    fn swipe(latch: &mut LatchingScroll, delta: (f32, f32), scrolls: Point<bool>, at: Instant) -> (f32, f32) {
        let kept = latch.keep(point(px(delta.0), px(delta.1)), scrolls, at);
        (kept.x.into(), kept.y.into())
    }

    #[test]
    fn a_slanted_swipe_keeps_to_its_longer_way() {
        let (mut latch, start) = (LatchingScroll::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(swipe(&mut latch, (3., -10.), BOTH, at(0)), (0., -10.));
        // One step the other way doesn't turn it.
        assert_eq!(swipe(&mut latch, (8., 2.), BOTH, at(16)), (0., 2.));
        // Further that way than the first does: 3 + 8 + 9 to 10 + 2 + 1.
        assert_eq!(swipe(&mut latch, (9., 1.), BOTH, at(32)), (9., 1.));
        assert_eq!(swipe(&mut latch, (9., 1.), BOTH, at(48)), (9., 0.));
    }

    #[test]
    fn what_was_long_ago_no_longer_counts() {
        let (mut latch, start) = (LatchingScroll::default(), Instant::now());
        assert_eq!(swipe(&mut latch, (0., 100.), BOTH, start), (0., 100.));
        assert_eq!(swipe(&mut latch, (5., 1.), BOTH, start + EXPIRE_AFTER), (0., 1.));
        assert_eq!(swipe(&mut latch, (5., 1.), BOTH, start + EXPIRE_AFTER + Duration::from_millis(1)), (5., 0.));
    }

    /// A pane that only scrolls up and down leaves the rest to the one around it.
    #[test]
    fn a_way_without_a_bar_passes() {
        let mut latch = LatchingScroll::default();
        assert_eq!(swipe(&mut latch, (30., 1.), Point { x: false, y: true }, Instant::now()), (30., 1.));
    }
}
