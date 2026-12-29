// Copyright 2000-2021 JetBrains s.r.o. Use of this source code is governed by the Apache 2.0 license that can be found in the LICENSE file.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/util/animation/Easing.java
// - platform/platform-api/src/com/intellij/util/animation/CubicBezierEasing.java

//! How an animation goes from its start to its end.

/// The curve from (0, 0) to (1, 1) with two control points.
#[derive(Clone, Copy, Debug)]
pub struct Easing {
    first: (f32, f32),
    second: (f32, f32),
}

/// An animation's, unless it is given another.
pub const EASE: Easing = Easing { first: (0.25, 0.1), second: (0.25, 1.) };
pub const EASE_IN_OUT: Easing = Easing { first: (0.42, 0.), second: (0.58, 1.) };
pub const EASE_OUT: Easing = Easing { first: (0., 0.), second: (0.58, 1.) };

impl Easing {
    /// How far the animation is when `x` of its time has passed.
    pub fn calc(self, x: f32) -> f32 {
        let curve = |t: f32, first: f32, second: f32| 3. * (1. - t) * (1. - t) * t * first + 3. * (1. - t) * t * t * second + t * t * t;
        let (mut low, mut high) = (0., 1.);
        for _ in 0..20 {
            let middle = (low + high) / 2.;
            if curve(middle, self.first.0, self.second.0) < x { low = middle } else { high = middle }
        }
        curve((low + high) / 2., self.first.1, self.second.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_starts_and_ends_in_time() {
        for easing in [EASE, EASE_IN_OUT, EASE_OUT] {
            assert!(easing.calc(0.).abs() < 0.001);
            assert!((easing.calc(1.) - 1.).abs() < 0.001);
        }
        assert!(EASE_OUT.calc(0.5) > 0.5 && (EASE_IN_OUT.calc(0.5) - 0.5).abs() < 0.001);
        // `cubic-bezier(.25, .1, .25, 1)` half way through.
        assert!((EASE.calc(0.5) - 0.8024).abs() < 0.001);
    }
}
