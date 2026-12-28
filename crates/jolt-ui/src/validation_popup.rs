// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java
// - platform/platform-impl/src/com/intellij/ui/popup/StackingPopupDispatcherImpl.java (dispatchKeyEvent)

//! The popup `ComponentValidator` shows over a component with a validation error or warning
//! while the component has the focus: the message in a pane of the error (or warning) colors,
//! 40 pixels in from the component's left and 6 above it, in a popup window of its own (it may
//! rise over the dialog's title) with a border of the same kind. It takes no focus.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, DispatchPhase, FocusHandle, IntoElement, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    ParentElement, Pixels, Point, Render, Styled, Subscription, Window, canvas, div, point, px, size,
};

use crate::popup_window::PopupHost;
use crate::wrapped_text::{self, Line, Run};
use crate::{ActiveTheme, FontMetrics};

/// `ValidationTooltip.maxWidth`: a longer message wraps at this width.
const MAX_WIDTH: f32 = 384.;
/// `getBorder`: `ValidationTooltip.borderInsets`, else 4 and 8.
const INSET_Y: f32 = 4.;
const INSET_X: f32 = 8.;
/// `showPopup`: the popup's place from the component's visible rectangle.
const OFFSET_X: f32 = 40.;
const GAP_ABOVE: f32 = 6.;

struct ValidationPopup {
    lines: Vec<Line>,
    warning: bool,
}

/// The message's lines and the popup's size (`convertMessage`), the HTML line breaks breaking lines. Text wider than the maximum
/// width wraps there, in a `div` that wide.
fn layout(message: &str, warning: bool, window: &Window, cx: &App) -> (Vec<Line>, f32, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let foreground = colors(warning, cx).2;
    let with_breaks = |message: &str| message.replace("<br/>", "\n").replace("<br>", "\n");
    let mut text = with_breaks(message);
    let measure = |line: &str| f32::from(crate::text_metrics::java_string_width(line, &font, size, window));
    let widest = text.lines().map(measure).fold(0., f32::max);
    // A narrower text has no width set, so it never wraps.
    let wraps = widest > MAX_WIDTH;
    if wraps {
        // `trimMessage`.
        let words = message.split_whitespace().map(|word| crate::text_metrics::clip_string(word, MAX_WIDTH, &font, size, window));
        text = with_breaks(&words.collect::<Vec<_>>().join(" "));
    }
    let wrap = if wraps { MAX_WIDTH } else { f32::MAX };
    let lines = wrapped_text::layout(&[Run::new(text, font.clone(), foreground)], wrap, size, true, window, cx);
    let width = if wraps { MAX_WIDTH } else { widest.ceil() };
    let height = wrapped_text::height(&lines);
    // `BasicTextUI.getPreferredSize` adds the caret's width to the text's.
    (lines, width + crate::text_metrics::TEXT_PANE_CARET_WIDTH + 2. * INSET_X, height + 2. * INSET_Y)
}

/// `JBUI.CurrentTheme.Validator`: the background, the border and the text.
fn colors(warning: bool, cx: &App) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
    let theme = cx.theme();
    if warning {
        (
            theme.color_or("ValidationTooltip.warningBackground", 0x44321D),
            theme.color_or("ValidationTooltip.warningBorderColor", 0x694820),
            theme.color_chain(&["ValidationTooltip.warningForeground", "EditorPane.foreground"], 0xD1D3D9),
        )
    } else {
        (
            theme.color_or("ValidationTooltip.errorBackground", 0x56272B),
            theme.color_or("ValidationTooltip.errorBorderColor", 0x80383E),
            theme.color_chain(&["ValidationTooltip.errorForeground", "EditorPane.foreground"], 0xD1D3D9),
        )
    }
}

impl ValidationPopup {
    /// Opens the popup for a component whose top left is at `at` on the screen.
    fn open(message: &str, warning: bool, at: Point<Pixels>, parent: &Window, cx: &mut App) -> PopupHost {
        let (lines, width, height) = layout(message, warning, parent, cx);
        // A heavyweight popup (`ComponentValidator.createPopup`) with its own border color.
        let color = colors(warning, cx).1;
        let border = 2. * crate::popup_window::border_inset(crate::popup_window::content_border(Some(color), cx));
        let content = cx.new(|_| Self { lines, warning });
        let mut bounds = Bounds::new(at, size(px(width + border), px(height + border)));
        bounds.origin = origin(bounds, warning, cx);
        PopupHost::open_with_border(content, bounds, Some(color), Some(parent.window_handle()), cx)
    }
}

/// Where a popup of these bounds goes whose text ends at their top left (`showPopup`).
fn origin(bounds: Bounds<Pixels>, warning: bool, cx: &App) -> Point<Pixels> {
    let border = crate::popup_window::content_border(Some(colors(warning, cx).1), cx);
    let height = bounds.size.height - px(2. * crate::popup_window::border_inset(border));
    crate::popup_window::shown_at(bounds.origin - point(px(0.), height), border)
}

impl Render for ValidationPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (background, border, _) = colors(self.warning, cx);
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        // `ComponentValidator`'s popup shows its border in its own color: on the window in a
        // dark theme, else in the content (`popup_window`).
        let border = crate::popup_window::content_border(Some(border), cx);
        let mut content = div().absolute().left(px(INSET_X)).top(px(INSET_Y));
        for line in &self.lines {
            for piece in &line.pieces {
                let baseline = (line.top + line.ascent) as i32;
                content = content.child(
                    div()
                        .absolute()
                        .left(px(piece.x))
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .whitespace_nowrap()
                        .font(piece.font.clone())
                        .text_size(size)
                        .text_color(piece.color)
                        .child(piece.text.clone()),
                );
            }
        }
        div().size_full().relative().bg(background).child(crate::popup_window::bordered(border, content))
    }
}

/// A component's validation popup as `ComponentValidator` keeps it: shown while a message is wanted, moved with the
/// component, replaced when the message changes and closed otherwise. Escape closes it before anything else gets the key
/// (`StackingPopupDispatcherImpl.dispatchKeyEvent`); then it stays away until the message changes.
#[derive(Clone)]
pub struct ValidationTooltip {
    state: Rc<RefCell<TooltipState>>,
    offset_x: f32,
}

impl Default for ValidationTooltip {
    fn default() -> Self {
        Self { state: Default::default(), offset_x: OFFSET_X }
    }
}

#[derive(Default)]
struct TooltipState {
    shown: Option<(String, bool)>,
    popup: Option<PopupHost>,
    keys: Option<Subscription>,
    /// What the component was like when last drawn ([`ValidationTooltip::over`]).
    text: String,
    focused: bool,
    is_wrong: bool,
    /// The mouse is over the component, and whether that shows the popup (`mouseEntered`).
    inside: bool,
    hovered: bool,
}

impl TooltipState {
    /// `popup.cancel`: whether it was open.
    fn dismiss(&mut self, cx: &mut App) -> bool {
        let popup = self.popup.take();
        if let Some(popup) = &popup {
            popup.close(cx);
        }
        popup.is_some()
    }

    /// `showPopup`: one that was closed may show again.
    fn show_again(&mut self) {
        if self.popup.is_none() {
            self.shown = None;
        }
    }
}

impl ValidationTooltip {
    /// One level with its component's left (`NewItemSimplePopupPanel.setMessage`).
    pub fn at_left() -> Self {
        Self { offset_x: 0., ..Default::default() }
    }

    /// `installOn`: goes over the component, `top_inset` high at its top, and shows what is wrong with it (the message and
    /// whether that only warns) while it has the focus or the mouse enters it, until Escape or a press elsewhere
    /// (`setCancelOnMouseOutCallback`). It is checked again as `text` changes (`andRegisterOnDocumentListener`).
    pub fn over(&self, wrong: Option<(String, bool)>, focus: FocusHandle, text: &str, top_inset: f32) -> impl IntoElement + use<> {
        let (tooltip, text) = (self.clone(), text.to_owned());
        let state = self.state.clone();
        canvas(
            move |bounds, window, cx| {
                let focused = crate::popup_window::contains_focus(&focus, window, cx);
                let shows = {
                    let mut state = tooltip.state.borrow_mut();
                    if state.text != text || focused && !state.focused {
                        state.show_again();
                    }
                    // `focusLost` hides it, though the mouse may be over the component.
                    state.hovered &= focused || !state.focused;
                    state.is_wrong = wrong.is_some();
                    (state.text, state.focused) = (text, focused);
                    focused || state.hovered
                };
                tooltip.show(wrong.filter(|_| shows), bounds.origin, top_inset, window, cx);
            },
            move |bounds, (), window, _| {
                let (pressed, moved, left) = (state.clone(), state.clone(), state);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && !bounds.contains(&event.position) {
                        pressed.borrow_mut().dismiss(cx);
                    }
                });
                let entered = |state: &RefCell<TooltipState>, inside: bool, window: &mut Window| {
                    let mut state = state.borrow_mut();
                    if state.inside != inside {
                        (state.inside, state.hovered) = (inside, inside);
                        if inside {
                            state.show_again();
                        }
                        if state.is_wrong {
                            window.refresh();
                        }
                    }
                };
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        entered(&moved, bounds.contains(&event.position), window);
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                    if phase == DispatchPhase::Capture {
                        entered(&left, false, window);
                    }
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Shows `wanted` (the message and whether it warns) for a component at `origin` in `parent`,
    /// or nothing.
    pub fn show(&self, wanted: Option<(String, bool)>, origin: Point<Pixels>, top_inset: f32, parent: &Window, cx: &mut App) {
        let at = parent.bounds().origin + origin + point(px(self.offset_x), px(top_inset - GAP_ABOVE));
        let mut state = self.state.borrow_mut();
        if state.shown == wanted {
            // `componentMoved`.
            if let Some((popup, (_, warning))) = state.popup.as_ref().zip(wanted) {
                let size = popup.bounds().size;
                popup.place(Bounds::new(self::origin(Bounds::new(at, size), warning, cx), size), cx);
            }
            return;
        }
        state.dismiss(cx);
        state.keys = None;
        state.shown = wanted.clone();
        let Some((message, warning)) = wanted else { return };
        state.popup = Some(ValidationPopup::open(&message, warning, at, parent, cx));
        let (window, this) = (parent.window_handle(), Rc::downgrade(&self.state));
        state.keys = Some(cx.intercept_keystrokes(move |event, pressed, cx| {
            // `AbstractPopup.isCloseRequest`.
            let closes = event.keystroke.key == "escape" && !event.keystroke.modifiers.modified();
            if closes && pressed.window_handle() == window && this.upgrade().is_some_and(|state| state.borrow_mut().dismiss(cx)) {
                cx.stop_propagation();
            }
        }));
    }

    /// Closes the popup, as its dialog closes.
    pub fn close(&self, cx: &mut App) {
        let mut state = self.state.borrow_mut();
        state.dismiss(cx);
        (state.shown, state.keys) = (None, None);
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn long_messages_wrap(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window().clone();
        cx.update(|window, cx| {
            let around = crate::text_metrics::TEXT_PANE_CARET_WIDTH + 2. * INSET_X;
            let (lines, width, _) = layout("Name cannot be empty", false, window, cx);
            assert_eq!(lines.len(), 1);
            assert!(width < MAX_WIDTH);
            // One that wraps is as wide as may be, whatever its lines are.
            let (lines, width, _) = layout(&"wrapped ".repeat(20), false, window, cx);
            assert!(lines.len() > 1);
            assert_eq!(width, MAX_WIDTH + around);
            // A word that has no room on a line loses its end.
            let (lines, width, _) = layout(&format!("Cannot find {}", "folder/".repeat(40)), false, window, cx);
            assert_eq!((lines.len(), width), (2, MAX_WIDTH + around));
            assert!(lines[1].pieces.last().is_some_and(|piece| piece.text.ends_with("...")));
        });
    }
}
