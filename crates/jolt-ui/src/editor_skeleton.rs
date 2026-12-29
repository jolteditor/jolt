// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/EditorSkeletonNew.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/layout/Editor.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/layout/Gutter.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/layout/components/EditorSkeletonBlock.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/layout/components/EditorSkeletonPanel.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/layout/components/EditorSkeletonConstraints.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/rendering/EditorSkeletonColorManager.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/rendering/EditorSkeletonPalette.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/skeleton/rendering/EditorSkeletonTimeline.kt

//! What shows in place of an editor while it takes long to load: blocks where its text will be, which fade in and pulse.

use std::f64::consts::PI;
use std::time::{Duration, Instant};

use gpui::{Bounds, ContentMask, Context, IntoElement, Pixels, Render, Styled, Window, canvas, fill, point, px, size};
use jolt_theme::Color;

use crate::{ActiveTheme, UiSettings, color_util, easing, oklab};

/// `EditorSkeletonPolicy.DEFAULT_FADE_IN_MS`.
const FADE_IN: Duration = Duration::from_millis(1000);
/// `editor.skeleton.animation.duration.ms`.
const PULSE: Duration = Duration::from_millis(1500);
/// How much lighter or darker the blocks are than what they are on (`SKELETON_LIGHTNESS_DELTA`).
const LIGHTNESS: f64 = 0.13;
/// `EditorSkeletonBlock`.
const BLOCK_HEIGHT: i32 = 16;
const BLOCK_RADIUS: f32 = 4.;
/// `EditorSkeletonBlock.Width`.
const GUTTER_SMALL: i32 = 10;
const GUTTER_NORMAL: i32 = 16;
const SMALL: i32 = 32;
const NORMAL: i32 = 69;
const LARGE: i32 = 184;
const EXTRA_LARGE: i32 = 197;
/// The gutter's (`Gutter.kt`).
const LINE_COUNT: i32 = 100;
const ICON_LINES: [i32; 5] = [2, 4, 15, 25, 30];
const NUMBERS_LEFT: i32 = 20;
const NUMBERS_AND_ICONS_GAP: i32 = 4;
const ICONS_RIGHT: i32 = 22;
const OUTER_PADDING: i32 = 2;
const LINES_GAP: i32 = 6;
/// The text's (`Editor.kt`).
const TEXT_LEFT: i32 = 6;
const INDENT: i32 = 30;
const BLOCKS_GAP: i32 = 6;
/// The lines, five times over: how far each is indented, and its blocks.
const LINES: [(i32, &[i32]); 20] = [
    (0, &[]),
    (0, &[NORMAL, EXTRA_LARGE, SMALL]),
    (0, &[]),
    (0, &[LARGE, SMALL, SMALL]),
    (0, &[]),
    (0, &[SMALL]),
    (0, &[EXTRA_LARGE, SMALL]),
    (1, &[LARGE]),
    (1, &[LARGE]),
    (1, &[NORMAL]),
    (1, &[SMALL]),
    (1, &[NORMAL, SMALL]),
    (0, &[]),
    (0, &[NORMAL, NORMAL]),
    (1, &[NORMAL, SMALL]),
    (2, &[NORMAL, NORMAL]),
    (2, &[NORMAL, NORMAL, SMALL]),
    (0, &[]),
    (1, &[NORMAL, NORMAL]),
    (0, &[]),
];
const REPEATS: usize = 5;

/// Where a block is, and its width.
type Block = (i32, i32, i32);

/// The blocks and where the line between the gutter and the text starts, which is two wide: the gutter's and the text's.
fn blocks() -> (Vec<Block>, i32) {
    let top = |line: i32| OUTER_PADDING + line * (BLOCK_HEIGHT + LINES_GAP);
    let icons = NUMBERS_LEFT + GUTTER_NORMAL + NUMBERS_AND_ICONS_GAP;
    let numbers = (0..LINE_COUNT).map(|line| {
        let width = if line < 9 { GUTTER_SMALL } else { GUTTER_NORMAL };
        (NUMBERS_LEFT + GUTTER_NORMAL - width, top(line), width)
    });
    let marks = ICON_LINES.map(|line| (icons, top(line), GUTTER_NORMAL));
    let border = icons + GUTTER_NORMAL + ICONS_RIGHT;
    let text = LINES.iter().cycle().take(REPEATS * LINES.len()).zip(0..).flat_map(|((indents, widths), line)| {
        let start = border + 2 + TEXT_LEFT + indents * INDENT;
        widths.iter().scan(start, move |x, width| {
            let block = (*x, top(line), *width);
            *x += width + BLOCKS_GAP;
            Some(block)
        })
    });
    (numbers.chain(marks).chain(text).collect(), border)
}

pub struct EditorSkeleton {
    fade_in: Duration,
    /// How long the skeleton was shown that this one replaces.
    before: Duration,
    since: Option<Instant>,
    /// For a picture of it.
    still: Option<Duration>,
    background: Option<Color>,
}

impl Default for EditorSkeleton {
    fn default() -> Self {
        Self { fade_in: FADE_IN, before: Duration::ZERO, since: None, still: None, background: None }
    }
}

impl EditorSkeleton {
    /// How long the blocks fade in.
    pub fn fade_in(mut self, time: Duration) -> Self {
        self.fade_in = time;
        self
    }

    /// Goes on where the one it replaces is (`continueFadeIn`).
    pub fn after(mut self, other: &Self) -> Self {
        (self.fade_in, self.before) = (other.fade_in, other.elapsed(Instant::now()));
        self
    }

    /// Another background than the color scheme's.
    pub fn background(mut self, background: Color) -> Self {
        self.background = Some(background);
        self
    }

    /// For a picture of it, as it is that long after it came.
    pub fn still_at(mut self, elapsed: Duration) -> Self {
        self.still = Some(elapsed);
        self
    }

    fn elapsed(&self, now: Instant) -> Duration {
        self.still.unwrap_or_else(|| self.before + self.since.map_or(Duration::ZERO, |since| now.saturating_duration_since(since)))
    }
}

/// The blocks' color on `background` (`EditorSkeletonColorManager.colorsAt`).
fn color_at(background: Color, elapsed: Duration, fade_in: Duration, pulses: bool) -> Color {
    let delta = if color_util::is_dark(crate::hsla(background)) { LIGHTNESS } else { -LIGHTNESS };
    let full = oklab::shift_lightness(background, delta);
    if elapsed.is_zero() {
        return background;
    }
    if elapsed < fade_in {
        let progress = easing::EASE_IN_OUT.calc(elapsed.as_secs_f32() / fade_in.as_secs_f32());
        return oklab::between(background, full, f64::from(progress));
    }
    if !pulses {
        return full;
    }
    let phase = ((elapsed - fade_in).as_millis() % PULSE.as_millis()) as f64 / PULSE.as_millis() as f64;
    let opacity = 0.3 + 0.35 * ((2. * PI * (phase - 0.75)).sin() + 1.);
    if opacity >= 1. { full } else { color_util::over(Color { a: (opacity * 255.) as u8, ..full }, background) }
}

impl Render for EditorSkeleton {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        self.since.get_or_insert(now);
        let elapsed = self.elapsed(now);
        let pulses = !UiSettings::get(cx).simplified;
        if self.still.is_none() && (pulses || elapsed < self.fade_in) {
            window.request_animation_frame();
        }
        let own = cx.theme().scheme_attributes("TEXT").and_then(|text| text.background);
        let background = self.background.or(own).unwrap_or(Color::WHITE);
        let color = crate::hsla(color_at(background, elapsed, self.fade_in, pulses));
        let background = crate::hsla(background);
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut gpui::App| {
            window.paint_quad(fill(bounds, background));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let (blocks, border) = blocks();
                let at = |x: i32, y: i32| bounds.origin + point(px(x as f32), px(y as f32));
                window.paint_quad(fill(Bounds::new(at(border, 0), size(px(2.), bounds.size.height)), color));
                for (x, y, width) in blocks {
                    let block = Bounds::new(at(x, y), size(px(width as f32), px(BLOCK_HEIGHT as f32)));
                    if block.intersects(&bounds) {
                        window.paint_quad(fill(block, color).corner_radii(px(BLOCK_RADIUS)));
                    }
                }
            });
        };
        canvas(|_, _, _| (), paint).size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_in_and_pulses() {
        // As the reference computes them.
        let at = [100, 250, 500, 900, 1000, 1200, 1375, 1750, 2125, 2499];
        let light = [0xFEFEFE, 0xF9F9F9, 0xE9E9E9, 0xD5D5D5, 0xD4D4D4, 0xD9D9D9, 0xE3E3E3, 0xF2F2F2, 0xE3E3E3, 0xD4D4D4];
        let dark = [0x1A1B1D, 0x1D1E20, 0x292A2C, 0x38393B, 0x393A3C, 0x353638, 0x2D2E30, 0x222325, 0x2D2E30, 0x38393B];
        for (background, colors) in [(Color::WHITE, light), (Color::rgb(0x19, 0x1A, 0x1C), dark)] {
            for (elapsed, color) in at.into_iter().zip(colors) {
                let found = color_at(background, Duration::from_millis(elapsed), FADE_IN, true);
                assert_eq!((elapsed, found.to_hex(false)), (elapsed, Color::from_rgb(color).to_hex(false)));
            }
            assert_eq!(color_at(background, Duration::ZERO, FADE_IN, true), background);
            assert_eq!(color_at(background, PULSE, FADE_IN, false), color_at(background, FADE_IN, FADE_IN, true));
        }
    }
}
