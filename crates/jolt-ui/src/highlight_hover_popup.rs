// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/HighlightHoverInfo.java
// - platform/lang-impl/src/com/intellij/openapi/editor/CombinedPopupLayout.java
// - platform/lang-impl/src/com/intellij/openapi/editor/EditorMouseHoverPopupManager.java (createHint)
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LineTooltipRenderer.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonTooltipWithActionRenderer.kt
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (guessBestPopupLocation)

//! The popup with a problem's message over the editor: a window that leaves the focus where it is.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render,
    SharedString, Styled, Window, div, point, px, size,
};

use crate::html::{self, HtmlStyle};
use crate::popup_window::{self, PopupCornerType};
use crate::unported::Unported as _;
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics};

/// `UIUtil.BORDER_LINE`, between problems.
pub const BORDER_LINE: &str = "<hr size=1 noshade>";
/// IntelliJ lets a message grow to 950 (`CombinedPopupLayout.MAX_POPUP_WIDTH`), which makes long ones hard
/// to read. Jolt wraps them where its documentation popup wraps text
/// (`DocumentationHtmlUtil.docPopupPreferredMaxWidth`).
const MAX_WIDTH: f32 = 500.;
/// `LineTooltipRenderer.createLayoutingPanel`: `CONTENT_PADDING` at the left, and the other sides
/// of a message without a quick fix.
const LEFT: f32 = 20.;
const RIGHT: f32 = 12.;
const PADDING_Y: f32 = 10.;
/// `colorizeSeparators`: the margin and padding around a line between problems, and the line.
const SEPARATOR_GAP: f32 = 6.;
const SEPARATOR: f32 = 1.;
/// `DaemonTooltipWithActionRenderer`: a message with a link has a menu button beside it, its size and
/// the space left of it, and right of it and above (`settingsButtonPadding`).
const MENU_BUTTON: f32 = 20.;
const MENU_BUTTON_LEFT: f32 = 7.;
const MENU_BUTTON_PADDING: f32 = 9.;

struct Block {
    runs: Vec<Run>,
    links: Vec<Option<SharedString>>,
    top: f32,
}

pub struct HighlightHoverPopup {
    blocks: Vec<Block>,
    text_width: f32,
    menu: bool,
    on_event: OnEvent,
}

/// What the user did in the popup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupEvent {
    Pressed,
    LinkOpened,
}

pub type OnEvent = Rc<dyn Fn(PopupEvent, &mut App)>;

struct Slot {
    window: Option<AnyWindowHandle>,
    closed: bool,
}

/// A popup that shows until it is dropped.
pub struct ShownPopup {
    slot: Rc<RefCell<Slot>>,
    /// Where it is on the screen.
    pub bounds: Bounds<Pixels>,
}

impl ShownPopup {
    pub fn close(self, cx: &mut App) {
        let window = {
            let mut slot = self.slot.borrow_mut();
            slot.closed = true;
            slot.window.take()
        };
        if let Some(window) = window {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }
}

/// The message's blocks, the text's width and the content's height, and whether it has the menu button.
fn layout(message: &str, window: &Window, cx: &App) -> (Vec<Block>, f32, f32, bool) {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let style = HtmlStyle {
        bold: font.clone().bold(),
        font,
        color: theme.color_chain(&["Editor.ToolTip.foreground", "ToolTip.foreground"], 0xBFBFBF),
        link: theme.color_or("Link.activeForeground", 0x548AF7),
    };
    let font_size = theme.ui_font_size;
    let parts: Vec<_> = message.split(BORDER_LINE).map(|part| html::runs(part, &style)).collect();
    let line_width = |line: &wrapped_text::Line| {
        let measure = |piece: &wrapped_text::Piece| crate::text_metrics::java_string_width(&piece.text, &piece.font, font_size, window);
        line.pieces.last().map_or(0., |piece| piece.x + f32::from(measure(piece)))
    };
    let mut blocks: Vec<Block> = parts
        .into_iter()
        .map(|part| {
            let (runs, links) = part.into_iter().map(|run| (run.run, run.link)).unzip();
            Block { runs, links, top: 0. }
        })
        .collect();
    let widest = blocks
        .iter()
        .flat_map(|block| wrapped_text::layout(&block.runs, f32::MAX, font_size, false, window, cx))
        .map(|line| line_width(&line))
        .fold(0., f32::max);
    let menu = blocks.iter().any(|block| block.links.iter().any(Option::is_some));
    let text_width = widest.ceil().min(MAX_WIDTH - LEFT - RIGHT - side_width(menu));
    let mut y = 0.;
    for (index, block) in blocks.iter_mut().enumerate() {
        if index > 0 {
            y += 2. * SEPARATOR_GAP + SEPARATOR;
        }
        block.top = y;
        y += wrapped_text::height(&wrapped_text::layout(&block.runs, text_width, font_size, true, window, cx));
    }
    let line = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx).line_height();
    (blocks, text_width, y.max(f32::from(line)) + 2. * PADDING_Y, menu)
}

/// `TooltipLayoutingPanel.getSideComponentWidth`.
fn side_width(menu: bool) -> f32 {
    if menu { MENU_BUTTON_LEFT + MENU_BUTTON + MENU_BUTTON_PADDING } else { 0. }
}

/// Shows `message`, HTML, under the line `line_height` high whose bottom is at `at` in `parent`, or
/// over it where the popup would leave the screen (`getLocationAboveEditorLineIfPopupIsClippedAtTheBottom`).
/// `on_event` is told what the user does in it.
pub fn show(message: &str, at: Point<Pixels>, line_height: Pixels, on_event: OnEvent, parent: &mut Window, cx: &mut App) -> ShownPopup {
    let (blocks, text_width, height, menu) = layout(message, parent, cx);
    let border = popup_window::default_content_border(cx);
    let inset = 2. * popup_window::border_inset(border);
    let window_size = size(text_width + LEFT + RIGHT + side_width(menu) + inset, height + inset);
    let mut origin = parent.bounds().origin + at;
    if let Some(display) = parent.display(cx) {
        let above = origin.y - line_height - px(window_size.height);
        if origin.y + px(window_size.height) > display.visible_bounds().bottom() && above >= px(0.) {
            origin.y = above;
        }
    }
    let origin = popup_window::fitted(popup_window::shown_at(origin, border), window_size, parent, cx);
    let bounds = Bounds::new(origin, window_size.map(px));
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        kind: gpui::WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let slot = Rc::new(RefCell::new(Slot { window: None, closed: false }));
    let task = cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, popup_window::root_border(cx), cx);
        popup_window::make_unfocusable(window);
        cx.new(|_| HighlightHoverPopup { blocks, text_width, menu, on_event })
    });
    let shown = slot.clone();
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        if shown.borrow().closed {
            cx.update(|cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        } else {
            shown.borrow_mut().window = Some(window.into());
        }
    })
    .detach();
    ShownPopup { slot, bounds }
}

impl Render for HighlightHoverPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (font_size, separator) =
            (theme.ui_font_size, theme.color_or("ToolTip.separatorColor", if theme.is_dark() { 0x545658 } else { 0xD1D1D1 }));
        // `HintHint.Status.Info`.
        let background =
            theme.color_chain(&["Editor.ToolTip.background", "ToolTip.background"], if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 });
        let content = div().absolute().left(px(LEFT)).top(px(PADDING_Y)).children(self.blocks.iter().enumerate().map(|(index, block)| {
            let on_event = self.on_event.clone();
            let text = WrappedText::new(block.runs.clone(), self.text_width, font_size).break_words().links(
                block.links.clone(),
                Rc::new(move |link, _, cx| {
                    cx.open_url(link);
                    on_event(PopupEvent::LinkOpened, cx);
                }),
            );
            div().absolute().left_0().top(px(block.top)).child(text).when(index > 0, |block| {
                let line =
                    div().absolute().left_0().top(px(-SEPARATOR_GAP - SEPARATOR)).w(px(self.text_width)).h(px(SEPARATOR)).bg(separator);
                block.child(line)
            })
        }));
        let menu = self.menu.then(|| {
            // Its menu: quick fixes, and an inspection's description, which a server's problem has not.
            let button = crate::ActionButton::new("tooltip-settings", "expui/general/moreVertical.svg").size(px(MENU_BUTTON));
            div().absolute().top(px(MENU_BUTTON_PADDING)).right(px(MENU_BUTTON_PADDING)).size(px(MENU_BUTTON)).child(button).unported()
        });
        let content = div().relative().size_full().child(content).children(menu);
        let on_event = self.on_event.clone();
        let pressed = move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| on_event(PopupEvent::Pressed, cx);
        div()
            .size_full()
            .relative()
            .bg(background)
            .capture_any_mouse_down(pressed)
            .child(popup_window::bordered(popup_window::default_content_border(cx), content))
    }
}

/// `MouseMovementTracker`: whether the mouse is on its way to a rectangle.
#[derive(Default)]
pub struct MouseMovementTracker {
    /// The last places, the newest last.
    history: Vec<Point<f32>>,
}

const HISTORY_SIZE: usize = 4;
const MOVEMENT_MARGIN: f32 = 2.;

impl MouseMovementTracker {
    pub fn reset(&mut self) {
        self.history.clear();
    }

    pub fn is_moving_towards(&mut self, location: Point<Pixels>, target: Option<Bounds<Pixels>>) -> bool {
        let location = location.map(f32::from);
        let far = |from: &Point<f32>| (from.x - location.x).hypot(from.y - location.y) >= MOVEMENT_MARGIN;
        let previous = self.history.iter().rev().find(|from| far(from)).copied();
        if self.history.last().is_none_or(far) {
            self.history.push(location);
            if self.history.len() > HISTORY_SIZE {
                self.history.remove(0);
            }
        }
        target.is_some_and(|target| is_movement_towards(previous, location, target.map(f32::from)))
    }
}

/// `ScreenUtil.isMovementTowards`.
fn is_movement_towards(previous: Option<Point<f32>>, location: Point<f32>, target: Bounds<f32>) -> bool {
    let Some(previous) = previous.filter(|previous| *previous != location) else { return true };
    let (left, top) = (target.origin.x, target.origin.y);
    let (right, bottom) = (left + target.size.width, top + target.size.height);
    let across = |x: f32| x >= left && x < right;
    let along = |y: f32| y >= top && y < bottom;
    if across(location.x) && along(location.y) {
        return true;
    }
    let step = point(previous.x - location.x, previous.y - location.y);
    if step.x > 0. && left >= previous.x
        || step.x < 0. && right <= previous.x
        || step.y < 0. && bottom <= previous.y
        || step.y > 0. && top >= previous.y
    {
        return false;
    }
    if step.x == 0. {
        return across(location.x) && ((step.y > 0.) ^ (top > location.y));
    }
    if step.y == 0. {
        return along(location.y) && ((step.x > 0.) ^ (left > location.x));
    }
    // Where its line crosses the sides.
    let slope = step.y / step.x;
    let offset = location.y - slope * location.x;
    along(slope * left + offset) || along(slope * right + offset) || across((top - offset) / slope) || across((bottom - offset) / slope)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_may_cross_to_the_popup() {
        let target = Bounds::new(point(px(100.), px(100.)), size(px(200.), px(40.)));
        let mut tracker = MouseMovementTracker::default();
        assert!(!tracker.is_moving_towards(point(px(120.), px(60.)), None));
        assert!(tracker.is_moving_towards(point(px(124.), px(70.)), Some(target)));
        // On, down to its left end, then back up.
        assert!(tracker.is_moving_towards(point(px(120.), px(80.)), Some(target)));
        assert!(!tracker.is_moving_towards(point(px(120.), px(60.)), Some(target)));
        assert!(tracker.is_moving_towards(point(px(150.), px(110.)), Some(target)));
    }
}
