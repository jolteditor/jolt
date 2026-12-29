// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/DefaultScrollBarUI.kt
// - platform/platform-api/src/com/intellij/ui/components/JBScrollPane.java
// - platform/platform-api/src/com/intellij/ui/components/MacScrollBarUI.kt
// - platform/platform-api/src/com/intellij/ui/components/ScrollBarPainter.java
// - platform/platform-api/src/com/intellij/ui/components/ScrollBarAnimationBehavior.kt
// - platform/platform-api/src/com/intellij/ui/components/TwoWayAnimator.kt
// - platform/util/ui/src/com/intellij/ui/MixedColorProducer.java
// - platform/platform-api/src/com/intellij/ui/components/TabsScrollBar.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/ScrollableSingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/components/TabMacScrollBarUI.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt
// - platform/platform-impl/src/com/intellij/ui/stripe/Updater.java

//! macOS scroll bars (`MacScrollBarUI`), in the style the system prefers (`NSScroller`):
//! - overlay (a non-opaque `JBScrollBar`): an 11px thumb over the content that appears when it
//!   scrolls and fades out 700ms later, widening to 14px with a faint track while hovered;
//! - legacy (opaque, as with "Show scroll bars: Always" or a mouse attached): a 14px bar beside the
//!   content whose 10px thumb always shows and brightens while hovered.
//!
//! The owner places the bar along the right or bottom edge (`JBScrollPane.Layout`), leaving room for
//! it in the legacy style, tells it the scrolled range each frame, and is asked to scroll when the
//! bar is dragged or clicked.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, BorderStyle, Bounds, Context, DispatchPhase, Entity, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled, Window, canvas, div, point, px, quad, size,
};
use jolt_theme::Color;

use crate::error_stripe::ErrorStripes;
use crate::{ActiveTheme, Theme, hsla};

pub mod held;
use held::{Held, HeldBar, Parts};

/// `MacScrollBarUI`'s thickness: 14, and 11 for a collapsed overlay track.
pub const THICKNESS: Pixels = px(14.);
/// `UIUtil.getScrollBarWidth`: the look and feel's `ScrollBar.width` (Aqua's, or Metal's under `IdeaLaf`), more than the bar has.
pub const LAF_WIDTH: f32 = if cfg!(target_os = "macos") { 16. } else { 17. };

/// `ScrollPaneLayout.minimumLayoutSize` for a scroll pane whose scroll bars show as needed,
/// `border` wide on each side, with a column header or not: along each axis the viewport's least
/// size (`ViewportLayout`, 4; the header's viewport adds its own), at least a scroll bar's least
/// length (`JScrollBar.getMinimumSize`, 5), and the other scroll bar's thickness.
pub fn scroll_pane_minimum_size(border: f32, column_header: bool) -> (f32, f32) {
    const VIEWPORT_MINIMUM: f32 = 4.;
    const SCROLL_BAR_MINIMUM_LENGTH: f32 = 5.;
    let thickness = f32::from(THICKNESS);
    let header = if column_header { VIEWPORT_MINIMUM } else { 0. };
    (2. * border + VIEWPORT_MINIMUM + thickness, (2. * border + VIEWPORT_MINIMUM + header).max(SCROLL_BAR_MINIMUM_LENGTH) + thickness)
}
const THICKNESS_MIN: f32 = 11.;

/// `ScrollableContentBorder`: the color of the pixel along the top of a scroll pane, a line while the content is scrolled.
pub fn content_border(is_scrolled: bool, theme: &Theme) -> gpui::Hsla {
    if is_scrolled { theme.color_or("Borders.color", 0x323232) } else { gpui::transparent_black() }
}

/// A scroll pane's content inside the look and feel's border (`DarculaScrollPaneBorder`: `JBColor.border()` in a `drawRect` with
/// the default stroke).
pub fn pane_border(content: impl IntoElement, window: &Window, cx: &App) -> gpui::Div {
    let border = cx.theme().color_or("Borders.color", 0x2B2D30);
    div()
        .relative()
        .size_full()
        .child(div().size_full().p(px(1.)).child(content))
        .children(crate::java2d::RectOutline::new(window.scale_factor()).elements(border))
}

/// The scroll bar style the system prefers (`MacScrollbarStyle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Overlay,
    Legacy,
}

struct CurrentStyle {
    style: Style,
    /// Whether a click beside the thumb brings it there.
    jumps: bool,
    /// Whether it stays, whatever the system prefers.
    fixed: bool,
}

impl gpui::Global for CurrentStyle {}

/// The current style.
pub fn style(cx: &App) -> Style {
    cx.try_global::<CurrentStyle>().map_or(Style::Overlay, |current| current.style)
}

/// Whether a click beside the thumb jumps to that spot rather than to the next page (`MacScrollBarUI.Behavior`), as set in macOS.
pub fn jumps_to_spot(cx: &App) -> bool {
    cx.try_global::<CurrentStyle>().is_some_and(|current| current.jumps)
}

/// Follows the system's scroll bar style (`MacScrollBarUI.CURRENT_STYLE`), which changes when a
/// mouse is attached or the setting changes, and what a click beside the thumb does (`CURRENT_BEHAVIOR`).
pub fn watch_style(cx: &mut App) {
    // `JOLT_SCROLLBAR_STYLE=legacy|overlay` fixes the style, for development.
    let forced = match std::env::var("JOLT_SCROLLBAR_STYLE").as_deref() {
        Ok("legacy") => Some(Style::Legacy),
        Ok("overlay") => Some(Style::Overlay),
        _ => None,
    };
    if let Some(style) = forced {
        cx.set_global(CurrentStyle { style, jumps: prefers_jumps(), fixed: true });
        return;
    }
    cx.set_global(CurrentStyle { style: preferred_style(), jumps: prefers_jumps(), fixed: false });
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let fixed = cx.update(|cx| {
                if cx.global::<CurrentStyle>().fixed {
                    return true;
                }
                let (style, jumps) = (preferred_style(), prefers_jumps());
                if style != self::style(cx) || jumps != jumps_to_spot(cx) {
                    cx.set_global(CurrentStyle { style, jumps, fixed: false });
                    cx.refresh_windows();
                }
                false
            });
            if fixed {
                break;
            }
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn preferred_style() -> Style {
    use objc2_app_kit::{NSScroller, NSScrollerStyle};
    let Some(main_thread) = objc2::MainThreadMarker::new() else { return Style::Overlay };
    if NSScroller::preferredScrollerStyle(main_thread) == NSScrollerStyle::Legacy { Style::Legacy } else { Style::Overlay }
}

#[cfg(not(target_os = "macos"))]
fn preferred_style() -> Style {
    Style::Legacy
}

/// "Click in the scroll bar to: Jump to the spot that's clicked" (`MacScrollbarPreferences.isJumpToSpot`).
#[cfg(target_os = "macos")]
fn prefers_jumps() -> bool {
    use objc2_foundation::{NSString, NSUserDefaults};
    NSUserDefaults::standardUserDefaults().boolForKey(&NSString::from_str("AppleScrollerPagingBehavior"))
}

#[cfg(not(target_os = "macos"))]
fn prefers_jumps() -> bool {
    false
}

/// Has every bar in a test look and behave in `style`, whatever the system prefers.
#[cfg(test)]
pub(crate) fn fix_style(style: Style, cx: &mut App) {
    cx.set_global(CurrentStyle { style, jumps: false, fixed: true });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

/// The scroll model (`BoundedRangeModel`): content length, visible length and offset along the axis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollRange {
    pub content: Pixels,
    pub viewport: Pixels,
    pub offset: Pixels,
}

impl ScrollRange {
    pub fn max_offset(&self) -> Pixels {
        (self.content - self.viewport).max(px(0.))
    }
}

pub type ScrollTo = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

/// A scroll bar. The owner keeps it as a child view and writes the range into [`Scrollbar::range`]
/// before the bar paints (for example while painting its content).
pub struct Scrollbar {
    tabs: bool,
    /// `JBThinOverlappingScrollBar`: shown on request as the tabs' bar is, in the usual colors, and as thick at all times.
    thin: bool,
    axis: Axis,
    range: Rc<Cell<ScrollRange>>,
    scroll_to: ScrollTo,
    /// Read colors from the editor color scheme (`ColorKey.FUNCTION_KEY` of editor scroll bars).
    scheme_colors: bool,
    /// The scheme of these colors, if not the editors'.
    scheme: Option<std::sync::Arc<jolt_theme::EditorColorsScheme>>,
    track: TwoWayAnimator,
    thumb: TwoWayAnimator,
    track_hovered: bool,
    hide_requests: usize,
    held: Held,
    /// The offset and track bounds at the last paint, to notice moves as `updateThumbBounds` does.
    last: Rc<Cell<(Pixels, Bounds<Pixels>)>>,
    /// The modality the bar was made in (`ModalityState.defaultModalityState`, which
    /// `MacScrollBarAnimationBehavior` hides the thumb in): while a dialog over it is open, the
    /// thumb stays shown.
    modality: usize,
    stripes: Option<Stripes>,
}

/// The marks in a bar's track (`JBScrollBar.TRACK`, as `Updater` sets it), and what a click on one does.
struct Stripes {
    marks: Rc<ErrorStripes>,
    select: Rc<SelectStripe>,
    /// Whether the mouse is over a mark, which has the hand for its cursor.
    is_over_mark: bool,
    /// Where a mouse button went down on the bar: a click is one released at the same place.
    pressed: Option<Point<Pixels>>,
}

type SelectStripe = dyn Fn(usize, &mut Window, &mut App);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Track,
    Thumb,
}

impl Scrollbar {
    pub fn new(axis: Axis, scheme_colors: bool, scroll_to: impl Fn(Pixels, &mut Window, &mut App) + 'static) -> Self {
        Self {
            axis,
            tabs: false,
            thin: false,
            range: Rc::new(Cell::new(ScrollRange::default())),
            scroll_to: Rc::new(scroll_to),
            scheme_colors,
            scheme: None,
            // `ScrollBarPainter`: 11 frames, forward after 150ms over 125ms, backward after 300ms over 125ms.
            track: TwoWayAnimator::new(150, 125, 300, 125),
            thumb: TwoWayAnimator::new(150, 125, 300, 125),
            track_hovered: false,
            hide_requests: 0,
            held: Held::default(),
            last: Rc::new(Cell::new((px(-1.), Bounds::default()))),
            modality: crate::dialog::modal_dialogs(),
            stripes: None,
        }
    }

    /// Marks in the track for the rows of what the bar scrolls. A click on one calls `select` with its row.
    pub fn set_error_stripes(&mut self, marks: ErrorStripes, select: Rc<SelectStripe>, cx: &mut Context<Self>) {
        match &mut self.stripes {
            Some(stripes) if *stripes.marks == marks => return,
            Some(stripes) => (stripes.marks, stripes.select) = (Rc::new(marks), select),
            None => self.stripes = Some(Stripes { marks: Rc::new(marks), select, is_over_mark: false, pressed: None }),
        }
        cx.notify();
    }

    /// The row whose mark is at `position`.
    fn marked_at(&self, position: Point<Pixels>, track: Bounds<Pixels>, cx: &App) -> Option<usize> {
        let y = f32::from(position.y - track.origin.y).floor() as i32;
        self.stripes.as_ref()?.marks.marked_at(y, f32::from(track.size.height) as i32, cx)
    }

    /// Where the owner writes the scrolled range.
    pub fn set_scheme(&mut self, scheme: std::sync::Arc<jolt_theme::EditorColorsScheme>, cx: &mut Context<Self>) {
        self.scheme = Some(scheme);
        cx.notify();
    }

    pub fn range(&self) -> Rc<Cell<ScrollRange>> {
        self.range.clone()
    }

    /// `JScrollBar.getValueIsAdjusting`: whether the thumb is being dragged.
    pub fn is_adjusting(&self) -> bool {
        self.held.is_dragging()
    }

    /// `MacScrollBarAnimationBehavior.onThumbMove`: the content moved, so show the thumb at once
    /// and hide it 700ms after the last move unless the pointer is over the track. The hide runs in
    /// the modality the bar was made in, so it waits while a modal dialog opened since is open: a
    /// dialog's own bars, made before it went modal, keep their thumb until it closes.
    pub fn thumb_moved(&mut self, cx: &mut Context<Self>) {
        if self.tabs || style(cx) == Style::Legacy {
            return;
        }
        if !self.track_hovered && self.thumb.value() == 0. {
            self.track.rewind(false);
        }
        self.thumb.rewind(true);
        self.thumb.epoch += 1;
        self.hide_requests += 1;
        let request = self.hide_requests;
        let hide = !self.track_hovered;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let modality = this.read_with(cx, |this, _| this.modality).unwrap_or(0);
            while crate::dialog::modal_dialogs() > modality {
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            this.update(cx, |this, cx| {
                if this.hide_requests == request && hide {
                    this.animate(Which::Thumb, false, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The pointer moved somewhere over the scroll pane: a shown thumb stays shown
    /// (`MacScrollBarUI.MOVEMENT_LISTENER`).
    pub fn pane_mouse_moved(&mut self, cx: &mut Context<Self>) {
        if self.thumb.value() > 0. {
            self.thumb_moved(cx);
        }
    }

    /// `MacScrollBarAnimationBehavior.onTrackHover`.
    fn track_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.track_hovered == hovered {
            return;
        }
        self.track_hovered = hovered;
        if self.tabs {
            cx.notify();
            return;
        }
        if style(cx) == Style::Legacy {
            self.animate(Which::Track, hovered, cx);
            self.animate(Which::Thumb, hovered, cx);
        } else if hovered {
            self.animate(Which::Track, true, cx);
        } else {
            self.animate(Which::Thumb, false, cx);
        }
    }

    fn animator(&mut self, which: Which) -> &mut TwoWayAnimator {
        match which {
            Which::Track => &mut self.track,
            Which::Thumb => &mut self.thumb,
        }
    }

    /// `TwoWayAnimator.start`: from rest, after the pause; reversing midway, at once; at the end
    /// already, nothing (and any pending start is dropped).
    fn animate(&mut self, which: Which, forward: bool, cx: &mut Context<Self>) {
        let animator = self.animator(which);
        animator.epoch += 1;
        let epoch = animator.epoch;
        let (at_start, at_end) =
            if forward { (animator.frame == 0, animator.frame == MAX_FRAME) } else { (animator.frame == MAX_FRAME, animator.frame == 0) };
        if at_end {
            return;
        }
        let (pause, duration) = if forward {
            (animator.pause_forward, animator.duration_forward)
        } else {
            (animator.pause_backward, animator.duration_backward)
        };
        let pause = if at_start { pause } else { 0 };
        let step = Duration::from_millis(duration / FRAMES as u64);
        cx.spawn(async move |this, cx| {
            if pause > 0 {
                cx.background_executor().timer(Duration::from_millis(pause)).await;
            }
            loop {
                let more = this
                    .update(cx, |this, cx| {
                        let animator = this.animator(which);
                        if animator.epoch != epoch {
                            return false;
                        }
                        if forward {
                            animator.frame = (animator.frame + 1).min(MAX_FRAME);
                        } else {
                            animator.frame = animator.frame.saturating_sub(1);
                        }
                        cx.notify();
                        if forward { animator.frame < MAX_FRAME } else { animator.frame > 0 }
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
                cx.background_executor().timer(step).await;
            }
        })
        .detach();
    }

    /// `isTrackClickable`: always for an opaque bar, while hovered and shown for an overlay one.
    fn track_clickable(&self, style: Style) -> bool {
        style == Style::Legacy || (self.track.value() > 0. && self.thumb.value() > 0.)
    }

    /// Whether its pane leaves the bar out, as there is nothing to scroll to (`VERTICAL_SCROLLBAR_AS_NEEDED`): what
    /// it would lie over has the mouse. An editor always has its vertical one
    /// (`EditorImpl`'s `VERTICAL_SCROLLBAR_ALWAYS`).
    fn is_left_out(&self) -> bool {
        self.range.get().max_offset() <= px(0.) && !self.is_always_there()
    }

    fn is_always_there(&self) -> bool {
        self.scheme_colors && self.axis == Axis::Vertical
    }

    /// Whether a press at `position` is the bar's. One on a bar that doesn't show goes to the content under it
    /// (`passMouseEventThroughInvisibleScrollbar`).
    fn takes_press(&self, position: Point<Pixels>, geometry: &Geometry, cx: &App) -> bool {
        if self.is_left_out() || self.tabs && geometry.thumb.is_none() {
            return false;
        }
        let style = style(cx);
        let thumb_shown = style == Style::Legacy || self.thumb.value() > 0.;
        self.track_clickable(style) || thumb_shown && geometry.thumb.is_some_and(|thumb| thumb.contains(&position))
    }

    /// A place along the bar.
    fn along(&self, point: Point<Pixels>) -> f32 {
        f32::from(match self.axis {
            Axis::Vertical => point.y,
            Axis::Horizontal => point.x,
        })
    }

    /// `ScrollBarPainter`'s colors: the editor color scheme's for editor scroll bars, else the
    /// theme's, else the defaults; the `Transparent` keys for an overlay bar.
    fn colors(&self, theme: &Theme, style: Style) -> Colors {
        let color = |key: &str, light: u32, dark: u32| -> Hsla {
            let scheme = self.scheme.as_ref().unwrap_or_else(|| theme.editor_scheme());
            let from_scheme = if self.scheme_colors { scheme.color(key) } else { None };
            from_scheme.map(hsla).or_else(|| theme.color_opt(key)).unwrap_or_else(|| hsla(argb(if theme.is_dark() { dark } else { light })))
        };
        if self.tabs && !self.thin {
            let normal = color("Scrollbar.Tabs.ThumbColor", 0xFFABABAB, 0xFF434344);
            let (a, b) = if self.track_hovered {
                (normal, color("Scrollbar.Tabs.HoveredThumbColor", 0xFF7F7F7F, 0xFF535455))
            } else {
                (color("Scrollbar.Tabs.TransparentThumbColor", 0x00ABABAB, 0x00434344), normal)
            };
            return Colors {
                track: gpui::transparent_black(),
                track_hovered: gpui::transparent_black(),
                thumb: a,
                thumb_hovered: b,
                thumb_border: a,
                thumb_border_hovered: b,
            };
        }
        match style {
            Style::Overlay => Colors {
                track: color("ScrollBar.Mac.Transparent.trackColor", 0x00808080, 0x00808080),
                track_hovered: color("ScrollBar.Mac.Transparent.hoverTrackColor", 0x1A808080, 0x1A808080),
                thumb: color("ScrollBar.Mac.Transparent.thumbColor", 0x00000000, 0x00808080),
                thumb_hovered: color("ScrollBar.Mac.Transparent.hoverThumbColor", 0x80000000, 0x8C808080),
                thumb_border: color("ScrollBar.Mac.Transparent.thumbBorderColor", 0x00000000, 0x00262626),
                thumb_border_hovered: color("ScrollBar.Mac.Transparent.hoverThumbBorderColor", 0x80000000, 0x8C262626),
            },
            Style::Legacy => Colors {
                track: color("ScrollBar.Mac.trackColor", 0x00808080, 0x00808080),
                track_hovered: color("ScrollBar.Mac.hoverTrackColor", 0x00808080, 0x00808080),
                thumb: color("ScrollBar.Mac.thumbColor", 0x33000000, 0x59808080),
                thumb_hovered: color("ScrollBar.Mac.hoverThumbColor", 0x80000000, 0x8C808080),
                thumb_border: color("ScrollBar.Mac.thumbBorderColor", 0x33000000, 0x59262626),
                thumb_border_hovered: color("ScrollBar.Mac.hoverThumbBorderColor", 0x80000000, 0x8C262626),
            },
        }
    }

    /// Whether the bar takes room from the content: an opaque bar that has a thumb
    /// (`verticalScrollBarNeedsSpace` with an as-needed policy).
    pub fn takes_space(&self, cx: &App) -> bool {
        let range = self.range.get();
        style(cx) == Style::Legacy && range.content > range.viewport
    }
}

#[derive(Clone, Copy)]
struct Colors {
    track: Hsla,
    track_hovered: Hsla,
    thumb: Hsla,
    thumb_hovered: Hsla,
    thumb_border: Hsla,
    thumb_border_hovered: Hsla,
}

fn argb(value: u32) -> Color {
    Color::rgba((value >> 16) as u8, (value >> 8) as u8, value as u8, (value >> 24) as u8)
}

/// `MixedColorProducer.produce`: each ARGB channel moved `mixer` of the way, rounded.
fn mix(first: Hsla, second: Hsla, mixer: f32) -> Hsla {
    if mixer <= 0. {
        return first;
    }
    if mixer >= 1. {
        return second;
    }
    let (a, b) = (first.to_rgb(), second.to_rgb());
    let channel = |x: f32, y: f32| {
        let (x, y) = ((x * 255.).round(), (y * 255.).round());
        (x + (mixer * (y - x)).round()) / 255.
    };
    gpui::Rgba { r: channel(a.r, b.r), g: channel(a.g, b.g), b: channel(a.b, b.b), a: channel(a.a, b.a) }.into()
}

/// `DefaultScrollBarUI.convert`: `value` of `old_range` scaled to `new_range`, rounded.
fn convert(new_range: f32, value: f32, old_range: f32) -> f32 {
    (0.5 + new_range * value / old_range).floor()
}

const FRAMES: usize = 11;
const MAX_FRAME: usize = FRAMES - 1;

struct TwoWayAnimator {
    frame: usize,
    epoch: usize,
    pause_forward: u64,
    duration_forward: u64,
    pause_backward: u64,
    duration_backward: u64,
}

impl TwoWayAnimator {
    fn new(pause_forward: u64, duration_forward: u64, pause_backward: u64, duration_backward: u64) -> Self {
        Self { frame: 0, epoch: 0, pause_forward, duration_forward, pause_backward, duration_backward }
    }

    fn value(&self) -> f32 {
        self.frame as f32 / MAX_FRAME as f32
    }

    /// `rewind`: jump to an end, stopping any animation.
    fn rewind(&mut self, forward: bool) {
        self.epoch += 1;
        self.frame = if forward { MAX_FRAME } else { 0 };
    }
}

/// The track and thumb bounds (`DefaultScrollBarUI.paint` and `updateThumbBounds`).
#[derive(Clone, Copy)]
struct Geometry {
    track: Bounds<Pixels>,
    thumb: Option<Bounds<Pixels>>,
}

impl Geometry {
    fn new(bounds: Bounds<Pixels>, axis: Axis, range: ScrollRange, _track_frame: f32) -> Self {
        // The track is no thicker than the bar's thickness, against the far edge.
        let mut track = bounds;
        match axis {
            Axis::Vertical => {
                let excess = (track.size.width - THICKNESS).max(px(0.));
                track.origin.x += excess;
                track.size.width -= excess;
            }
            Axis::Horizontal => {
                let excess = (track.size.height - THICKNESS).max(px(0.));
                track.origin.y += excess;
                track.size.height -= excess;
            }
        }
        let content = f32::from(range.content);
        let extent = f32::from(range.viewport);
        let value = f32::from(range.offset);
        let track_len = f32::from(match axis {
            Axis::Vertical => track.size.height,
            Axis::Horizontal => track.size.width,
        });
        let thumb = (content > 0.).then(|| {
            let length = convert(track_len, extent, content).max(2. * f32::from(track.size.width.min(track.size.height)));
            (track_len > length).then(|| {
                let max = track_len - length;
                let pos = if value < content - extent { convert(max, value, content - extent) } else { max };
                let pos = pos.clamp(0., max);
                match axis {
                    Axis::Vertical => Bounds::new(point(track.origin.x, track.origin.y + px(pos)), size(track.size.width, px(length))),
                    Axis::Horizontal => Bounds::new(point(track.origin.x + px(pos), track.origin.y), size(px(length), track.size.height)),
                }
            })
        });
        Self { track, thumb: thumb.flatten() }
    }

    fn parts(&self, axis: Axis) -> Parts {
        let along = |bounds: Bounds<Pixels>| match axis {
            Axis::Vertical => (f32::from(bounds.origin.y), f32::from(bounds.size.height)),
            Axis::Horizontal => (f32::from(bounds.origin.x), f32::from(bounds.size.width)),
        };
        Parts { track: along(self.track), thumb: self.thumb.map(along) }
    }

    /// Whether the mouse is over what shows that it is: the thumb of a tabs' bar, the track of others.
    fn is_hovered(&self, mouse: Point<Pixels>, tabs: bool) -> bool {
        if tabs { self.thumb.is_some_and(|thumb| thumb.contains(&mouse)) } else { self.track.contains(&mouse) }
    }

    /// `DefaultScrollBarUI.paint(painter)`: the painted part of `bounds`, narrower by the track
    /// offset while the track is collapsed (`getTrackOffset`).
    fn painted(bounds: Bounds<Pixels>, axis: Axis, track_frame: f32, style: Style) -> Bounds<Pixels> {
        let thickness = match axis {
            Axis::Vertical => bounds.size.width,
            Axis::Horizontal => bounds.size.height,
        };
        // An opaque track never collapses: its least thickness is its thickness.
        let minimal = if style == Style::Legacy { f32::from(THICKNESS) } else { THICKNESS_MIN };
        let offset = f32::from(thickness) - minimal;
        let offset = if offset <= 0. {
            0.
        } else if track_frame <= 0. {
            offset
        } else if track_frame >= 1. {
            0.
        } else {
            (0.5 + offset * (1. - track_frame)).floor()
        };
        let mut painted = bounds;
        match axis {
            Axis::Vertical => {
                painted.origin.x += px(offset);
                painted.size.width -= px(offset);
            }
            Axis::Horizontal => {
                painted.origin.y += px(offset);
                painted.size.height -= px(offset);
            }
        }
        painted
    }
}

impl HeldBar for Scrollbar {
    fn held(&mut self) -> &mut Held {
        &mut self.held
    }

    fn parts(&self, _: &App) -> Parts {
        Geometry::new(self.last.get().1, self.axis, self.range.get(), self.track.value()).parts(self.axis)
    }

    fn scrolled(&self) -> ScrollRange {
        self.range.get()
    }

    /// The visible length.
    fn page_length(&self, range: ScrollRange, _: bool) -> Pixels {
        range.viewport
    }

    fn scroll(&self) -> ScrollTo {
        self.scroll_to.clone()
    }

    fn thumb_dragged(&mut self, cx: &mut Context<Self>) {
        self.thumb_moved(cx);
    }
}

impl Render for Scrollbar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let axis = self.axis;
        let range = self.range.clone();
        let last = self.last.clone();
        let style = style(cx);
        let tabs = self.tabs;
        let whole = self.track_hovered || self.thin;
        let always_there = self.is_always_there();
        // `ThinMacScrollBarUI.updateStyle`: always an overlay.
        let colors = self.colors(cx.theme(), if self.thin { Style::Overlay } else { style });
        let track_frame = self.track.value();
        let thumb_frame = self.thumb.value();
        let marks = self.stripes.as_ref().map(|stripes| (stripes.marks.clone(), stripes.is_over_mark));
        div().size_full().child(
            canvas(
                // Not under what covers the bar.
                |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
                move |bounds, hitbox, window, cx| {
                    // The owner may have written the range only as it was laid out for this frame.
                    let range = range.get();
                    let left_out = range.max_offset() <= px(0.) && !always_there;
                    let geometry = Geometry::new(bounds, axis, range, track_frame);
                    // `updateThumbBounds` animates the thumb when the value or the track changes,
                    // the track's first bounds included: a bar shows its thumb as it is laid out.
                    // Swing has the track's bounds in the bar, so a bar that moves, as when what it is in scrolls, stays hidden.
                    let (last_offset, last_bounds) = last.replace((range.offset, geometry.track));
                    if last_offset != range.offset || last_bounds.size != geometry.track.size {
                        let entity = entity.clone();
                        cx.defer(move |cx| entity.update(cx, |this, cx| this.thumb_moved(cx)));
                    }

                    // `MacScrollBarUI.paintTrack`: always for an opaque bar, else only while both the
                    // track and the thumb show.
                    if !tabs && !left_out && (style == Style::Legacy || (track_frame > 0. && thumb_frame > 0.)) {
                        let fill = mix(colors.track, colors.track_hovered, track_frame);
                        if fill.a > 0. {
                            window.paint_quad(gpui::fill(Geometry::painted(geometry.track, axis, track_frame, style), fill));
                        }
                    }
                    if let Some((marks, is_over_mark)) = marks.as_ref().filter(|_| !left_out) {
                        let track = geometry.track;
                        for mark in marks.layout(f32::from(track.size.height) as i32, cx) {
                            let origin = point(track.origin.x, track.origin.y + px(mark.top as f32));
                            let bounds = Bounds::new(origin, size(track.size.width, px(mark.height as f32)));
                            window.paint_quad(gpui::fill(bounds, hsla(mark.color)));
                        }
                        if *is_over_mark {
                            window.set_cursor_style(gpui::CursorStyle::PointingHand, &hitbox);
                        }
                    }
                    // `paintThumb`: an opaque bar's thumb always shows, 1px in ("small"); then
                    // `ScrollBarPainter.Thumb.paint` with the Mac margin, 1 with a border and 2
                    // without, and fully rounded ends.
                    if let Some(thumb) = geometry.thumb
                        && ((!tabs && style == Style::Legacy) || thumb_frame > 0.)
                    {
                        let fill = mix(colors.thumb, colors.thumb_hovered, thumb_frame);
                        let border = mix(colors.thumb_border, colors.thumb_border_hovered, thumb_frame);
                        let has_border = fill != border;
                        let small = if style == Style::Legacy { 1. } else { 0. };
                        let margin = px(small + if has_border { 1. } else { 2. });
                        let painted = Geometry::painted(thumb, axis, track_frame, style);
                        let inner = if tabs {
                            let mut rect = thumb;
                            if !whole {
                                rect.size.height -= px(2.)
                            }
                            rect
                        } else {
                            Bounds::new(
                                point(painted.origin.x + margin, painted.origin.y + margin),
                                size(painted.size.width - margin * 2., painted.size.height - margin * 2.),
                            )
                        };
                        let radius = inner.size.width.min(inner.size.height) / 2.;
                        // `RectanglePainter.paint`: with an outline, the fill is 1px inside it with an
                        // arc 2 smaller, and the outline is stroked inside the bounds.
                        if has_border {
                            let fill_bounds = Bounds::new(
                                point(inner.origin.x + px(1.), inner.origin.y + px(1.)),
                                size(inner.size.width - px(2.), inner.size.height - px(2.)),
                            );
                            window.paint_quad(gpui::fill(fill_bounds, fill).corner_radii(radius - px(1.)));
                            window.paint_quad(quad(inner, radius, gpui::transparent_black(), px(1.), border, BorderStyle::Solid));
                        } else {
                            window.paint_quad(gpui::fill(inner, fill).corner_radii(radius));
                        }
                    }

                    let handler_entity = entity.clone();
                    let (hover, press_hitbox) = (hitbox.clone(), hitbox.clone());
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let geometry = Geometry::new(bounds, axis, range, track_frame);
                        handler_entity.update(cx, |this, cx| {
                            if event.pressed_button.is_some_and(held::takes) {
                                this.drag(this.along(event.position), geometry.parts(axis), window, cx);
                            }
                            if !this.held.is_dragging() {
                                this.track_hover(!left_out && geometry.is_hovered(event.position, tabs) && hover.is_hovered(window), cx);
                            }
                            let is_over_mark =
                                !left_out && hover.is_hovered(window) && this.marked_at(event.position, geometry.track, cx).is_some();
                            if let Some(stripes) = &mut this.stripes {
                                if stripes.is_over_mark != is_over_mark {
                                    stripes.is_over_mark = is_over_mark;
                                    cx.notify();
                                }
                                stripes.pressed = stripes.pressed.filter(|&pressed| pressed == event.position);
                            }
                        });
                    });
                    let handler_entity = entity.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || !press_hitbox.is_hovered(window) {
                            return;
                        }
                        let geometry = Geometry::new(bounds, axis, range, track_frame);
                        handler_entity.update(cx, |this, cx| {
                            if let Some(stripes) = &mut this.stripes {
                                stripes.pressed = Some(event.position).filter(|_| !left_out);
                            }
                            if !this.takes_press(event.position, &geometry, cx) {
                                return;
                            }
                            // The right button does nothing on a bar, nor to what is under it.
                            cx.stop_propagation();
                            if held::takes(event.button) && geometry.track.contains(&event.position) {
                                let jumps = match cfg!(target_os = "macos") {
                                    true => jumps_to_spot(cx),
                                    false => event.button == MouseButton::Middle,
                                };
                                this.press(this.along(event.position), geometry.parts(axis), jumps, window, cx);
                            }
                        });
                    });
                    let handler_entity = entity.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let geometry = Geometry::new(bounds, axis, range, track_frame);
                        handler_entity.update(cx, |this, cx| {
                            // `Updater`'s `mouseClicked`, with any button. It comes after what the rows under a bar
                            // that doesn't show do with the same click.
                            let pressed = this.stripes.as_mut().and_then(|stripes| stripes.pressed.take());
                            if pressed == Some(event.position)
                                && let Some(index) = this.marked_at(event.position, geometry.track, cx)
                                && let Some(select) = this.stripes.as_ref().map(|stripes| stripes.select.clone())
                            {
                                window.defer(cx, move |window, cx| select(index, window, cx));
                            }
                            if event.button == MouseButton::Right {
                                return;
                            }
                            if this.held.release() {
                                this.track_hover(geometry.is_hovered(event.position, tabs) && hitbox.is_hovered(window), cx);
                            }
                        });
                    });
                },
            )
            .size_full(),
        )
    }
}

/// A vertical bar for a scroll handle: dragging the thumb or clicking the track scrolls it.
pub fn for_handle(handle: &ScrollHandle, cx: &mut App) -> Entity<Scrollbar> {
    let handle = handle.clone();
    cx.new(move |_| {
        Scrollbar::new(Axis::Vertical, false, move |offset, window, _| {
            handle.set_offset(point(handle.offset().x, -offset));
            window.refresh();
        })
    })
}

/// TabsScrollBar toggles both animators on entering/leaving the whole tab strip.
pub struct TabsScrollBar {
    bar: Entity<Scrollbar>,
    vertical: bool,
    thickness: Pixels,
    /// Along the top rather than the bottom (`JBScrollPane.Flip.VERTICAL`).
    at_top: bool,
}
impl TabsScrollBar {
    pub const THICKNESS: Pixels = px(5.);

    pub fn bar(&self) -> &Entity<Scrollbar> {
        &self.bar
    }

    /// Shows the bar, or lets it fade away.
    pub fn toggle(bar: &Entity<Scrollbar>, on: bool, cx: &mut App) {
        bar.update(cx, |this, cx| {
            this.animate(Which::Track, on, cx);
            this.animate(Which::Thumb, on, cx);
        })
    }

    pub fn new(handle: &ScrollHandle, vertical: bool, cx: &mut App) -> Self {
        let bar = if vertical { for_handle(handle, cx) } else { for_handle_horizontal(handle, cx) };
        bar.update(cx, |bar, _| bar.tabs = true);
        Self { bar, vertical, thickness: Self::THICKNESS, at_top: false }
    }

    /// A horizontal `JBThinOverlappingScrollBar` (`ThinScrollBarUI.DEFAULT_THICKNESS`).
    pub fn thin(handle: &ScrollHandle, at_top: bool, cx: &mut App) -> Self {
        let bar = Self::new(handle, false, cx);
        bar.bar.update(cx, |bar, _| bar.thin = true);
        Self { thickness: px(3.), at_top, ..bar }
    }

    pub fn vertical(&self) -> bool {
        self.vertical
    }

    /// The bar as thick as it is, to be put along the tabs' side. Its owner tells it the scrolled range and when to show.
    pub fn track(&self) -> gpui::Div {
        let track = div().absolute().child(self.bar.clone());
        if self.vertical { track.w(self.thickness) } else { track.h(self.thickness) }
    }

    /// Adds the bar along what `handle` scrolls sideways in `row`, and shows it while the pointer is over it.
    pub fn decorate(&self, row: gpui::Stateful<gpui::Div>, handle: &ScrollHandle, cx: &App) -> gpui::Stateful<gpui::Div> {
        let bar = self.bar.clone();
        let range = bar.read(cx).range();
        let handle = handle.clone();
        let measure = canvas(
            |_, _, _| {},
            move |_, _, _, _| {
                let (viewport, extra) = (handle.bounds().size.width, handle.max_offset().x);
                range.set(ScrollRange { content: viewport + extra, viewport, offset: -handle.offset().x })
            },
        );
        let track = self.track().left_0().right_0();
        let track = if self.at_top { track.top_0() } else { track.bottom_0() };
        // Before the bar, which paints by it.
        row.child(measure.absolute().size_full()).on_hover(move |on, _, cx| Self::toggle(&bar, *on, cx)).child(track)
    }
}

/// A horizontal bar for a scroll handle: dragging the thumb or clicking the track scrolls it.
pub fn for_handle_horizontal(handle: &ScrollHandle, cx: &mut App) -> Entity<Scrollbar> {
    let handle = handle.clone();
    cx.new(move |_| {
        Scrollbar::new(Axis::Horizontal, false, move |offset, window, _| {
            handle.set_offset(point(-offset, handle.offset().y));
            window.refresh();
        })
    })
}

/// `JBScrollPane.JBMouseWheelListener`: a pane that moves with the wheel keeps it, and one with nothing more to show that way
/// leaves it to the pane around it, where gpui moves every pane under the pointer. To call before the pane's content is
/// painted: listeners hear the wheel in the opposite order, so this one does after the content and the panes in it.
pub(crate) fn keep_wheel(handle: &ScrollHandle, hitbox: gpui::Hitbox, window: &mut Window) {
    let handle = handle.clone();
    // gpui goes past the ends until the next frame.
    let offset = move || {
        let (offset, max) = (handle.offset(), handle.max_offset());
        point(offset.x.clamp(-max.x, px(0.)), offset.y.clamp(-max.y, px(0.)))
    };
    let before = Cell::new(point(px(0.), px(0.)));
    window.on_mouse_event(move |_: &gpui::ScrollEvent, phase, window, cx| match phase {
        DispatchPhase::Capture => before.set(offset()),
        DispatchPhase::Bubble => {
            if hitbox.should_handle_scroll(window) && offset() != before.get() {
                cx.stop_propagation();
            }
        }
    });
}

/// [`keep_wheel`] as the first child of a pane, under its content.
fn wheel_keeper(handle: &ScrollHandle) -> impl IntoElement {
    let handle = handle.clone();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            keep_wheel(&handle, hitbox.clone(), window);
            wheel_beside_viewport(&handle, hitbox, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The wheel over bars that take their room from the viewport scrolls the pane as well (`JScrollPane` listens to it, the bars
/// don't).
fn wheel_beside_viewport(handle: &ScrollHandle, hitbox: gpui::Hitbox, window: &mut Window) {
    let handle = handle.clone();
    let line_height = window.line_height();
    window.on_mouse_event(move |event: &gpui::ScrollEvent, phase, window, _| {
        let viewport = handle.bounds();
        if phase != DispatchPhase::Bubble || viewport.contains(&event.position) || !hitbox.should_handle_scroll(window) {
            return;
        }
        let delta = event.delta.pixel_delta(line_height, viewport.size);
        let delta = if delta.x.abs() > delta.y.abs() { point(delta.x, px(0.)) } else { point(px(0.), delta.y) };
        let (offset, max) = (handle.offset(), handle.max_offset());
        let to = point((offset.x + delta.x).clamp(-max.x, px(0.)), (offset.y + delta.y).clamp(-max.y, px(0.)));
        if to != offset {
            handle.set_offset(to);
            window.refresh();
        }
    });
}

/// The keys that what has the focus in a pane leaves to it (`JBScrollPane`'s actions, as the reference does them): a page up or
/// down, to the top left corner and to the bottom right one, and by the arrows a little way. A key that leads no further is
/// the pane's too.
fn with_keys(pane: gpui::Div, handle: &ScrollHandle) -> gpui::Div {
    /// How far an arrow goes over a view that names no distance of its own (is no `Scrollable`).
    const UNIT: Pixels = px(10.);
    let handle = handle.clone();
    pane.on_key_down(move |event, window, cx| {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let (offset, max, page) = (handle.offset(), handle.max_offset(), handle.bounds().size.height);
        let to = match event.keystroke.key.as_str() {
            "up" => offset + point(px(0.), UNIT),
            "down" => offset - point(px(0.), UNIT),
            "left" => offset + point(UNIT, px(0.)),
            "right" => offset - point(UNIT, px(0.)),
            "pageup" => offset + point(px(0.), page),
            "pagedown" => offset - point(px(0.), page),
            "home" => point(px(0.), px(0.)),
            "end" => point(-max.x, -max.y),
            _ => return,
        };
        handle.set_offset(point(to.x.clamp(-max.x, px(0.)), to.y.clamp(-max.y, px(0.))));
        window.refresh();
        cx.stop_propagation();
    })
}

/// A pane scrolled both ways (`JBScrollPane`, both bars as needed): `content`, scrolled by
/// `handle` and filling a relatively positioned parent, with `vertical` at its right edge and
/// `horizontal` at its bottom. An opaque bar takes its room from the viewport; the horizontal one
/// ends where the vertical one starts (`JBScrollPane.Layout`).
pub fn scroll_pane(
    id: impl Into<gpui::ElementId>,
    content: impl IntoElement,
    handle: &ScrollHandle,
    vertical: &Entity<Scrollbar>,
    horizontal: &Entity<Scrollbar>,
    cx: &App,
) -> gpui::Div {
    scroll_pane_under(id, content, None, handle, vertical, horizontal, cx)
}

/// [`scroll_pane`] with something between its content and its bars, such as [`GradientEdges`].
///
/// [`GradientEdges`]: crate::gradient_viewport::GradientEdges
pub fn scroll_pane_under(
    id: impl Into<gpui::ElementId>,
    content: impl IntoElement,
    over: Option<AnyElement>,
    handle: &ScrollHandle,
    vertical: &Entity<Scrollbar>,
    horizontal: &Entity<Scrollbar>,
    cx: &App,
) -> gpui::Div {
    let (vertical_range, horizontal_range) = (vertical.read(cx).range(), horizontal.read(cx).range());
    let shows = |range: &Rc<Cell<ScrollRange>>| {
        let range = range.get();
        range.content > range.viewport
    };
    let vertical_shows = shows(&vertical_range);
    let right = if vertical.read(cx).takes_space(cx) { THICKNESS } else { px(0.) };
    let bottom = if horizontal.read(cx).takes_space(cx) { THICKNESS } else { px(0.) };
    let handle = handle.clone();
    let bars = (vertical.clone(), horizontal.clone());
    with_keys(div(), &handle)
        .relative()
        .on_mouse_move(move |_, _, cx| {
            bars.0.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
            bars.1.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
        })
        .child(wheel_keeper(&handle))
        .child(
            div()
                .id(id)
                .absolute()
                .top_0()
                .left_0()
                .right(right)
                .bottom(bottom)
                .overflow_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&handle)
                .child(content),
        )
        .children(over)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    let max = handle.max_offset();
                    let offset = handle.offset();
                    let (width, height) = (bounds.size.width, bounds.size.height);
                    vertical_range.set(ScrollRange { content: height + max.y, viewport: height, offset: -offset.y });
                    horizontal_range.set(ScrollRange { content: width + max.x, viewport: width, offset: -offset.x });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .right(right)
            .bottom(bottom),
        )
        .child(div().absolute().top_0().right_0().w(THICKNESS).bottom(bottom).child(vertical.clone()))
        .child(
            div()
                .absolute()
                .left_0()
                .bottom_0()
                .h(THICKNESS)
                .right(if vertical_shows { THICKNESS } else { px(0.) })
                .child(horizontal.clone()),
        )
}

/// A vertically scrolled pane (`JBScrollPane`): `content`, scrolled by `handle` and filling a
/// relatively positioned parent, with `scrollbar` over the parent's right edge. The parent tells
/// the bar the scrolled range as it paints, and keeps a shown thumb shown while the pointer moves
/// over it.
pub fn vertical_pane(content: impl IntoElement, handle: &ScrollHandle, scrollbar: &Entity<Scrollbar>, cx: &App) -> gpui::Div {
    vertical_pane_over_corner(content, handle, scrollbar, px(0.), cx)
}

/// [`vertical_pane`] with the bar ending `corner` above the bottom, where a component is in the
/// corner (`CornerAwareScrollPaneLayout`).
pub fn vertical_pane_over_corner(
    content: impl IntoElement,
    handle: &ScrollHandle,
    scrollbar: &Entity<Scrollbar>,
    corner: Pixels,
    cx: &App,
) -> gpui::Div {
    let range = scrollbar.read(cx).range();
    let handle = handle.clone();
    let bar = scrollbar.clone();
    with_keys(div(), &handle)
        .relative()
        .on_mouse_move(move |_, _, cx| bar.update(cx, |bar, cx| bar.pane_mouse_moved(cx)))
        .child(wheel_keeper(&handle))
        .child(content)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    let viewport = bounds.size.height;
                    range.set(ScrollRange { content: viewport + handle.max_offset().y, viewport, offset: -handle.offset().y });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(overlay(scrollbar, Axis::Vertical, false).bottom(corner))
}

/// Lays `scrollbar` over the right edge (vertical) or bottom edge (horizontal) of a relatively
/// positioned parent, as `JBScrollPane.Layout` places overlay scroll bars. A horizontal bar leaves
/// room for a vertical one when both show.
pub fn overlay(scrollbar: &Entity<Scrollbar>, axis: Axis, leave_corner: bool) -> gpui::Div {
    let bar = div().absolute().child(scrollbar.clone());
    match axis {
        Axis::Vertical => bar.top_0().bottom_0().right_0().w(THICKNESS),
        Axis::Horizontal => bar.left_0().bottom_0().h(THICKNESS).right(if leave_corner { THICKNESS } else { px(0.) }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};

    /// A page with a pane as wide as it in it, and under that a list of rows.
    struct Nested {
        page: (ScrollHandle, Entity<Scrollbar>),
        pane: (ScrollHandle, Entity<Scrollbar>, Entity<Scrollbar>),
        list: crate::uniform_list::UniformListScrollHandle,
    }

    impl Render for Nested {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let tall = |width: f32, height: f32| div().flex_none().w(px(width)).h(px(height));
            let (handle, down, across) = &self.pane;
            let pane = scroll_pane("pane", tall(500., 250.), handle, down, across, cx).flex_none().w(px(200.)).h(px(100.));
            let rows = |rows: std::ops::Range<usize>, _: &mut Window, _: &mut App| rows.map(|_| div().h(px(20.))).collect();
            let list = crate::uniform_list::uniform_list("list", 10, rows).track_scroll(&self.list).w(px(200.)).h(px(100.));
            let content = div().flex().flex_col().child(pane).child(list).child(tall(200., 1000.));
            let (handle, bar) = &self.page;
            let page = div().id("page").size_full().overflow_y_scroll().restrict_scroll_to_axis().track_scroll(handle).child(content);
            vertical_pane(page, handle, bar, cx).size_full()
        }
    }

    fn nested(style: Style, cx: &mut TestAppContext) -> (Entity<Nested>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            cx.set_global(CurrentStyle { style, jumps: false, fixed: true });
        });
        let (view, cx) = cx.add_window_view(|_, cx| {
            let (page, pane) = (ScrollHandle::new(), ScrollHandle::new());
            let (down, across) = (for_handle(&pane, cx), for_handle_horizontal(&pane, cx));
            Nested { page: (page.clone(), for_handle(&page, cx)), pane: (pane, down, across), list: Default::default() }
        });
        cx.run_until_parked_with_frame();
        (view, cx)
    }

    /// Controls in a pane, further down and to the right than it shows.
    struct Controls {
        pane: (ScrollHandle, Entity<Scrollbar>, Entity<Scrollbar>),
        focus: [gpui::FocusHandle; 2],
        field: Entity<crate::text_field::TextField>,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let [button, check] = &self.focus;
            let controls = div()
                .w(px(600.))
                .h(px(900.))
                .child(crate::button::Button::new("button", "Button").focus_handle(button.clone()))
                .child(crate::checkbox::CheckBox::new("check", "Check", false).focus_handle(check.clone()))
                .child(self.field.clone());
            let (handle, down, across) = &self.pane;
            scroll_pane("pane", controls, handle, down, across, cx).flex_none().w(px(200.)).h(px(160.))
        }
    }

    #[gpui::test]
    fn keys_that_a_control_leaves_scroll_its_pane(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let (view, mut cx) = cx.add_window_view(|_, cx| {
            let handle = ScrollHandle::new();
            let pane = (handle.clone(), for_handle(&handle, cx), for_handle_horizontal(&handle, cx));
            Controls { pane, focus: [cx.focus_handle(), cx.focus_handle()], field: cx.new(crate::text_field::TextField::new) }
        });
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let (handle, [button, check], field) = view
            .read_with(cx, |view, cx| (view.pane.0.clone(), view.focus.clone(), gpui::Focusable::focus_handle(view.field.read(cx), cx)));
        let mut moved = |focus: &gpui::FocusHandle| {
            ["up", "down", "left", "right", "pageup", "pagedown", "home", "end"].map(|key| {
                cx.update(|window, cx| window.focus(focus, cx));
                cx.run_until_parked();
                handle.set_offset(point(px(-100.), px(-300.)));
                cx.simulate_keystrokes(key);
                let offset = handle.offset();
                (-f32::from(offset.x) as i32 - 100, -f32::from(offset.y) as i32 - 300)
            })
        };
        // As in the reference, whose pane is 2 smaller for its border. The bars take a part of the pane where they don't lie over it.
        let bar = if cfg!(target_os = "macos") { 0 } else { 14 };
        let (up, down, home, end) = ((0, bar - 160), (0, 160 - bar), (-100, -300), (300 + bar, 440 + bar));
        assert_eq!(moved(&button), [(0, -10), (0, 10), (-10, 0), (10, 0), up, down, home, end]);
        assert_eq!(moved(&check), [(0, 0), (0, 0), (0, 0), (0, 0), up, down, home, end]);
        // Only Aqua's fields have the arrows up and down for themselves (`TextField.focusInputMap`).
        let line = if cfg!(target_os = "macos") { 0 } else { 10 };
        assert_eq!(moved(&field), [(0, -line), (0, line), (0, 0), (0, 0), up, down, (0, 0), (0, 0)]);
    }

    #[gpui::test]
    fn only_the_bar_of_what_scrolls_shows(cx: &mut TestAppContext) {
        let (view, mut cx) = nested(Style::Overlay, cx);
        let cx = &mut cx;
        // The thumbs of the page and of the pane in it, once a turn of the wheel at `y` has drawn.
        let shown = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| [&view.page.1, &view.pane.1, &view.pane.2].map(|bar| bar.read(cx).thumb.value() > 0.))
        };
        let turn = |y: f32, by: f32, cx: &mut VisualTestContext| {
            let delta = ScrollDelta::Pixels(point(px(0.), px(by)));
            cx.simulate_event(ScrollEvent { position: point(px(50.), px(y)), delta, ..Default::default() });
            cx.run_until_parked_with_frame();
            shown(cx)
        };
        let rest = |cx: &mut VisualTestContext| {
            for _ in 0..40 {
                cx.advance_clock(Duration::from_millis(50));
                cx.run_until_parked_with_frame();
            }
            shown(cx)
        };
        assert_eq!(shown(cx), [true; 3], "as they are laid out");
        assert_eq!(rest(cx), [false; 3]);
        assert_eq!(turn(250., -30., cx), [true, false, false], "the page, with the pane in it");
        assert_eq!(rest(cx), [false; 3]);
        assert_eq!(turn(30., -20., cx), [false, true, false], "the pane");
    }

    /// A button on the bar of a page of ten views, as wide as the window and as high.
    #[gpui::test]
    fn a_button_held_on_a_bar(cx: &mut TestAppContext) {
        use gpui::Modifiers;
        let (view, mut cx) = nested(Style::Legacy, cx);
        let cx = &mut cx;
        cx.simulate_resize(size(px(300.), px(200.)));
        cx.run_until_parked_with_frame();
        let none = Modifiers::none();
        let offset = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| -f32::from(view.page.0.offset().y));
        let last = view.read_with(cx, |view, _| f32::from(view.page.0.max_offset().y));
        let at = |y: f32| point(px(295.), px(y));
        let wait = |millis: u64, cx: &mut VisualTestContext| {
            cx.advance_clock(Duration::from_millis(millis));
            cx.run_until_parked_with_frame();
        };
        // Pages until the thumb is under the mouse.
        cx.simulate_mouse_down(at(90.), MouseButton::Left, none);
        cx.run_until_parked_with_frame();
        assert_eq!(offset(cx), 200.);
        wait(290, cx);
        assert_eq!(offset(cx), 200., "it waits before the second page");
        for _ in 0..10 {
            wait(60, cx);
        }
        let stopped = offset(cx);
        assert!(stopped > 200. && stopped < last, "{stopped}");
        // Dragged on, it goes on, but not back.
        cx.simulate_mouse_move(at(20.), MouseButton::Left, none);
        wait(600, cx);
        assert_eq!(offset(cx), stopped);
        cx.simulate_mouse_move(at(150.), MouseButton::Left, none);
        for _ in 0..12 {
            wait(60, cx);
        }
        let further = offset(cx);
        assert!(further > stopped, "{further}");
        // The right button leaves it held, the left one ends it.
        cx.simulate_mouse_up(at(150.), MouseButton::Right, none);
        cx.simulate_mouse_move(at(199.), MouseButton::Left, none);
        cx.simulate_mouse_up(at(199.), MouseButton::Left, none);
        wait(600, cx);
        assert_eq!(offset(cx), further);
        // The thumb goes along with the mouse, to the very start.
        let thumb = 200. * further / (last + 200.) + 5.;
        cx.simulate_mouse_down(at(thumb), MouseButton::Left, none);
        cx.simulate_mouse_move(at(-50.), MouseButton::Left, none);
        cx.simulate_mouse_up(at(-50.), MouseButton::Left, none);
        cx.run_until_parked_with_frame();
        assert_eq!(offset(cx), 0.);
        // The right one does nothing.
        cx.simulate_mouse_down(at(150.), MouseButton::Right, none);
        cx.simulate_mouse_up(at(150.), MouseButton::Right, none);
        assert_eq!(offset(cx), 0.);
    }

    #[gpui::test]
    fn a_pane_with_nothing_to_scroll_has_no_bar(cx: &mut TestAppContext) {
        struct Short(ScrollHandle, Entity<Scrollbar>, Rc<Cell<usize>>);
        impl Render for Short {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let pressed = self.2.clone();
                let content = div()
                    .id("content")
                    .size_full()
                    .track_scroll(&self.0)
                    .on_mouse_down(MouseButton::Right, move |_, _, _| pressed.set(pressed.get() + 1));
                vertical_pane(content, &self.0, &self.1, cx).size_full()
            }
        }
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            cx.set_global(CurrentStyle { style: Style::Legacy, jumps: false, fixed: true });
        });
        let pressed = Rc::new(Cell::new(0));
        let count = pressed.clone();
        let (view, mut cx) = cx.add_window_view(|_, cx| {
            let handle = ScrollHandle::new();
            Short(handle.clone(), for_handle(&handle, cx), count)
        });
        cx.simulate_resize(size(px(300.), px(200.)));
        cx.run_until_parked_with_frame();
        cx.simulate_mouse_move(point(px(295.), px(90.)), None, gpui::Modifiers::none());
        cx.simulate_mouse_down(point(px(295.), px(90.)), MouseButton::Right, gpui::Modifiers::none());
        assert_eq!(pressed.get(), 1);
        assert!(!view.read_with(&cx, |view, cx| view.1.read(cx).track_hovered));
    }

    /// `isAbsolutePositioning`: the thumb's middle goes to the mouse, and stays with it.
    #[gpui::test]
    fn a_click_beside_the_thumb_jumps(cx: &mut TestAppContext) {
        use gpui::Modifiers;
        let (view, mut cx) = nested(Style::Legacy, cx);
        let cx = &mut cx;
        cx.simulate_resize(size(px(300.), px(200.)));
        cx.update(|_, cx| cx.set_global(CurrentStyle { style: Style::Legacy, jumps: true, fixed: true }));
        cx.run_until_parked_with_frame();
        let none = Modifiers::none();
        let offset = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| -f32::from(view.page.0.offset().y));
        let last = view.read_with(cx, |view, _| f32::from(view.page.0.max_offset().y));
        let at = |y: f32| point(px(295.), px(y));
        // On macOS as the setting has it, elsewhere the middle button.
        let button = if cfg!(target_os = "macos") { MouseButton::Left } else { MouseButton::Middle };
        cx.simulate_mouse_down(at(100.), button, none);
        cx.run_until_parked_with_frame();
        let middle = offset(cx);
        assert!((middle - last / 2.).abs() < 5., "{middle} of {last}");
        cx.simulate_mouse_move(at(300.), button, none);
        cx.simulate_mouse_up(at(300.), button, none);
        cx.run_until_parked_with_frame();
        assert_eq!(offset(cx), last);
    }

    #[gpui::test]
    fn a_pane_keeps_the_wheel_that_scrolls_it(cx: &mut TestAppContext) {
        keeps_the_wheel(Style::Overlay, cx);
    }

    #[gpui::test]
    fn a_pane_whose_bars_take_room_keeps_the_wheel_too(cx: &mut TestAppContext) {
        keeps_the_wheel(Style::Legacy, cx);
    }

    fn keeps_the_wheel(style: Style, cx: &mut TestAppContext) {
        let (view, mut cx) = nested(style, cx);
        let cx = &mut cx;
        let turn = |y: f32, by: (f32, f32), cx: &mut VisualTestContext| {
            let position = point(px(50.), px(y));
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(by.0), px(by.1))), ..Default::default() });
            cx.run_until_parked_with_frame();
            view.read_with(cx, |view, _| {
                let list = view.list.0.borrow().base_handle.offset();
                let whole = |offset: Point<Pixels>| (f32::from(offset.x) as i32, f32::from(offset.y) as i32);
                (whole(view.page.0.offset()), whole(view.pane.0.offset()), whole(list))
            })
        };
        assert_eq!(turn(50., (0., -100.), cx), ((0, 0), (0, -100), (0, 0)));
        // Up to its end, then the page.
        let (_, end, _) = turn(50., (0., -100.), cx);
        let (page, pane, _) = turn(50., (0., -10.), cx);
        assert_eq!((page, pane), ((0, -10), end));
        // Sideways, where the page has nothing to show.
        assert_eq!(turn(50., (-1000., 0.), cx).0, (0, -10));
        let (page, _, _) = turn(50., (-30., 0.), cx);
        assert_eq!(page, (0, -10));
        // Back up, first the pane.
        let (page, pane, _) = turn(50., (0., 1000.), cx);
        assert_eq!((page, pane.1), ((0, -10), 0));
        let (page, _, _) = turn(50., (0., 1000.), cx);
        assert_eq!(page, (0, 0));
        // The rows of a tree or a table, 100 below the view.
        let (page, _, list) = turn(150., (0., -500.), cx);
        assert_eq!((page, list), ((0, 0), (0, -100)));
        let (page, _, list) = turn(150., (0., -20.), cx);
        assert_eq!((page, list), ((0, -20), (0, -100)));
    }

    /// Over the bar at the pane's right it is the pane's, and the page's once the pane is at its end.
    #[gpui::test]
    fn the_wheel_over_a_bar_scrolls_its_pane(cx: &mut TestAppContext) {
        let (view, mut cx) = nested(Style::Legacy, cx);
        let cx = &mut cx;
        cx.update(|window, _| window.refresh());
        cx.run_until_parked_with_frame();
        let position = view.read_with(cx, |view, _| view.pane.0.bounds().top_right() + point(px(5.), px(20.)));
        assert!(position.x < px(200.));
        let turn = |by: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(by))), ..Default::default() });
            cx.run_until_parked_with_frame();
            view.read_with(cx, |view, _| (f32::from(view.page.0.offset().y), f32::from(view.pane.0.offset().y)))
        };
        assert_eq!(turn(-30., cx), (0., -30.));
        let (page, end) = turn(-1000., cx);
        assert_eq!(page, 0.);
        assert_eq!(turn(-10., cx), (-10., end));
        assert_eq!(turn(1000., cx), (-10., 0.));
    }

    fn bar(height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(THICKNESS, px(height)))
    }

    #[test]
    fn no_thumb_when_everything_fits() {
        let range = ScrollRange { content: px(300.), viewport: px(400.), offset: px(0.) };
        assert!(Geometry::new(bar(400.), Axis::Vertical, range, 0.).thumb.is_none());
    }

    #[test]
    fn thumb_length_and_position_follow_the_range() {
        // A 400px track over 1000px of content: the thumb is 160px; halfway down the range, it is
        // halfway down the rest of the track.
        let range = ScrollRange { content: px(1000.), viewport: px(400.), offset: px(300.) };
        let thumb = Geometry::new(bar(400.), Axis::Vertical, range, 0.).thumb.unwrap();
        assert_eq!(thumb.size.height, px(160.));
        assert_eq!(thumb.origin.y, px(120.));
        // At the end of the range the thumb touches the end of the track.
        let end = ScrollRange { offset: px(600.), ..range };
        let thumb = Geometry::new(bar(400.), Axis::Vertical, end, 0.).thumb.unwrap();
        assert_eq!(thumb.origin.y + thumb.size.height, px(400.));
    }

    #[test]
    fn thumb_is_at_least_twice_the_thickness() {
        let range = ScrollRange { content: px(100_000.), viewport: px(400.), offset: px(0.) };
        let thumb = Geometry::new(bar(400.), Axis::Vertical, range, 0.).thumb.unwrap();
        assert_eq!(thumb.size.height, THICKNESS * 2.);
    }

    #[test]
    fn collapsed_track_paints_eleven_pixels() {
        let painted = Geometry::painted(bar(400.), Axis::Vertical, 0., Style::Overlay);
        assert_eq!(painted.size.width, px(11.));
        assert_eq!(painted.origin.x, px(3.));
        let expanded = Geometry::painted(bar(400.), Axis::Vertical, 1., Style::Overlay);
        assert_eq!(expanded.size.width, THICKNESS);
    }
}
