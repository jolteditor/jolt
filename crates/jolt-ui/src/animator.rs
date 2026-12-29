// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/util/ui/Animator.kt.

//! Frame selection for a single forward cycle of Swing's Animator.

use std::time::Duration;

pub struct Animator {
    frames: usize,
    cycle_ms: u64,
}

impl Animator {
    pub const fn new(frames: usize, cycle_ms: u64) -> Self {
        assert!(frames > 0 && cycle_ms > 0);
        Self { frames, cycle_ms }
    }

    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Animator.resume delays by an integer number of microseconds between ticks.
    pub fn interval(&self) -> Duration {
        Duration::from_micros(self.cycle_ms * 1000 / self.frames as u64)
    }

    /// Animator.onTick paints frame zero immediately, then selects by elapsed
    /// milliseconds. A late tick can skip frames or end the cycle without painting.
    pub fn frame(&self, elapsed: Duration) -> Option<usize> {
        let ms = elapsed.as_millis();
        if ms >= self.cycle_ms as u128 {
            return None;
        }
        Some((ms * self.frames as u128 / self.cycle_ms as u128) as usize)
    }

    /// The frame of one that begins anew after each cycle (`isRepeatable`).
    pub fn repeated_frame(&self, elapsed: Duration) -> usize {
        let ms = elapsed.as_millis() % self.cycle_ms as u128;
        (ms * self.frames as u128 / self.cycle_ms as u128) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_tick_skips_missed_frames_and_ends_on_time() {
        let animator = Animator::new(14, 700);
        assert_eq!(animator.interval(), Duration::from_millis(50));
        let frames = [0, 49, 50, 167, 699, 700, 900].map(|ms| animator.frame(Duration::from_millis(ms)));
        assert_eq!(frames, [Some(0), Some(0), Some(1), Some(3), Some(13), None, None]);
        assert_eq!([699, 700, 750, 1450].map(|ms| animator.repeated_frame(Duration::from_millis(ms))), [13, 0, 1, 1]);
    }
}
