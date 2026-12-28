// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/components/ShimmerLabel.kt.

//! A label over whose text a light passes again and again while what it says goes on (`ShimmerLabel`), such as "Analyzing the
//! project…". Meant for where a progress icon would be too much.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ContentMask, Context, FontWeight, Hsla, IntoElement, ParentElement as _, Pixels, RenderOnce, ShapedLine, SharedString,
    Styled as _, Task, TextRun, Window, canvas, div, point, px, size,
};

use crate::color_util::mix;
use crate::current_theme::window as window_theme;
use crate::mnemonic::LetterLabel;
use crate::text_metrics::{centered, clip_string, java_string_width};
use crate::{ActiveTheme as _, FontMetrics, Icon, UiSettings};

/// `ANIMATION_DURATION_NANOS`: how long the light takes from one end to the other.
const DURATION: Duration = Duration::from_secs(1);
/// `FRAME_DELAY_MS`.
const FRAME: Duration = Duration::from_millis(16);
/// How wide the light is, of the text's width (`SHIMMER_WIDTH_FACTOR`).
const WIDTH: f32 = 0.4;
/// How much of the label's color is in the middle of the light (`HIGHLIGHT_FOREGROUND_MIX`).
const HIGHLIGHT: f64 = 0.8;
/// `JLabel.getIconTextGap`.
const ICON_GAP: f32 = 4.;
const ICON: f32 = 16.;

#[derive(IntoElement)]
pub struct ShimmerLabel {
    id: SharedString,
    text: SharedString,
    /// The mnemonic among the text's characters, and whether it is underlined on macOS too.
    letter: Option<usize>,
    letter_shows: bool,
    icon: Option<Icon>,
    color: Option<Hsla>,
    room: Option<f32>,
    shimmers: bool,
    progress: Option<f32>,
}

/// When the light started, and the wait for the next frame, begun by a paint, so that a label that doesn't show stops.
#[derive(Default)]
struct State {
    started: Option<Instant>,
    next: Option<Task<()>>,
}

impl State {
    /// How far the light is (`animationProgress`), up to 1.
    fn progress(&mut self, cx: &mut Context<Self>) -> f32 {
        let now = cx.background_executor().now();
        let started = *self.started.get_or_insert(now);
        if self.next.is_none() {
            self.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FRAME).await;
                this.update(cx, |this, cx| {
                    this.next = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        progress(now - started)
    }

    /// It starts over the next time.
    fn stop(&mut self) {
        self.started = None;
        self.next = None;
    }
}

fn progress(elapsed: Duration) -> f32 {
    (elapsed.as_nanos() % DURATION.as_nanos()) as f32 / DURATION.as_nanos() as f32
}

/// Where the light starts and how wide it is over a text from `start` on, `width` wide (`shimmerPaint`): it comes in from the left and
/// goes out at the right.
fn light(start: f32, width: f32, progress: f32) -> (f32, f32) {
    let light = (width * WIDTH).max(1.);
    (start - light + (width + light) * progress, light)
}

/// The label's color at `x` (`LinearGradientPaint`): `base`, but for the light, which is brightest in its middle.
fn color_at(x: f32, (start, width): (f32, f32), base: Hsla, highlight: Hsla) -> Hsla {
    let at = ((x - start) / width).clamp(0., 1.);
    mix(base, highlight, f64::from(1. - (2. * at - 1.).abs()))
}

impl ShimmerLabel {
    /// A label that shimmers. The key of the letter after a [`MNEMONIC`](crate::mnemonic::MNEMONIC) in its text takes the focus to the
    /// component after it.
    pub fn new(id: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        let (text, letter) = crate::mnemonic::split(text.into());
        Self { id: id.into(), text, letter, letter_shows: false, icon: None, color: None, room: None, shimmers: true, progress: None }
    }

    /// Underlines its letter on macOS too, where labels don't.
    pub fn with_letter_shown(mut self) -> Self {
        self.letter_shows = true;
        self
    }

    /// An icon before the text.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Another color than a label's.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// The width it has at most, in which it cuts its text off.
    pub fn room(mut self, room: f32) -> Self {
        self.room = Some(room);
        self
    }

    /// Whether what it says goes on; it looks like any other label if not (`isShimmering`).
    pub fn shimmering(mut self, shimmering: bool) -> Self {
        self.shimmers = shimmering;
        self
    }

    /// With the light at a place, up to 1, where it stays.
    pub fn at(mut self, progress: f32) -> Self {
        self.progress = Some(progress);
        self
    }
}

impl RenderOnce for ShimmerLabel {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| State::default());
        let progress = state.update(cx, |state, cx| {
            if !self.shimmers || UiSettings::get(cx).simplified {
                state.stop();
                return None;
            }
            Some(self.progress.unwrap_or_else(|| state.progress(cx)))
        });
        let theme = cx.theme();
        let (font, font_size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, font_size, FontWeight::NORMAL, cx);
        let foreground = self.color.unwrap_or_else(|| window_theme::foreground(theme));
        let base = window_theme::info_foreground(theme);

        // `SwingUtilities.layoutCompoundLabel`.
        let left = if self.icon.is_some() { ICON + ICON_GAP } else { 0. };
        let text = match self.room {
            Some(room) => clip_string(&self.text, (room - left).max(0.), &font, font_size, window).into(),
            None => self.text.clone(),
        };
        let letter = self.letter.filter(|_| self.letter_shows || crate::mnemonic::shows_label_letters(cx));
        let line_under = letter.and_then(|index| crate::mnemonic::unset_underline(&text, index, &font, font_size, window));
        let width = f32::from(java_string_width(&text, &font, font_size, window));
        let height = (metrics.height as f32).max(if self.icon.is_some() { ICON } else { 0. });
        let baseline = metrics.label_baseline(0, height as i32) as f32;
        let color = if progress.is_some() { base } else { foreground };
        let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(text, font_size, &[run], None);
        let light = progress.map(|progress| light(left, width, progress));
        let highlight = mix(base, foreground, HIGHLIGHT);
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let origin = bounds.origin + point(px(left), px(baseline));
            let color_at = |x| light.map_or(color, |light| color_at(x - f32::from(bounds.left()), light, base, highlight));
            paint_text(&line, origin, color, window, &color_at);
            if let Some((start, width)) = line_under {
                let scale = window.scale_factor();
                let [from, to] = [start, start + width].map(|x| (f32::from(origin.x + px(x)) * scale).round() as i32);
                paint_pieces(from..to, color_at, window, |piece, color, window| {
                    let [left, right] = [piece.start, piece.end].map(|pixel| px(pixel as f32 / scale));
                    let piece = Bounds::new(point(left, origin.y + px(1.)), size(right - left, px(1.)));
                    window.paint_quad(gpui::fill(piece, color));
                });
            }
        };
        let icon = self.icon.map(|icon| div().absolute().left_0().top(px(centered(height, ICON))).child(icon));
        let label = div()
            .relative()
            .flex_none()
            .w(px(left + width))
            .h(px(height))
            .children(icon)
            .child(canvas(|_, _, _| {}, paint).absolute().left_0().top_0().size_full());
        match self.letter {
            Some(index) => LetterLabel { label, text: self.text, index, place: None, color, is_enabled: true }.into_any_element(),
            None => label.into_any_element(),
        }
    }
}

/// Paints what is in `pixels` across the window, those of the screen, in pieces of one color each, which `color_at` gives for the
/// pixels' middles.
fn paint_pieces(
    pixels: Range<i32>,
    color_at: impl Fn(f32) -> Hsla,
    window: &mut Window,
    mut paint: impl FnMut(Range<i32>, Hsla, &mut Window),
) {
    let scale = window.scale_factor();
    let color = |pixel: i32| color_at((pixel as f32 + 0.5) / scale);
    let mut start = pixels.start;
    while start < pixels.end {
        let own = color(start);
        let next = (start + 1..pixels.end).find(|&pixel| color(pixel) != own).unwrap_or(pixels.end);
        paint(start..next, own, window);
        start = next;
    }
}

/// Paints a line whose baseline starts at `origin` in the color that `color_at` gives for each place across the window, or in `usual`
/// where a glyph is in that alone. A glyph is painted once for every color in it, each time cut to where it has it.
fn paint_text(line: &ShapedLine, origin: gpui::Point<Pixels>, usual: Hsla, window: &mut Window, color_at: impl Fn(f32) -> Hsla) {
    let scale = window.scale_factor();
    // What a glyph can reach beyond its place and width.
    let reach = f32::from(line.font_size) / 2.;
    window.paint_layer(|window| {
        for run in &line.runs {
            for (index, glyph) in run.glyphs.iter().enumerate() {
                let at = origin + glyph.position;
                if glyph.is_emoji {
                    window.paint_emoji(at, run.font_id, glyph.id, line.font_size).ok();
                    continue;
                }
                let end = run.glyphs.get(index + 1).map_or(origin.x + line.width, |next| origin.x + next.position.x);
                let from = ((f32::from(at.x) - reach) * scale).floor() as i32;
                let to = ((f32::from(end.max(at.x)) + reach) * scale).ceil() as i32;
                paint_pieces(from..to, &color_at, window, |piece, own, window| {
                    if piece == (from..to) && own == usual {
                        window.paint_glyph(at, run.font_id, glyph.id, line.font_size, own).ok();
                        return;
                    }
                    let (left, right) = (px(piece.start as f32 / scale), px(piece.end as f32 / scale));
                    let height = line.font_size * 3.;
                    let slice = Bounds::new(point(left, at.y - height / 2.), size(right - left, height));
                    window.with_content_mask(Some(ContentMask { bounds: slice }), |window| {
                        window.paint_glyph(at, run.font_id, glyph.id, line.font_size, own).ok();
                    });
                });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use gpui::{Render, TestAppContext, rgb};

    use super::*;

    #[test]
    fn the_light_passes_over_the_text_every_second() {
        assert_eq!(progress(Duration::from_millis(250)), 0.25);
        assert_eq!(progress(Duration::from_millis(2750)), 0.75);
        // Before the text at first, behind it at last.
        assert_eq!(light(20., 100., 0.), (-20., 40.));
        assert_eq!(light(20., 100., 0.5), (50., 40.));
        assert_eq!(light(20., 100., 1.), (120., 40.));
        let (base, highlight) = (rgb(0x000000).into(), rgb(0x6464C8).into());
        let at = |x| color_at(x, (50., 40.), base, highlight);
        assert_eq!([at(0.), at(50.), at(90.), at(200.)], [base; 4]);
        assert_eq!(at(70.), highlight);
        assert_eq!(at(60.), rgb(0x323264).into());
        assert_eq!(at(60.), at(80.));
    }

    /// Whether the label shimmers, and how often it was drawn.
    struct Host(bool, usize);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.1 += 1;
            div().child(ShimmerLabel::new("label", "Working").shimmering(self.0))
        }
    }

    #[gpui::test]
    fn it_is_drawn_again_only_while_it_shimmers(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (host, mut cx) = cx.add_window_view(|_, _| Host(true, 0));
        let cx = &mut cx;
        let drawn = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            let before = host.read_with(cx, |host, _| host.1);
            for _ in 0..5 {
                cx.advance_clock(FRAME);
                cx.run_until_parked_with_frame();
            }
            host.read_with(cx, |host, _| host.1) - before
        };
        assert_eq!(drawn(cx), 5);
        host.update(cx, |host, cx| {
            host.0 = false;
            cx.notify();
        });
        assert_eq!(drawn(cx), 0);
        host.update(cx, |host, _| host.0 = true);
        cx.update(|window, cx| {
            cx.set_global(UiSettings { simplified: true, ..Default::default() });
            window.refresh();
        });
        assert_eq!(drawn(cx), 0);
    }
}
