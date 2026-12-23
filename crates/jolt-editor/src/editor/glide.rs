// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/ScrollingModelImpl.java (AnimatedScrollingRunnable)
// - platform/platform-api/src/com/intellij/util/animation/Easing.java (EASE_OUT)

//! Smooth scrolling: a scroll the editor makes to show a place glides there. What scrolls sets the
//! view's place at once, for what is asked of it before the next frame; that frame then takes the
//! view back to where it was, and it and those after it move it along.

use std::time::Instant;

use super::*;

/// `idea.editor.smooth.scrolling.navigation.duration`.
const DURATION: f32 = 100.;

#[derive(Default)]
pub(super) struct Gliding {
    /// Where the view was when something scrolled it, until the next frame.
    from: Option<Point<Pixels>>,
    /// This scroll is made at once (`disableAnimation`).
    still: bool,
    glide: Option<Glide>,
}

#[derive(Clone, Copy)]
struct Glide {
    from: Point<Pixels>,
    to: Point<Pixels>,
    start: Instant,
    duration: Duration,
    /// Where the last frame left the view: once it is elsewhere, something else scrolled it.
    at: Point<Pixels>,
}

/// `getScrollDuration`: shorter for less than eleven lines, none for one.
fn duration(from: Point<Pixels>, to: Point<Pixels>, line_height: f32) -> Duration {
    let distance = f32::from(to.x - from.x).hypot(f32::from(to.y - from.y)) / line_height;
    Duration::from_millis((((distance - 1.) / 10.).clamp(0., 1.) * DURATION).round() as u64)
}

/// `Easing.EASE_OUT`: the curve from (0, 0) to (1, 1) with the control points (0, 0) and (.58, 1).
fn ease_out(x: f32) -> f32 {
    let curve = |t: f32, second: f32| 3. * (1. - t) * t * t * second + t * t * t;
    let (mut low, mut high) = (0., 1.);
    for _ in 0..20 {
        let middle = (low + high) / 2.;
        if curve(middle, 0.58) < x { low = middle } else { high = middle }
    }
    curve((low + high) / 2., 1.)
}

impl Glide {
    fn place(&self, now: Instant) -> Option<Point<Pixels>> {
        let passed = now.saturating_duration_since(self.start);
        if passed >= self.duration {
            return None;
        }
        let fraction = ease_out(passed.as_secs_f32() / self.duration.as_secs_f32());
        let between = |from: Pixels, to: Pixels| px((f32::from(from) + f32::from(to - from) * fraction + 0.5).trunc());
        Some(point(between(self.from.x, self.to.x), between(self.from.y, self.to.y)))
    }
}

impl Editor {
    /// Something is about to scroll the view: from where a glide under way was going.
    pub(super) fn begin_scroll(&mut self) {
        let from = self.scroll;
        self.finish_glide();
        self.gliding.from.get_or_insert(from);
    }

    /// `finishAnimation`, as a command starts: the view is where it was going.
    pub(super) fn finish_glide(&mut self) {
        if let Some(glide) = self.gliding.glide.take().filter(|glide| glide.at == self.scroll) {
            self.scroll = glide.to;
        }
    }

    /// `disableAnimation`: what scrolls before the next frame does so at once.
    pub(super) fn scroll_at_once(&mut self) {
        self.gliding.still = true;
    }

    /// Where the view is, or is going (`getVisibleAreaOnScrollingFinished`).
    pub(super) fn scroll_target(&self) -> Point<Pixels> {
        self.gliding.glide.filter(|glide| glide.at == self.scroll).map_or(self.scroll, |glide| glide.to)
    }

    /// Whether the view is on its way, or about to be.
    pub fn is_scrolling(&self) -> bool {
        self.gliding.from.is_some() || self.gliding.glide.is_some()
    }

    /// `canAnimateScroll`. A comparison's sides follow each other's place at each change, so they
    /// don't glide yet.
    fn glides(&self, cx: &App) -> bool {
        self.kind == EditorKind::MainEditor && self.painted.get().0.size.height > px(0.) && crate::GeneralSettings::get(cx).smooth_scrolling
    }

    /// Moves the view on for a frame.
    pub(super) fn glide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let still = std::mem::take(&mut self.gliding.still);
        if let Some(from) = self.gliding.from.take()
            && !still
            && self.glides(cx)
        {
            let duration = duration(from, self.scroll, self.metrics(cx).line_height as f32);
            if !duration.is_zero() {
                self.gliding.glide = Some(Glide { from, to: self.scroll, start: Instant::now(), duration, at: from });
                self.scroll = from;
            }
        }
        let Some(mut glide) = self.gliding.glide.take().filter(|glide| glide.at == self.scroll) else { return };
        if let Some(place) = glide.place(Instant::now()) {
            glide.at = place;
            self.scroll = place;
            self.gliding.glide = Some(glide);
        } else {
            self.scroll = glide.to;
            self.clamp_scroll(cx);
        }
        // Also after the last step, for what follows the view.
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn farther_takes_longer_up_to_a_tenth_of_a_second() {
        let millis = |lines: f32| duration(Point::default(), point(px(0.), px(lines * 20.)), 20.).as_millis();
        assert_eq!([1., 2., 6., 11., 500.].map(millis), [0, 10, 50, 100, 100]);
    }

    #[test]
    fn starts_fast_and_ends_slowly() {
        assert!(ease_out(0.).abs() < 1e-4 && (ease_out(1.) - 1.).abs() < 1e-4);
        assert!(ease_out(0.5) > 0.6 && ease_out(0.5) < 0.75);
    }

    #[test]
    fn a_glide_moves_by_whole_pixels_and_ends() {
        let start = Instant::now();
        let glide = Glide {
            from: point(px(0.), px(100.)),
            to: point(px(0.), px(500.)),
            start,
            duration: Duration::from_millis(100),
            at: Point::default(),
        };
        assert_eq!(glide.place(start), Some(point(px(0.), px(100.))));
        let middle = glide.place(start + Duration::from_millis(50)).unwrap();
        assert!(middle.y > px(300.) && f32::from(middle.y).fract() == 0.);
        assert_eq!(glide.place(start + Duration::from_millis(100)), None);
    }
}
