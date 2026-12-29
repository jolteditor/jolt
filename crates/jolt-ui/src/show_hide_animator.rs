// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/util/animation/ShowHideAnimator.kt.

//! How much shows of something that fades in and out.

use std::time::{Duration, Instant};

/// How long it takes, and waits before that when nothing or all of it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeTimes {
    pub showing_delay: Duration,
    pub showing: Duration,
    pub hiding_delay: Duration,
    pub hiding: Duration,
}

impl FadeTimes {
    /// `ide.animation.showing.*` and `ide.animation.hiding.*`.
    pub const USUAL: Self = Self {
        showing_delay: Duration::ZERO,
        showing: Duration::from_millis(130),
        hiding_delay: Duration::from_millis(140),
        hiding: Duration::from_millis(150),
    };
}

/// `ShowHideAnimator`. One turned back half way takes as much less time.
#[derive(Clone, Copy, Debug)]
pub struct ShowHideAnimator {
    pub times: FadeTimes,
    shown: bool,
    /// How much of it showed when that changed, and when it did.
    from: f32,
    since: Option<Instant>,
}

impl Default for ShowHideAnimator {
    fn default() -> Self {
        Self::new(FadeTimes::USUAL)
    }
}

impl ShowHideAnimator {
    /// Of something hidden.
    pub fn new(times: FadeTimes) -> Self {
        Self { times, shown: false, from: 0., since: None }
    }

    /// Whether it shows or is about to.
    pub fn shown(&self) -> bool {
        self.shown
    }

    /// `setVisible`; whether that is news.
    pub fn set(&mut self, shown: bool, now: Instant) -> bool {
        if self.shown == shown {
            return false;
        }
        *self = Self { from: self.value(now), shown, since: Some(now), times: self.times };
        true
    }

    /// `setVisibleImmediately`.
    pub fn set_immediately(&mut self, shown: bool) {
        (self.shown, self.since) = (shown, None);
    }

    /// How much of it shows, from 0 to 1.
    pub fn value(&self, now: Instant) -> f32 {
        let to = f32::from(u8::from(self.shown));
        let Some(since) = self.since else { return to };
        let (delay, duration) = self.spans();
        let done = now.saturating_duration_since(since).saturating_sub(delay).as_secs_f32();
        if done >= duration.as_secs_f32() { to } else { self.from + (to - self.from) * done / duration.as_secs_f32() }
    }

    /// How long it still changes.
    pub fn remaining(&self, now: Instant) -> Duration {
        let Some(since) = self.since else { return Duration::ZERO };
        let (delay, duration) = self.spans();
        (delay + duration).saturating_sub(now.saturating_duration_since(since))
    }

    /// The wait and the time it takes from where it started.
    fn spans(&self) -> (Duration, Duration) {
        let times = self.times;
        match self.shown {
            true if self.from <= 0. => (times.showing_delay, times.showing),
            true => (Duration::ZERO, times.showing.mul_f32(1. - self.from)),
            false if self.from >= 1. => (times.hiding_delay, times.hiding),
            false => (Duration::ZERO, times.hiding.mul_f32(self.from)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut fade = ShowHideAnimator::default();
        assert!(fade.set(true, start) && !fade.set(true, start));
        assert_eq!((fade.value(start), fade.value(at(65)), fade.value(at(130))), (0., 0.5, 1.));
        assert_eq!((fade.remaining(at(30)), fade.remaining(at(500))), (Duration::from_millis(100), Duration::ZERO));
        // Hidden whole after a delay, or at once from half way.
        fade.set(false, at(200));
        assert_eq!((fade.value(at(340)), fade.value(at(415)), fade.value(at(490))), (1., 0.5, 0.));
        fade.set(true, at(415));
        assert_eq!(fade.value(at(480)), 1.);
        fade.set_immediately(false);
        assert_eq!((fade.value(at(480)), fade.shown()), (0., false));
    }
}
