// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/IdeTooltipManager.kt
// - platform/platform-impl/src/com/intellij/ide/IdeTooltip.java
// - platform/platform-impl/src/com/intellij/ui/BalloonImpl.java
// - platform/util/ui/src/com/intellij/ui/ScreenUtil.java

//! A component's custom tooltip (`IdeTooltip` shown by `IdeTooltipManager`): a balloon in the
//! frame pointing at the mouse, shown once the mouse rests, kept while the mouse moves toward it
//! and hidden a moment after it moves away. The owning view keeps an [`IdeTooltips`], asks it to
//! show or hide as the mouse moves, and renders what it shows with [`IdeTooltips::render`].

use std::time::Duration;

use gpui::{AnyElement, App, Context, IntoElement as _, ParentElement as _, Pixels, Point, Styled as _, Window, div, px};

use crate::balloon::{self, BalloonStyle, Placement, Position};
use crate::html::{self, HtmlStyle};
use crate::wrapped_text::{self, Line, Run, WrappedText};

/// registry.properties: `ide.tooltip.initialDelay`, `ide.tooltip.initialReshowDelay`,
/// `ide.tooltip.reshowDelay`, `ide.tooltip.autoDismissDeadZone` and `ide.tooltip.animationCycle`.
const INITIAL_DELAY: Duration = Duration::from_millis(1200);
const INITIAL_RESHOW_DELAY: Duration = Duration::from_millis(500);
const RESHOW_DELAY: Duration = Duration::from_millis(500);
pub(crate) const AUTO_DISMISS_DEAD_ZONE: Duration = Duration::from_millis(300);
const ANIMATION_CYCLE: Duration = Duration::from_millis(150);

/// A tooltip's text as `IdeTooltipManager.initPane` lays it out for a component's (`HintHint.setAwtTooltip`): simple HTML, on
/// lines of its own only where it is wider than most of the window.
pub struct TipText {
    runs: Vec<Run>,
    lines: Vec<Line>,
    width: f32,
    /// The room after the text.
    after: f32,
}

impl TipText {
    /// `IdeTooltip.myComponentBorder`: the space at the top, left, bottom and right.
    const BORDER: (f32, f32, f32, f32) = (1., 3., 2., 3.);

    pub fn new(html: &str, window: &Window, cx: &App) -> Self {
        /// `LimitedWidthJBHtmlPane.getPreferredSize`.
        const WIDEST: f32 = 0.8;
        let widest = (f32::from(window.viewport_size().width) * WIDEST).trunc();
        let runs = Self::runs(html, cx);
        let width = wrapped_text::natural_width(&runs, crate::ActiveTheme::theme(cx).ui_font_size, window, cx).min(widest);
        // `BasicTextUI.getPreferredSize` adds the caret's width to the text's.
        Self::laid_out(runs, width, crate::text_metrics::TEXT_PANE_CARET_WIDTH, window, cx)
    }

    /// A label's text of a width of its own ("<div style='width: …'>").
    pub fn with_width(html: &str, width: f32, window: &Window, cx: &App) -> Self {
        Self::laid_out(Self::runs(html, cx), width, 0., window, cx)
    }

    fn runs(html: &str, cx: &App) -> Vec<Run> {
        let theme = crate::ActiveTheme::theme(cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let style = HtmlStyle {
            bold: font.clone().bold(),
            font,
            color: theme.color_or("ToolTip.foreground", 0xBFBFBF),
            link: theme.color_or("Link.activeForeground", 0x548AF7),
        };
        html::runs(html, &style).into_iter().map(|part| part.run).collect()
    }

    fn laid_out(runs: Vec<Run>, width: f32, after: f32, window: &Window, cx: &App) -> Self {
        let lines = wrapped_text::layout(&runs, width, crate::ActiveTheme::theme(cx).ui_font_size, false, window, cx);
        Self { runs, lines, width, after }
    }

    /// The content's size, for [`IdeTooltips::show_with`].
    pub fn size(&self) -> (f32, f32) {
        let (top, left, bottom, right) = Self::BORDER;
        (self.width + self.after + left + right, wrapped_text::height(&self.lines) + top + bottom)
    }

    pub fn render(self, cx: &App) -> AnyElement {
        let (width, height) = self.size();
        let (top, left, ..) = Self::BORDER;
        let size = crate::ActiveTheme::theme(cx).ui_font_size;
        let text = WrappedText::new(self.runs, self.width, size).laid_out(self.lines);
        div().w(px(width)).h(px(height)).pt(px(top)).pl(px(left)).child(text).into_any_element()
    }
}

/// How a tooltip looks and where it is from its point.
#[derive(Clone, Copy)]
pub struct TooltipLook {
    pub style: BalloonStyle,
    pub position: Position,
}

impl TooltipLook {
    /// A component's custom tooltip, below its point.
    fn custom(cx: &App) -> Self {
        Self { style: BalloonStyle::tooltip(crate::ActiveTheme::theme(cx)), position: Position::Below }
    }

    /// The same at the right of its point.
    pub fn at_right(cx: &App) -> Self {
        Self { position: Position::AtRight, ..Self::custom(cx) }
    }
}

struct Shown {
    /// What the owner shows, as it last asked.
    key: u64,
    look: TooltipLook,
    point: (f32, f32),
    content: (f32, f32),
    placement: Placement,
    opacity: f32,
    hiding: bool,
}

/// `IdeTooltipManager`'s state for one owner.
pub struct IdeTooltips {
    shown: Option<Shown>,
    /// `showDelay`: a first tooltip waits `INITIAL_DELAY`, one soon after another hid
    /// `INITIAL_RESHOW_DELAY`.
    show_delay: bool,
    /// Bumped by each request, so that a later one replaces a pending one (`collectLatest`).
    show_request: u64,
    hide_request: u64,
    fade: u64,
    /// The mouse's last point (`BalloonImpl.myPrevMousePoint`).
    previous: Option<(f32, f32)>,
}

impl Default for IdeTooltips {
    fn default() -> Self {
        Self { shown: None, show_delay: true, show_request: 0, hide_request: 0, fade: 0, previous: None }
    }
}

impl IdeTooltips {
    /// Whether a tooltip shows (`hasCurrent`).
    pub fn has_current(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.hiding)
    }

    /// Whether the tooltip showing has faded in (`wasFadedIn`).
    pub fn faded_in(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.hiding && shown.opacity >= 1.)
    }

    /// `IdeTooltipManager.eventDispatched` for a mouse move over the owner, which defines no
    /// tooltip text there (`isTooltipDefined`): a tooltip that has faded in hides at once
    /// (`maybeShowFor`'s `hideCurrent(null)`); one still fading in stays only while the mouse is
    /// over it or heads toward it; a pending show is dropped. The owner then asks again.
    pub fn owner_mouse_moved<V: 'static>(
        &mut self,
        mouse: Point<Pixels>,
        this: fn(&mut V) -> &mut IdeTooltips,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if self.faded_in() {
            self.hide_now(true, this, window, cx);
        } else {
            self.mouse_moved_away(mouse, this, window, cx);
        }
    }

    /// The key of the tooltip showing.
    pub fn current(&self) -> Option<u64> {
        self.shown.as_ref().filter(|shown| !shown.hiding).map(|shown| shown.key)
    }

    /// `IdeTooltipManager.show(tooltip, now = false)`: after the delay, the tooltip `key` with
    /// content of `content` size shows below `point` (in the window), or the one showing moves
    /// there; the request replaces a pending one and cancels a pending hide. `this` is the owner's
    /// tooltips, reached from the owner.
    pub fn show<V: 'static>(
        &mut self,
        key: u64,
        point: Point<Pixels>,
        content: (f32, f32),
        this: fn(&mut V) -> &mut IdeTooltips,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.show_with(key, point, content, TooltipLook::custom, this, window, cx);
    }

    /// [`Self::show`] with a look of the owner's.
    #[allow(clippy::too_many_arguments)]
    pub fn show_with<V: 'static>(
        &mut self,
        key: u64,
        point: Point<Pixels>,
        content: (f32, f32),
        look: fn(&App) -> TooltipLook,
        this: fn(&mut V) -> &mut IdeTooltips,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.hide_request += 1;
        self.show_request += 1;
        let request = self.show_request;
        let delay = if self.show_delay { INITIAL_DELAY } else { INITIAL_RESHOW_DELAY };
        let point = (f32::from(point.x), f32::from(point.y));
        after(delay, window, cx, move |view, window, cx| {
            let tooltips = this(view);
            if tooltips.show_request == request {
                let look = look(cx);
                tooltips.do_show(key, point, content, look, window, this, cx);
            }
        });
    }

    /// A hint of the owner's shown at once (`LightweightHint.show` with `HintHint.setShowImmediately`), or the one showing with
    /// another place and size (`LightweightHint.setLocation`).
    #[allow(clippy::too_many_arguments)]
    pub fn show_hint<V: 'static>(
        &mut self,
        key: u64,
        point: Point<Pixels>,
        content: (f32, f32),
        look: TooltipLook,
        this: fn(&mut V) -> &mut IdeTooltips,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.keep();
        self.show_request += 1;
        if let Some(shown) = self.shown.as_mut() {
            if shown.key == key {
                shown.content = content;
            } else {
                self.shown = None;
            }
        }
        self.do_show(key, (f32::from(point.x), f32::from(point.y)), content, look, window, this, cx);
    }

    /// `doShow`: the balloon placed for the point; a new one fades in, the one showing moves.
    #[allow(clippy::too_many_arguments)]
    fn do_show<V: 'static>(
        &mut self,
        key: u64,
        point: (f32, f32),
        content: (f32, f32),
        look: TooltipLook,
        window: &mut Window,
        this: fn(&mut V) -> &mut IdeTooltips,
        cx: &mut Context<V>,
    ) {
        let pane = balloon::Pane::of(window, cx);
        let placement = balloon::place(&look.style, content, point, look.position, pane);
        // `doShow` for the component already showing a tooltip moves its balloon
        // (`balloon.show(point)`), which keeps the content it was made with.
        if let Some(shown) = self.shown.as_mut().filter(|shown| !shown.hiding) {
            shown.point = point;
            shown.placement = balloon::place(&shown.look.style, shown.content, point, shown.look.position, pane);
            cx.notify();
            return;
        }
        self.shown = Some(Shown { key, look, point, content, placement, opacity: 0., hiding: false });
        self.previous = None;
        self.animate(true, this, cx);
        cx.notify();
    }

    /// Whether a point is on the balloon of the tooltip showing, which hides what is under it from the mouse.
    pub fn is_under(&self, at: Point<Pixels>) -> bool {
        let shown = self.shown.as_ref().filter(|shown| !shown.hiding);
        shown.is_some_and(|shown| shown.placement.contains(&shown.look.style, (f32::from(at.x), f32::from(at.y))))
    }

    /// The tooltip showing stays (`cancelAutoHide`).
    pub fn keep(&mut self) {
        self.hide_request += 1;
    }

    /// `hideCurrent` for a mouse move to `mouse` (in the window) away from where the tooltip
    /// shows: a pending show is dropped; the tooltip stays while the mouse is over it (its
    /// shadow too) or moves toward it, and otherwise hides after `AUTO_DISMISS_DEAD_ZONE`.
    pub fn mouse_moved_away<V: 'static>(
        &mut self,
        mouse: Point<Pixels>,
        this: fn(&mut V) -> &mut IdeTooltips,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.show_request += 1;
        let Some(shown) = self.shown.as_ref().filter(|shown| !shown.hiding) else { return };
        let mouse = (f32::from(mouse.x), f32::from(mouse.y));
        let bounds = shown.placement.component_bounds(&shown.look.style);
        let inside = contains(bounds, mouse);
        // `isMovingForward`, which remembers the point.
        let forward = is_movement_towards(self.previous, mouse, bounds);
        self.previous = Some(mouse);
        if inside || forward {
            self.hide_request += 1;
            return;
        }
        self.hide_request += 1;
        let request = self.hide_request;
        after(AUTO_DISMISS_DEAD_ZONE, window, cx, move |view, window, cx| {
            let tooltips = this(view);
            if tooltips.hide_request == request {
                tooltips.hide_now(true, this, window, cx);
            }
        });
    }

    /// `hideCurrentNow`: the tooltip fades out (or goes at once without `animate`, as when the
    /// mouse leaves its owner), and the next one shows sooner for a moment.
    pub fn hide_now<V: 'static>(&mut self, animate: bool, this: fn(&mut V) -> &mut IdeTooltips, window: &mut Window, cx: &mut Context<V>) {
        self.show_request += 1;
        self.hide_request += 1;
        let Some(shown) = self.shown.as_mut().filter(|shown| !shown.hiding) else { return };
        shown.hiding = true;
        self.show_delay = false;
        after(RESHOW_DELAY, window, cx, move |view, _, _| this(view).show_delay = true);
        if animate {
            self.animate(false, this, cx);
        } else {
            self.fade += 1;
            self.shown = None;
            cx.notify();
        }
    }

    /// `BalloonImpl.runAnimation`: the balloon's alpha over `ANIMATION_CYCLE`.
    fn animate<V: 'static>(&mut self, fade_in: bool, this: fn(&mut V) -> &mut IdeTooltips, cx: &mut Context<V>) {
        self.fade += 1;
        let fade = self.fade;
        balloon::fade(ANIMATION_CYCLE, cx, move |view, progress, cx| {
            let tooltips = this(view);
            if tooltips.fade != fade {
                return false;
            }
            if let Some(shown) = tooltips.shown.as_mut() {
                shown.opacity = if fade_in { progress } else { 1. - progress };
            }
            if !fade_in && progress >= 1. {
                tooltips.shown = None;
            }
            cx.notify();
            true
        })
        .detach();
    }

    /// The key of the tooltip painted, while it fades out too, for its content.
    pub fn painted(&self) -> Option<u64> {
        self.shown.as_ref().map(|shown| shown.key)
    }

    /// The tooltip painted, with `content` (the painted key's), as a balloon in the frame.
    pub fn render(&self, content: AnyElement, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let shown = self.shown.as_ref()?;
        Some(balloon::render(&shown.look.style, &shown.placement, shown.opacity, content, window, cx))
    }
}

pub(crate) fn contains((x, y, w, h): (f32, f32, f32, f32), (px, py): (f32, f32)) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

/// `ScreenUtil.isMovementTowards`: whether the move from `previous` to `location` heads into
/// `bounds`.
pub(crate) fn is_movement_towards(previous: Option<(f32, f32)>, location: (f32, f32), bounds: (f32, f32, f32, f32)) -> bool {
    let Some(previous) = previous.filter(|previous| *previous != location) else { return true };
    if contains(bounds, location) {
        return true;
    }
    let (bx, by, bw, bh) = bounds;
    let dx = previous.0 - location.0;
    let dy = previous.1 - location.1;
    if dx > 0. && bx >= previous.0 || dx < 0. && bx + bw <= previous.0 || dy < 0. && by + bh <= previous.1 || dy > 0. && by >= previous.1 {
        return false;
    }
    if dx == 0. {
        return location.0 >= bx && location.0 < bx + bw && ((dy > 0.) ^ (by > location.1));
    }
    if dy == 0. {
        return location.1 >= by && location.1 < by + bh && ((dx > 0.) ^ (bx > location.0));
    }
    let a = dy / dx;
    let b = location.1 - a * location.0;
    let within_y = |y: f32| y >= by && y < by + bh;
    let within_x = |x: f32| x >= bx && x < bx + bw;
    within_y(a * bx + b) || within_y(a * (bx + bw) + b) || within_x((by - b) / a) || within_x((by + bh - b) / a)
}

/// Runs `f` on the view after `delay`, in its window.
fn after<V: 'static>(
    delay: Duration,
    window: &mut Window,
    cx: &mut Context<V>,
    f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    cx.spawn_in(window, async move |view, cx| {
        cx.background_executor().timer(delay).await;
        view.update_in(cx, |view, window, cx| f(view, window, cx)).ok();
    })
    .detach();
}
