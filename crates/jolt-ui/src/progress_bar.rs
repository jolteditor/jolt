// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaProgressBarUI.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.ProgressBar)

//! A horizontal progress bar (`DarculaProgressBarUI`), as wide as its parent. Without a value, a
//! gradient moves along it.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, Hsla, IntoElement, Pixels, Render, Rgba, Styled as _, Task, Window, canvas, fill, linear_color_stop, linear_gradient,
    point, px, size,
};

use crate::{ActiveTheme, Theme};

/// `DEFAULT_WIDTH`: how thick it is.
pub const HEIGHT: f32 = 4.;
/// `BasicProgressBarUI`'s `ProgressBar.horizontalSize`.
pub const PREFERRED_WIDTH: f32 = 146.;
/// `REPAINT_INTERVAL_DEFAULT`.
const REPAINT_INTERVAL: Duration = Duration::from_millis(50);
/// `CYCLE_TIME_DEFAULT` over the repaint interval (`getFrameCount`).
const FRAMES: u32 = 16;
/// How far the gradient goes for each frame, and moves in it.
const STEP: f32 = 6.;

pub struct ProgressBar {
    /// Of 100; none while only work going on is known.
    value: Option<i32>,
    start: Instant,
    next: Option<Task<()>>,
}

impl Default for ProgressBar {
    fn default() -> Self {
        Self { value: None, start: Instant::now(), next: None }
    }
}

impl ProgressBar {
    pub fn set_value(&mut self, value: Option<i32>, cx: &mut Context<Self>) {
        if self.value != value {
            if self.value.is_some() && value.is_none() {
                self.start = Instant::now();
            }
            self.value = value;
            cx.notify();
        }
    }

    pub fn value(&self) -> Option<i32> {
        self.value
    }
}

impl Render for ProgressBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.value.is_none() && self.next.is_none() {
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REPAINT_INTERVAL).await;
                this.update(cx, |this, cx| {
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        let theme = cx.theme();
        let (value, frame) = (self.value, frame(self.start.elapsed()));
        let (track, progress) = (track(theme), color(theme, "ProgressBar.progressColor", 0x808080, 0xA0A0A0));
        let [start, end]: [Rgba; 2] = indeterminate_colors(theme).map(Into::into);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let bar = |width: Pixels| {
                    fill(Bounds::new(bounds.origin, size(width, bounds.size.height)), track).corner_radii(bounds.size.height / 2.)
                };
                if let Some(value) = value {
                    // `getAmountFull`.
                    let full = (f32::from(bounds.size.width) * value as f32 / 100.).round();
                    window.paint_quad(bar(bounds.size.width));
                    window.paint_quad(gpui::PaintQuad { background: progress.into(), ..bar(px(full)) });
                    return;
                }
                let width = f32::from(bounds.size.width);
                for segment in segments(width, frame) {
                    let at = Bounds::new(
                        bounds.origin + point(px(segment.from), px(0.)),
                        size(px(segment.to - segment.from), bounds.size.height),
                    );
                    let stops = segment.shares.map(|share| mix(start, end, share));
                    let gradient = linear_gradient(90., linear_color_stop(stops[0], 0.), linear_color_stop(stops[1], 1.));
                    let round = |ends: bool| if ends { bounds.size.height / 2. } else { px(0.) };
                    let (left, right) = (round(segment.from == 0.), round(segment.to == width));
                    window.paint_quad(fill(at, gradient).corner_radii(gpui::Corners {
                        top_left: left,
                        bottom_left: left,
                        top_right: right,
                        bottom_right: right,
                    }));
                }
            },
        )
        .w_full()
        .h(px(HEIGHT))
    }
}

/// `JBUI.CurrentTheme.ProgressBar.TRACK`.
fn track(theme: &Theme) -> Hsla {
    color(theme, "ProgressBar.trackColor", 0x55A76A, 0x4E8052)
}

/// `JBUI.CurrentTheme.ProgressBar.INDETERMINATE_START` and `INDETERMINATE_END`.
pub(crate) fn indeterminate_colors(theme: &Theme) -> [Hsla; 2] {
    let start = color(theme, "ProgressBar.indeterminateStartColor", 0xC4C4C4, 0x696969);
    [start, color(theme, "ProgressBar.indeterminateEndColor", 0x808080, 0x838383)]
}

fn color(theme: &Theme, key: &str, light: u32, dark: u32) -> Hsla {
    theme.color_or(key, if theme.is_dark() { dark } else { light })
}

/// `updateIndeterminateAnimationIndex`.
fn frame(elapsed: Duration) -> u32 {
    ((elapsed.as_millis() / REPAINT_INTERVAL.as_millis()) % u128::from(FRAMES)) as u32
}

fn mix(start: Rgba, end: Rgba, share: f32) -> Rgba {
    let mix = |a: f32, b: f32| a + (b - a) * share;
    Rgba { r: mix(start.r, end.r), g: mix(start.g, end.g), b: mix(start.b, end.b), a: mix(start.a, end.a) }
}

/// A part of the bar in which the gradient goes one way, and the end color's share at its ends.
#[derive(Debug, PartialEq)]
struct Segment {
    from: f32,
    to: f32,
    shares: [f32; 2],
}

/// `paintIndeterminate`'s `GradientPaint`: from the start color to the end color and back, over and
/// over (`cyclic`).
fn segments(width: f32, frame: u32) -> Vec<Segment> {
    let length = FRAMES as f32 * STEP;
    let offset = frame as f32 * STEP * 2.;
    let share = |x: f32| {
        let at = ((x - offset) / length).rem_euclid(2.);
        if at > 1. { 2. - at } else { at }
    };
    let mut segments = Vec::new();
    let mut from = 0.;
    while from < width {
        // The next place where the gradient turns.
        let turn = ((from - offset) / length).floor() * length + length + offset;
        let to = turn.min(width);
        segments.push(Segment { from, to, shares: [share(from), share(to)] });
        from = to;
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gradient_goes_back_and_forth() {
        let rounded = |frame| {
            let round = |value: f32| (value * 100.).round() as i32;
            segments(104., frame).into_iter().map(|s| (s.from as i32, s.to as i32, s.shares.map(round))).collect::<Vec<_>>()
        };
        assert_eq!(rounded(0), [(0, 96, [0, 100]), (96, 104, [100, 92])]);
        assert_eq!(rounded(2), [(0, 24, [25, 0]), (24, 104, [0, 83])]);
    }

    #[test]
    fn the_animation_starts_over() {
        assert_eq!(frame(Duration::from_millis(49)), 0);
        assert_eq!(frame(Duration::from_millis(799)), 15);
        assert_eq!(frame(Duration::from_millis(800)), 0);
    }
}
