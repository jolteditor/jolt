// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/LoadingDecorator.kt
// - platform/platform-api/src/com/intellij/ui/components/JBLoadingPanel.kt
// - platform/platform-api/src/com/intellij/ui/components/ProgressBarLoadingDecorator.java
// - platform/buildView/src/com/intellij/build/console/BuildProgressStripe.java (the bar's value)
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewLoadingDecorator.kt (in the corner)
// - platform/vcs-impl/shared/src/com/intellij/vcs/ui/ProgressStripe.java (at the top)
// - platform/vcs-impl/shared/src/com/intellij/vcs/ui/ProgressStripeIcon.java

//! What shows over something that is being loaded: a big spinner with a text under it in the middle (`JBLoadingPanel`), or a small one
//! in the corner of what was there before, or a strip of light that moves along its top (`ProgressStripe`), or a thin progress bar there (`ProgressBarLoadingDecorator`). It waits a moment before it shows, and fades out.
//!
//! A [`LoadingDecorator`] goes last into a relative element, whose content stays as it is and still gets the mouse.

use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Bounds, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render, RenderOnce, SharedString, Styled as _,
    Task, Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, size,
};

use crate::animator::Animator;
use crate::current_theme::{self, window as window_theme};
use crate::progress_bar::ProgressBar;
use crate::size_aware::size_aware;
use crate::spinning_icon::{self, SpinningIcon};
use crate::text_metrics::{clip_string, java_string_width};
use crate::{ActiveTheme as _, FontMetrics};

/// `CommonBundle`'s `tree.node.loading`.
pub const LOADING: &str = "Loading\u{2026}";
/// `customizeLoadingLayer`'s border and its `VerticalLayout`'s gap.
const BORDER: i32 = 10;
const GAP: i32 = 6;
/// The room after the spinner over a text that ends in three dots, rather than an ellipsis.
const DOTS_GAP: i32 = 8;
const BIG_ICON: i32 = 32;
/// `IntentionPreviewLoadingDecorator`: the gaps around its spinner (`FlowLayout`), and how much its background covers.
const CORNER_GAP: i32 = 2;
const CORNER_ICON: i32 = 16;
const CORNER_VEIL: f32 = 0.6;
/// `LoadingLayer.paintComponent`: what grays the picture of what was there, `Color(200, 200, 200, 240)`.
const GRAY: gpui::Rgba = gpui::Rgba { r: 200. / 255., g: 200. / 255., b: 200. / 255., a: 240. / 255. };

/// `ProgressStripeIcon`'s `GRADIENT_HEIGHT` and `GRADIENT`: how high its strip is, and after how much its light has become its shadow.
pub const STRIPE_HEIGHT: f32 = 3.;
const GRADIENT: usize = 128;
/// How the strip moves: one point for each frame, all of them in `AsyncProcessIcon.CYCLE_LENGTH`.
const MOVING: Animator = Animator::new(2 * GRADIENT, 1000);

/// `LoadingLayerAnimator`.
const FADING: Animator = Animator::new(10, 500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadingPlace {
    /// A big spinner over a text.
    Middle,
    /// A small one at the top right, with the editor's background over the rest.
    Corner,
    /// No spinner but a strip of light along the top.
    Top,
    /// A thin progress bar along the top, which can say how far the loading is.
    BarAtTop,
    /// The same along the bottom (`isOnTop`).
    BarAtBottom,
}

impl LoadingPlace {
    /// `ProgressBarLoadingDecorator.customizeLoadingLayer`.
    fn bar(self) -> Option<ProgressBar> {
        matches!(self, Self::BarAtTop | Self::BarAtBottom).then(|| ProgressBar::default().thickness(BAR_THICKNESS).flat_ends())
    }
}

const BAR_THICKNESS: f32 = 2.;

/// What a [`LoadingDecorator`] shows, over all of its parent.
#[derive(IntoElement)]
pub struct LoadingLayer {
    place: LoadingPlace,
    text: Option<SharedString>,
    covers: bool,
    grays: bool,
    icon: Option<Entity<SpinningIcon>>,
    bar: Option<Entity<ProgressBar>>,
    moved: usize,
    opacity: f32,
}

impl LoadingLayer {
    /// One with a spinner of its place's size, at rest without one.
    pub fn new(place: LoadingPlace, icon: Option<Entity<SpinningIcon>>) -> Self {
        Self { place, text: Some(LOADING.into()), covers: false, grays: false, icon, bar: None, moved: 0, opacity: 1. }
    }

    pub fn text(mut self, text: Option<SharedString>) -> Self {
        self.text = text;
        self
    }

    /// Whether what is under it is hidden (`overlayBackground` set to `OVERLAY_BACKGROUND`).
    pub fn covers(mut self, covers: bool) -> Self {
        self.covers = covers;
        self
    }

    /// Whether what is under it is grayed (`startLoading(true)`).
    pub fn grays(mut self, grays: bool) -> Self {
        self.grays = grays;
        self
    }

    /// The progress bar of a place with one.
    pub fn bar(mut self, bar: Option<Entity<ProgressBar>>) -> Self {
        self.bar = bar;
        self
    }

    /// How far the strip at the top has moved.
    pub fn moved(mut self, moved: usize) -> Self {
        self.moved = moved;
        self
    }

    /// Of all but the background.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
}

/// Where something `size` large goes in the middle of `room`, and how much of it is there (`GridBagLayout`): with too little room it
/// begins at 0 and loses at its end what would be before.
fn middle(room: i32, size: i32) -> (i32, i32) {
    let start = (room - size) / 2;
    (start.max(0), size + start.min(0))
}

impl RenderOnce for LoadingLayer {
    fn render(self, _: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let theme = cx.theme();
        let layer = div().absolute().top_0().left_0().size_full().overflow_hidden();
        if self.place == LoadingPlace::Top {
            return layer.child(div().w_full().opacity(self.opacity).child(stripe(self.moved, theme)));
        }
        if let LoadingPlace::BarAtTop | LoadingPlace::BarAtBottom = self.place {
            let bar = div().absolute().left_0().w_full().opacity(self.opacity).children(self.bar);
            return layer.child(if self.place == LoadingPlace::BarAtTop { bar.top_0() } else { bar.bottom_0() });
        }
        let icon = |size: i32| {
            let resting = self.icon.is_none().then(|| spinning_icon::resting(size == BIG_ICON));
            div().flex_none().size(px(size as f32)).children(resting).children(self.icon.clone())
        };
        if self.place == LoadingPlace::Corner {
            let background = current_theme::editor::background(theme);
            let corner = div().flex_none().h_full().p(px(CORNER_GAP as f32)).bg(background).child(icon(CORNER_ICON));
            let veil = div().flex_1().bg(background.opacity(CORNER_VEIL));
            return layer.child(div().flex().size_full().opacity(self.opacity).child(veil).child(corner));
        }
        let icon = icon(BIG_ICON);
        let (text, opacity) = (self.text.filter(|text| !text.trim().is_empty()), self.opacity);
        let panel = size_aware(move |room, window, cx| {
            let theme = cx.theme();
            let (font, size) = (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
            let measure = |text: &str| f32::from(java_string_width(text, &font, size, window)) as i32;
            let dots = if text.as_ref().is_some_and(|text| text.ends_with("...")) { DOTS_GAP } else { 0 };
            let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
            let wide = text.as_ref().map_or(0, |text| measure(text)).max(BIG_ICON + dots) + 2 * BORDER;
            let high = BIG_ICON + text.as_ref().map_or(0, |_| GAP + metrics.height) + 2 * BORDER;
            let (x, width) = middle(f32::from(room.width) as i32, wide);
            let (y, height) = middle(f32::from(room.height) as i32, high);
            let at = |x: i32, y: i32| div().absolute().left(px(x as f32)).top(px(y as f32));
            let inner = width - 2 * BORDER;
            let label = text.map(|text| {
                let text = SharedString::from(clip_string(&text, inner as f32, &font, size, window));
                let left = BORDER + (inner - measure(&text)) / 2;
                at(left, BORDER + BIG_ICON + GAP)
                    .mt(metrics.top_for_baseline(metrics.ascent))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_size(size)
                    .text_color(window_theme::info_foreground(theme))
                    .child(text)
            });
            let panel = at(x, y).w(px(width as f32)).h(px(height as f32)).overflow_hidden();
            let icon = at(BORDER + (inner - dots - BIG_ICON) / 2, BORDER).child(icon);
            div().relative().size_full().opacity(opacity).child(panel.child(icon).children(label))
        });
        let background = self.covers.then(|| theme.color_chain(&["BigSpinner.background", "Panel.background"], 0x2B2D30));
        let layer = match background {
            Some(background) => layer.bg(background),
            None => layer,
        };
        let gray = self.grays.then(|| div().absolute().top_0().left_0().size_full().bg(GRAY));
        layer.children(gray).child(panel)
    }
}

/// `ProgressStripeIcon.GradientIcon`, as wide as its parent.
fn stripe(moved: usize, theme: &crate::Theme) -> gpui::Canvas<()> {
    let [start, end] = crate::progress_bar::indeterminate_colors(theme);
    let paint = move |bounds: Bounds<gpui::Pixels>, _: (), window: &mut Window, _: &mut gpui::App| {
        let half = GRADIENT as f32;
        let mut at = moved as f32 - 2. * half;
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            while px(at) < bounds.size.width {
                for (from, colors) in [(at, [start, end]), (at + half, [end, start])] {
                    let part = Bounds::new(bounds.origin + point(px(from), px(0.)), size(px(half), bounds.size.height));
                    let [first, last] = colors;
                    window.paint_quad(fill(part, linear_gradient(90., linear_color_stop(first, 0.), linear_color_stop(last, 1.))));
                }
                at += 2. * half;
            }
        });
    };
    canvas(|_, _, _| (), paint).w_full().h(px(STRIPE_HEIGHT))
}

enum Phase {
    Hidden,
    /// Since then.
    Loading(Instant),
    /// Which frame of [`FADING`] it is at.
    Fading(usize, #[allow(dead_code)] Task<()>),
}

/// `ProgressUIUtil.DEFAULT_PROGRESS_DELAY_MILLIS`: the delay of most.
pub const DEFAULT_DELAY: Duration = Duration::from_millis(300);

/// Shows a [`LoadingLayer`] while something is loaded (`LoadingDecorator`).
pub struct LoadingDecorator {
    place: LoadingPlace,
    text: Option<SharedString>,
    covers: bool,
    grays: bool,
    delay: Duration,
    icon: Entity<SpinningIcon>,
    bar: Option<Entity<ProgressBar>>,
    phase: Phase,
    /// Asked to show, once a moment has passed (`startRequestJob`). What is fading out goes on doing so meanwhile.
    wait: Option<Task<()>>,
}

impl LoadingDecorator {
    /// One that shows as soon as the loading starts.
    pub fn new(place: LoadingPlace, cx: &mut Context<Self>) -> Self {
        let icon = cx.new(|_| if place == LoadingPlace::Middle { SpinningIcon::big() } else { SpinningIcon::default() });
        Self {
            place,
            text: Some(LOADING.into()),
            covers: false,
            grays: false,
            delay: Duration::ZERO,
            icon,
            bar: place.bar().map(|bar| cx.new(|_| bar)),
            phase: Phase::Hidden,
            wait: None,
        }
    }

    /// Loading that takes less than this doesn't show (`startDelayMs`).
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// The text under the big spinner, "Loading…" unless set.
    pub fn text(mut self, text: Option<SharedString>) -> Self {
        self.text = text;
        self
    }

    /// See [`LoadingLayer::covers`].
    pub fn covers(mut self, covers: bool) -> Self {
        self.covers = covers;
        self
    }

    /// See [`LoadingLayer::grays`]. While it fades out, a plain background hides what is under it.
    pub fn grays(mut self, grays: bool) -> Self {
        self.grays = grays;
        self
    }

    pub fn set_text(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        self.text = text;
        cx.notify();
    }

    /// How much of 100 is loaded, for a place with a progress bar; none while that isn't known (`BuildProgressStripe.updateProgress`).
    pub fn set_progress(&mut self, value: Option<i32>, cx: &mut Context<Self>) {
        if let Some(bar) = &self.bar {
            bar.update(cx, |bar, cx| bar.set_value(value, cx));
        }
    }

    /// Whether it shows, and isn't on its way out.
    pub fn is_loading(&self) -> bool {
        matches!(self.phase, Phase::Loading(_))
    }

    /// The loading starts (`startLoading`). A wait or a loading under way goes on.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.wait.is_some() || self.is_loading() {
            return;
        }
        if self.delay.is_zero() {
            self.phase = Phase::Loading(cx.background_executor().now());
            return cx.notify();
        }
        let delay = self.delay;
        self.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.phase = Phase::Loading(cx.background_executor().now());
                cx.notify();
            })
            .ok();
        }));
    }

    /// Starts or stops it.
    pub fn set_loading(&mut self, loads: bool, cx: &mut Context<Self>) {
        if loads { self.start(cx) } else { self.stop(cx) }
    }

    /// The loading is over (`stopLoading`).
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        self.wait = None;
        if !self.is_loading() {
            return;
        }
        if self.bar.as_ref().is_some_and(|bar| bar.read(cx).value().is_some()) {
            self.set_progress(Some(100), cx);
        }
        let since = cx.background_executor().now();
        let fade = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(FADING.interval()).await;
                let goes_on = this.update(cx, |this, cx| {
                    let Phase::Fading(frame, _) = &mut this.phase else { return false };
                    // By the time gone, as a busy application gets here late.
                    let now = FADING.frame(cx.background_executor().now() - since);
                    match now {
                        Some(now) => *frame = now,
                        None => this.phase = Phase::Hidden,
                    }
                    cx.notify();
                    now.is_some()
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        });
        self.phase = Phase::Fading(0, fade);
        cx.notify();
    }
}

impl Render for LoadingDecorator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut moved = 0;
        let (icon, opacity) = match self.phase {
            Phase::Hidden => return div().absolute(),
            Phase::Loading(since) => {
                if self.place == LoadingPlace::Top {
                    moved = MOVING.repeated_frame(cx.background_executor().now() - since);
                    window.request_animation_frame();
                }
                (Some(self.icon.clone()), 1.)
            }
            // `LoadingLayerAnimator.paintNow`, with the spinner at rest (`progress.suspend`).
            Phase::Fading(frame, _) => (None, 1. - frame as f32 / FADING.frames() as f32),
        };
        let loads = self.is_loading();
        let layer = LoadingLayer::new(self.place, icon).text(self.text.clone()).bar(self.bar.clone()).moved(moved).opacity(opacity);
        // `snapshotBg` stays when the picture goes.
        let layer = layer.covers(self.covers || self.grays && !loads).grays(self.grays && loads);
        div().absolute().top_0().left_0().size_full().child(layer)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn what_has_too_little_room_begins_at_its_start() {
        assert_eq!(middle(300, 80), (110, 80));
        assert_eq!(middle(120, 75), (22, 75));
        assert_eq!(middle(40, 75), (0, 58));
    }

    #[gpui::test]
    fn it_waits_and_fades_out(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let decorator = cx.new(|cx| LoadingDecorator::new(LoadingPlace::Corner, cx).delay(Duration::from_millis(500)));
        let pass = |cx: &mut TestAppContext, ms: u64| {
            cx.run_until_parked_with_frame();
            cx.advance_clock(Duration::from_millis(ms));
            cx.run_until_parked_with_frame();
        };
        let shows = |cx: &mut TestAppContext| {
            decorator.read_with(cx, |decorator, _| match decorator.phase {
                Phase::Loading(_) => Some(0),
                Phase::Fading(frame, _) => Some(frame + 1),
                _ => None,
            })
        };
        let start = |cx: &mut TestAppContext| decorator.update(cx, |decorator, cx| decorator.start(cx));
        let stop = |cx: &mut TestAppContext| decorator.update(cx, |decorator, cx| decorator.stop(cx));
        // What is done sooner doesn't show.
        start(cx);
        pass(cx, 400);
        stop(cx);
        pass(cx, 400);
        assert_eq!(shows(cx), None);
        // One asked for again meanwhile doesn't wait longer.
        start(cx);
        pass(cx, 300);
        start(cx);
        pass(cx, 200);
        assert_eq!(shows(cx), Some(0));
        stop(cx);
        pass(cx, 50);
        assert_eq!(shows(cx), Some(2));
        // The next one begins to wait, and it still fades.
        start(cx);
        pass(cx, 50);
        assert_eq!(shows(cx), Some(3));
        for _ in 0..8 {
            pass(cx, 50);
        }
        assert_eq!(shows(cx), None);
        pass(cx, 50);
        assert_eq!(shows(cx), Some(0));
    }
}
