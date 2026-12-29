// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java
// - platform/platform-api/src/com/intellij/ide/dnd/SmoothAutoScroller.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/Highlighters.java (RectangleHighlighter, FilledRectangleHighlighter)

//! What the trees, tables and lists that rows are dropped on share: scrolling near the edges, the marks at a row, the pointer, and
//! Escape.

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Entity, IntoElement, ParentElement as _, Pixels, Point, Render,
    ScrollHandle, Styled as _, Subscription, Window, div, point, px,
};

use crate::{ActiveTheme as _, UiSettings};

/// `SmoothAutoScroller`'s timer and margin.
pub(crate) const SCROLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);
const SCROLL_MARGIN: f32 = 5.;

/// `SmoothAutoScroller.getDelta`: how far to scroll at a tick, faster nearer the edge, from `count` margins away.
fn scroll_delta(count: i32, value: f32, min: f32, max: f32) -> f32 {
    let offset = (count as f32 * SCROLL_MARGIN).min((max - min) / 2.);
    let delta = |distance: f32| {
        let delta = distance / SCROLL_MARGIN;
        if (count as f32) < delta { 0. } else { (delta * delta).floor() }
    };
    if value < min + offset {
        -delta(min + offset - value)
    } else if value > max - offset {
        delta(value - (max - offset))
    } else {
        0.
    }
}

/// `SmoothAutoScroller.ScrollListener.validate`: a tick's scrolling of what `handle` scrolls in `view`, while the pointer is near one of
/// its edges. Whether it scrolled; the pointer then is moved to where it is, as another row may be under it.
pub(crate) fn scroll_near_edges(
    handle: &ScrollHandle,
    view: Bounds<Pixels>,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let delta = point(
        scroll_delta(3, f32::from(position.x), f32::from(view.left()), f32::from(view.right())),
        scroll_delta(5, f32::from(position.y), f32::from(view.top()), f32::from(view.bottom())),
    );
    let (from, most) = (handle.offset(), handle.max_offset());
    let to = point((from.x - px(delta.x)).clamp(-most.x, px(0.)), (from.y - px(delta.y)).clamp(-most.y, px(0.)));
    if to == from {
        return false;
    }
    handle.set_offset(to);
    let modifiers = window.modifiers();
    let event = gpui::MouseMoveEvent { position, pressed_button: Some(gpui::MouseButton::Left), modifiers };
    window.defer(cx, move |window, cx| _ = window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx));
    true
}

/// `DnDAction.getCursor`, `getRejectCursor`.
pub(crate) fn show_pointer(accepted: bool, window: &mut Window, cx: &mut App) {
    let cursor = match accepted {
        true if UiSettings::copies_dragged(window, cx) => CursorStyle::DragCopy,
        true => CursorStyle::Arrow,
        false => CursorStyle::OperationNotAllowed,
    };
    if cx.active_drag_cursor_style() != Some(cursor) {
        cx.set_active_drag_cursor_style(cursor, window);
    }
}

/// Escape ends the drag, whatever has the focus.
pub(crate) fn ends_with_escape(cx: &mut App) -> Subscription {
    cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation();
        }
    })
}

/// What follows the pointer where nothing does (`DnDManagerImpl.EMPTY_IMAGE`). Escape ends the drag.
pub(crate) struct NoImage {
    _keys: Subscription,
}

impl NoImage {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self { _keys: ends_with_escape(cx) })
    }
}

impl Render for NoImage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The height of a line between rows.
pub(crate) const LINE: f32 = 2.;

/// Where something is dropped at a row (`RowsDnDSupport.RefinedDropSupport.Position`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    On,
    Above,
    Below,
}

impl DropPlace {
    /// The place beside a row, from the half of it that the pointer is on.
    pub(crate) fn beside(above_middle: bool) -> Self {
        if above_middle { Self::Above } else { Self::Below }
    }
}

/// `FilledRectangleHighlighter`, over everything in the frame. Its place is in the rows' view.
pub(crate) fn line(left: Pixels, top: f32, width: Pixels, cx: &App) -> AnyElement {
    marker(left, top, div().w(width).h(px(LINE)).bg(border_color(cx)))
}

/// `RectangleHighlighter`, over everything in the frame.
pub(crate) fn outline(top: f32, width: Pixels, height: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    // `JBUI.CurrentTheme.DragAndDrop.ROW_BACKGROUND`; the colors were meant to be see-through, but are taken without their alpha.
    let fill = theme.color_or("DragAndDrop.rowBackground", if theme.is_dark() { 0x65CA33 } else { 0x75BF26 });
    marker(px(0.), top, div().w(width).h(px(height)).bg(fill).border_1().border_color(border_color(cx)))
}

fn marker(left: Pixels, top: f32, shape: gpui::Div) -> AnyElement {
    div().absolute().left(left).top(px(top)).child(gpui::deferred(shape)).into_any_element()
}

/// `JBUI.CurrentTheme.DragAndDrop.BORDER_COLOR`.
pub(crate) fn border_color(cx: &App) -> gpui::Hsla {
    let theme = cx.theme();
    theme.color_or("DragAndDrop.borderColor", if theme.is_dark() { 0x2F65CA } else { 0x2675BF })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_faster_nearer_the_edges() {
        let at = |value| scroll_delta(5, value, 100., 500.);
        assert_eq!(at(300.), 0.);
        assert_eq!(at(125.), 0.);
        assert_eq!(at(119.), -1.);
        assert_eq!(at(101.), -23.);
        assert_eq!(at(476.), 0.);
        assert_eq!(at(490.), 9.);
        // A view lower than both margins.
        assert_eq!(scroll_delta(5, 3., 0., 20.), -1.);
    }
}
