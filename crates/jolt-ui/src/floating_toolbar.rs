// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/toolbar/floating/AbstractFloatingToolbarComponent.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/toolbar/floating/TransparentComponentAnimator.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/toolbar/floating/EditorFloatingToolbar.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/toolbar/floating/FloatingToolbarProvider.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java (layoutFloatingToolbar)

//! A toolbar that fades in over what it is on, such as an editor, and out again after a while.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Context, Entity, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseMoveEvent, ParentElement, Pixels, Point,
    Render, Styled, Task, Window, canvas, div, px,
};

use crate::ActiveTheme;
use crate::action_toolbar::{ActionToolbar, ToolbarLayout};
use crate::show_hide_animator::{FadeTimes, ShowHideAnimator};

/// `JBUI.CurrentTheme.FloatingToolbar.DEFAULT_BACKGROUND_ALPHA`.
const BACKGROUND_ALPHA: f32 = 0.55;
/// `TRANSLUCENT_BACKGROUND_ALPHA`, of a toolbar that has to stand out more.
pub const TRANSLUCENT_BACKGROUND_ALPHA: f32 = 0.9;
/// The arc of `paintComponent`'s `fillRoundRect`.
const ARC: f32 = 6.;
/// `SHOWING_TIME_MS`, `HIDING_TIME_MS` and `RETENTION_TIME_MS`.
const TIMES: FadeTimes = FadeTimes {
    showing_delay: Duration::ZERO,
    showing: Duration::from_millis(500),
    hiding_delay: Duration::ZERO,
    hiding: Duration::from_millis(1000),
};
const RETENTION: Duration = Duration::from_millis(1500);
/// `EditorFloatingToolbar`: the gaps of its `FlowLayout` around each toolbar.
const GAP: f32 = 20.;
/// `layoutFloatingToolbar`: how far all of them are from the top and the right.
const OFFSET: f32 = 20.;

type Content = Rc<dyn Fn(&mut Window, &mut App) -> ActionToolbar>;

pub struct FloatingToolbar {
    content: Content,
    background: Option<Hsla>,
    background_alpha: f32,
    retention: Duration,
    auto_hides: bool,
    fade: ShowHideAnimator,
    /// For a picture of it.
    still: Option<f32>,
    /// Hides it after a while (`clk`).
    clock: Option<Task<()>>,
    bounds: Bounds<Pixels>,
    /// Where it was as Escape hid it, while the mouse hasn't left that (`ignoreMouseMotionRectangle`).
    ignored: Option<Bounds<Pixels>>,
}

impl FloatingToolbar {
    /// Hidden at first. `content` makes the toolbar, whose layout and least size of buttons are set here.
    pub fn new(content: impl Fn(&mut Window, &mut App) -> ActionToolbar + 'static) -> Self {
        Self {
            content: Rc::new(content),
            background: None,
            background_alpha: BACKGROUND_ALPHA,
            retention: RETENTION,
            auto_hides: false,
            fade: ShowHideAnimator::new(TIMES),
            still: None,
            clock: None,
            bounds: Bounds::default(),
            ignored: None,
        }
    }

    /// Another color behind it than the theme's (`backgroundColor`).
    pub fn background(mut self, background: Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// How much of the background shows with all of the toolbar shown.
    pub fn background_alpha(mut self, alpha: f32) -> Self {
        self.background_alpha = alpha;
        self
    }

    pub fn showing_time(mut self, time: Duration) -> Self {
        self.fade.times.showing = time;
        self
    }

    pub fn hiding_time(mut self, time: Duration) -> Self {
        self.fade.times.hiding = time;
        self
    }

    /// How long one that hides by itself stays (`retentionTime`).
    pub fn retention_time(mut self, time: Duration) -> Self {
        self.retention = time;
        self
    }

    /// Hides by itself a while after it was last asked to show (`autoHideable`), unless the mouse is over it then.
    pub fn auto_hides(mut self) -> Self {
        self.auto_hides = true;
        self
    }

    /// For a picture of it, this much of it shows.
    pub fn still_at(mut self, opacity: f32) -> Self {
        self.still = Some(opacity);
        self
    }

    /// Whether any of it shows.
    pub fn visible(&self) -> bool {
        self.still.is_some() || self.fade.shown() || self.fade.value(Instant::now()) > 0.
    }

    /// `scheduleShow`.
    pub fn schedule_show(&mut self, window: &Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        // A toolbar on its way in hides that long after it is there, or after it was asked again.
        let wait = if self.fade.set(true, now) { self.fade.remaining(now) } else { Duration::ZERO };
        self.clock = self.auto_hides.then(|| {
            let wait = wait + self.retention;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update_in(cx, |this, window, cx| {
                    if !this.on_hold(window.mouse_position()) {
                        this.schedule_hide(cx);
                    }
                })
                .ok();
            })
        });
        cx.notify();
    }

    /// `scheduleHide`.
    pub fn schedule_hide(&mut self, cx: &mut Context<Self>) {
        self.clock = None;
        self.fade.set(false, Instant::now());
        cx.notify();
    }

    /// `hideImmediately`.
    pub fn hide_immediately(&mut self, cx: &mut Context<Self>) {
        self.clock = None;
        self.fade.set_immediately(false);
        cx.notify();
    }

    /// Escape in what it is on: it goes, and doesn't come back while the mouse stays where it was.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.visible() {
            self.ignored = Some(self.bounds);
        }
        self.hide_immediately(cx);
    }

    /// The mouse moves over what it is on.
    fn mouse_moved(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.ignored = self.ignored.filter(|ignored| ignored.contains(&position));
        if self.auto_hides && self.ignored.is_none() {
            self.schedule_show(window, cx);
        }
    }

    /// `isComponentOnHold`: the mouse is over it or the gap around it.
    fn on_hold(&self, mouse: Point<Pixels>) -> bool {
        self.bounds.dilate(px(GAP)).contains(&mouse)
    }
}

impl Render for FloatingToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let opacity = self.still.unwrap_or_else(|| self.fade.value(now));
        if self.still.is_none() && !self.fade.remaining(now).is_zero() {
            window.request_animation_frame();
        }
        if !self.visible() {
            return div();
        }
        let toolbar = (self.content)(window, cx).layout(ToolbarLayout::OneLine).no_room_for_arrow();
        let theme = cx.theme();
        let size = toolbar.preferred_size(theme);
        let background = self.background.unwrap_or_else(|| theme.color_or("Toolbar.Floating.background", 0x454A4D));
        let this = cx.weak_entity();
        let measure = canvas(move |bounds, _, cx| _ = this.update(cx, |this, _| this.bounds = bounds), |_, _, _, _| {});
        let behind = div().absolute().size_full().rounded(px(ARC / 2.)).bg(background.opacity(opacity * self.background_alpha));
        div()
            .relative()
            .flex_none()
            .w(px(size.width))
            .h(px(size.height))
            // What it is on doesn't hear of the mouse over it.
            .occlude()
            .child(measure.absolute().size_full())
            .child(behind)
            .child(div().relative().size_full().opacity(opacity).child(toolbar))
    }
}

/// `content` with toolbars at its top right that show as the mouse moves over it (`EditorFloatingToolbar`), `right` from its
/// edge where it has a scroll bar. Where Escape is an action of `content`, that has to tell them of it ([`FloatingToolbar::escape`]).
pub fn with_floating_toolbars(content: impl IntoElement, toolbars: Vec<Entity<FloatingToolbar>>, right: f32) -> impl IntoElement {
    let (moved, pressed) = (toolbars.clone(), toolbars.clone());
    let row = div().absolute().top(px(OFFSET + GAP)).right(px(right + OFFSET + GAP)).flex().gap(px(GAP)).children(toolbars);
    div()
        .relative()
        .size_full()
        .on_mouse_move(move |event: &MouseMoveEvent, window, cx| {
            for toolbar in &moved {
                toolbar.update(cx, |toolbar, cx| toolbar.mouse_moved(event.position, window, cx));
            }
        })
        .on_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                pressed.iter().for_each(|toolbar| toolbar.update(cx, |toolbar, cx| toolbar.escape(cx)));
            }
        })
        .child(content)
        .child(row)
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Modifiers, TestAppContext, point, size};

    use super::*;
    use crate::ActionButton;

    struct Pane(Entity<FloatingToolbar>, gpui::FocusHandle);

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            with_floating_toolbars(div().size_full().track_focus(&self.1), vec![self.0.clone()], 0.)
        }
    }

    #[gpui::test]
    fn comes_with_the_mouse_and_goes_by_itself(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (view, mut cx) = cx.add_window_view(|_, cx| {
            let content =
                |_: &mut Window, _: &mut App| ActionToolbar::new("bar").button(ActionButton::new("one", "expui/general/refresh.svg"));
            Pane(cx.new(|_| FloatingToolbar::new(content).auto_hides()), cx.focus_handle())
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(400.), px(200.)));
        let toolbar = view.read_with(cx, |view, _| view.0.clone());
        let visible = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            toolbar.read_with(cx, |toolbar, _| (toolbar.fade.shown(), toolbar.clock.is_some()))
        };
        let mut to =
            |x: f32, y: f32, cx: &mut gpui::VisualTestContext| cx.simulate_mouse_move(point(px(x), px(y)), None, Modifiers::default());
        assert_eq!(visible(cx), (false, false));
        to(50., 100., cx);
        assert_eq!(visible(cx), (true, true));
        // 40 from the top and the right.
        let bounds = toolbar.read_with(cx, |toolbar, _| toolbar.bounds);
        assert_eq!((bounds.right(), bounds.top(), bounds.size), (px(360.), px(40.), size(px(40.), px(34.))));
        // It goes once it was there for a while,
        cx.advance_clock(RETENTION);
        assert_eq!(visible(cx), (true, true));
        cx.advance_clock(TIMES.showing);
        assert_eq!(visible(cx), (false, false));
        // but not with the mouse beside it, whether or not it was asked to stay.
        to(50., 100., cx);
        to(330., 50., cx);
        cx.advance_clock(RETENTION + TIMES.showing);
        assert_eq!(visible(cx).0, true);
        // Escape hides it at once, and the mouse has to leave where it was before it comes back.
        to(350., 50., cx);
        view.update_in(cx, |view, window, cx| window.focus(&view.1, cx));
        cx.simulate_keystrokes("escape");
        assert_eq!(visible(cx), (false, false));
        assert!(!toolbar.read_with(cx, |toolbar, _| toolbar.visible()));
        to(352., 52., cx);
        assert_eq!(visible(cx), (false, false));
        to(200., 100., cx);
        assert_eq!(visible(cx), (true, true));
    }
}
