// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaProgressBarUI.java
// - platform/platform-impl/src/com/intellij/openapi/progress/util/ProgressBarUtil.kt
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.ProgressBar)

//! A progress bar (`DarculaProgressBarUI`), as wide as its parent, or as high if it is upright. Without a value, a gradient moves
//! along it. It can tell how the work went by its color ([`ProgressStatus`]), or have parts of several colors.

use std::time::{Duration, Instant};

use gpui::{
    Background, Bounds, ContentMask, Context, Corners, Hsla, IntoElement, Pixels, Render, Rgba, Styled as _, Task, Window, canvas, fill,
    linear_color_stop, linear_gradient, point, px, size,
};

use crate::{ActiveTheme, Theme, java2d};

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

/// How the work went so far (`ProgressBarUtil.STATUS_KEY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressStatus {
    Passed,
    Warning,
    Failed,
}

impl ProgressStatus {
    /// The color of a bar with a value, and the one that the gradient goes to without a value.
    fn colors(self, theme: &Theme) -> [Hsla; 2] {
        match self {
            Self::Passed => [
                color(theme, "ProgressBar.passedColor", 0x55A76A, 0x4E8052),
                color(theme, "ProgressBar.passedEndColor", 0x7EE8A5, 0x5DC48F),
            ],
            Self::Warning => [
                color(theme, "ProgressBar.warningColor", 0xF0A732, 0xD9A343),
                color(theme, "ProgressBar.warningEndColor", 0xEAD2A1, 0xEAD2A1),
            ],
            Self::Failed => [
                color(theme, "ProgressBar.failedColor", 0xE55765, 0x9C4E4E),
                color(theme, "ProgressBar.failedEndColor", 0xFB8F89, 0xF4A2A0),
            ],
        }
    }
}

pub struct ProgressBar {
    /// Of 100; none while only work going on is known.
    value: Option<i32>,
    status: Option<ProgressStatus>,
    parts: Vec<(u32, Hsla)>,
    colors: Option<[Hsla; 2]>,
    thickness: f32,
    flat: bool,
    upright: bool,
    start: Instant,
    /// The frame it stands still at.
    still: Option<u32>,
    next: Option<Task<()>>,
}

impl Default for ProgressBar {
    fn default() -> Self {
        Self {
            value: None,
            status: None,
            parts: Vec::new(),
            colors: None,
            thickness: HEIGHT,
            flat: false,
            upright: false,
            start: Instant::now(),
            still: None,
            next: None,
        }
    }
}

impl ProgressBar {
    /// Without a value, a gradient between these moves along it (`ProgressBar.indeterminateStartColor` and `…EndColor` of one bar).
    pub fn colors(mut self, colors: [Hsla; 2]) -> Self {
        self.colors = Some(colors);
        self
    }

    /// `ProgressBar.stripeWidth`.
    pub fn thickness(mut self, thickness: f32) -> Self {
        self.thickness = thickness;
        self
    }

    /// Its ends aren't round (`ProgressBar.flatEnds`).
    pub fn flat_ends(mut self) -> Self {
        self.flat = true;
        self
    }

    /// It goes down, as high as its parent (`SwingConstants.VERTICAL`).
    pub fn upright(mut self) -> Self {
        self.upright = true;
        self
    }

    /// For a picture of it, the gradient stands still at this frame.
    pub fn still_at(mut self, frame: u32) -> Self {
        self.still = Some(frame);
        self
    }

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

    pub fn set_status(&mut self, status: Option<ProgressStatus>, cx: &mut Context<Self>) {
        if self.status != status {
            self.status = status;
            cx.notify();
        }
    }

    /// The colors of what is done, each with how many things it stands for (`createMultiProgressPaint`). None for a single color.
    pub fn set_parts(&mut self, parts: Vec<(u32, Hsla)>, cx: &mut Context<Self>) {
        if self.parts != parts {
            self.parts = parts;
            cx.notify();
        }
    }
}

impl Render for ProgressBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.value.is_none() && self.still.is_none() && self.next.is_none() {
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
        let (value, frame) = (self.value, self.still.unwrap_or_else(|| frame(self.start.elapsed())));
        let status = self.status.map(|status| status.colors(theme));
        let track = track(theme);
        let progress = status.map_or_else(|| color(theme, "ProgressBar.progressColor", 0x808080, 0xA0A0A0), |[color, _]| color);
        let gradient = status.or(self.colors).unwrap_or_else(|| indeterminate_colors(theme)).map(Into::into);
        let (shape, parts) = (Shape { upright: self.upright, flat: self.flat }, shares(&self.parts));
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut gpui::App| match value {
            Some(value) => {
                let length = shape.length(bounds);
                // `getAmountFull`.
                let full = (length * value as f32 / 100.).round();
                shape.paint(bounds, 0., length, true, true, track.into(), window);
                if parts.is_empty() {
                    shape.paint_done(bounds, full, progress, window, cx);
                }
                // `LinearGradientPaint` has one color for each device pixel, that of its left edge.
                let scale = window.scale_factor();
                let edge = |share: f32| (share * full * scale).ceil() / scale;
                for &([from, to], color) in &parts {
                    let mask = ContentMask { bounds: shape.part(bounds, edge(from), edge(to)) };
                    window.with_content_mask(Some(mask), |window| shape.paint_done(bounds, full, color, window, cx));
                }
            }
            None => shape.paint_gradient(bounds, frame, gradient, window),
        };
        let bar = canvas(|_, _, _| (), paint);
        if self.upright { bar.h_full().w(px(self.thickness)) } else { bar.w_full().h(px(self.thickness)) }
    }
}

/// `getShapedRect`: which way the bar goes, and its ends.
#[derive(Clone, Copy)]
struct Shape {
    upright: bool,
    flat: bool,
}

impl Shape {
    fn length(self, bounds: Bounds<Pixels>) -> f32 {
        f32::from(if self.upright { bounds.size.height } else { bounds.size.width })
    }

    /// What lies between two places along the bar.
    fn part(self, bounds: Bounds<Pixels>, from: f32, to: f32) -> Bounds<Pixels> {
        let (from, length) = (px(from), px(to - from));
        match self.upright {
            true => Bounds::new(bounds.origin + point(px(0.), from), size(bounds.size.width, length)),
            false => Bounds::new(bounds.origin + point(from, px(0.)), size(length, bounds.size.height)),
        }
    }

    /// Paints what is done, in one color.
    fn paint_done(self, bounds: Bounds<Pixels>, full: f32, color: Hsla, window: &mut Window, cx: &mut gpui::App) {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let thickness = if self.upright { width } else { height };
        if self.flat || full >= thickness {
            return self.paint(bounds, 0., full, true, true, color.into(), window);
        }
        // `RoundRectangle2D` has corners as short as the rectangle, but still as high as it.
        let (width, height) = if self.upright { (width, full) } else { (full, height) };
        let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        java2d::fill_even_odd(&java2d::round_rectangle(x, y, width, height, thickness, thickness), color, bounds, window, cx);
    }

    /// Paints a part, whose first and last end can be round.
    #[allow(clippy::too_many_arguments)]
    fn paint(self, bounds: Bounds<Pixels>, from: f32, to: f32, first: bool, last: bool, color: Background, window: &mut Window) {
        let thickness = if self.upright { bounds.size.width } else { bounds.size.height };
        let round = |end: bool| if end && !self.flat { thickness / 2. } else { px(0.) };
        let (first, last) = (round(first), round(last));
        let (top_right, bottom_left) = if self.upright { (first, last) } else { (last, first) };
        let corners = Corners { top_left: first, top_right, bottom_right: last, bottom_left };
        window.paint_quad(fill(self.part(bounds, from, to), color).corner_radii(corners));
    }

    /// `paintIndeterminate`.
    fn paint_gradient(self, bounds: Bounds<Pixels>, frame: u32, [start, end]: [Rgba; 2], window: &mut Window) {
        let length = self.length(bounds);
        for segment in segments(length, frame) {
            let [first, last] = segment.shares.map(|share| mix(start, end, share));
            let angle = if self.upright { 180. } else { 90. };
            let gradient = linear_gradient(angle, linear_color_stop(first, 0.), linear_color_stop(last, 1.));
            self.paint(bounds, segment.from, segment.to, segment.from == 0., segment.to == length, gradient, window);
        }
    }
}

/// Where each of the parts starts and ends, of 1 (`createMultiProgressPaint`).
fn shares(parts: &[(u32, Hsla)]) -> Vec<([f32; 2], Hsla)> {
    let all = parts.iter().map(|(count, _)| count).sum::<u32>() as f32;
    let mut done = 0;
    let shares = parts.iter().filter(|(count, _)| *count > 0).map(|(count, color)| {
        let from = done;
        done += count;
        ([from as f32 / all, done as f32 / all], *color)
    });
    shares.collect()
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
    fn parts_share_the_bar_by_their_counts() {
        let color = Hsla::default();
        assert_eq!(shares(&[(3, color), (0, color), (1, color)]), [([0., 0.75], color), ([0.75, 1.], color)]);
        assert_eq!(shares(&[(0, color)]), []);
    }

    #[test]
    fn the_animation_starts_over() {
        assert_eq!(frame(Duration::from_millis(49)), 0);
        assert_eq!(frame(Duration::from_millis(799)), 15);
        assert_eq!(frame(Duration::from_millis(800)), 0);
    }
}
