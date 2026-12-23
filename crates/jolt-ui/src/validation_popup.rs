// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/openapi/ui/ComponentValidator.java.

//! The popup `ComponentValidator` shows over a component with a validation error or warning
//! while the component has the focus: the message in a pane of the error (or warning) colors,
//! 40 pixels in from the component's left and 6 above it, in a popup window of its own (it may
//! rise over the dialog's title) with a border of the same kind. It takes no focus.

use gpui::{
    App, AppContext as _, Bounds, Context, IntoElement, ParentElement, Pixels, Point, Render, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, px, size,
};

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
/// `Caret.width`, which a text pane's preferred width makes room for.
const CARET_WIDTH: f32 = 1.;

pub struct ValidationPopup {
    lines: Vec<Line>,
    warning: bool,
}

/// The message's lines and the popup's size (`convertMessage`: wider text wraps at the maximum
/// width), the HTML line breaks breaking lines.
fn layout(message: &str, warning: bool, window: &Window, cx: &App) -> (Vec<Line>, f32, f32) {
    let theme = cx.theme();
    let size = theme.ui_font_size;
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let foreground = colors(warning, cx).2;
    let text = message.replace("<br/>", "\n").replace("<br>", "\n");
    let measure = |line: &str| f32::from(crate::text_metrics::java_string_width(line, &font, size, window));
    let widest = text.lines().map(measure).fold(0., f32::max);
    // A narrower text has no width set, so it never wraps.
    let wrap = if widest > MAX_WIDTH { MAX_WIDTH } else { f32::MAX };
    let lines = wrapped_text::layout(&[Run::new(text, font.clone(), foreground)], wrap, size, true, window, cx);
    let width = lines.iter().map(|line| line.pieces.last().map_or(0., |piece| piece.x + measure(&piece.text))).fold(0., f32::max).ceil();
    let height = wrapped_text::height(&lines);
    // `BasicTextUI.getPreferredSize` adds the caret's width to the text's.
    (lines, width + CARET_WIDTH + 2. * INSET_X, height + 2. * INSET_Y)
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
    /// Opens the popup for a component whose top left is at `origin` in `parent` and whose top
    /// inset is `top_inset`, `offset_x` in from its left.
    pub fn open(
        message: &str,
        warning: bool,
        offset_x: f32,
        origin: Point<Pixels>,
        top_inset: f32,
        parent: &Window,
        cx: &mut App,
    ) -> gpui::Task<anyhow::Result<WindowHandle<Self>>> {
        let (lines, width, height) = layout(message, warning, parent, cx);
        let drawn = crate::popup_window::content_border(Some(colors(warning, cx).1), cx);
        let border = 2. * crate::popup_window::border_inset(drawn);
        let window_size = size(px(width + border), px(height + border));
        let parent_origin = parent.bounds().origin;
        let position = point(parent_origin.x + origin.x + px(offset_x), parent_origin.y + origin.y + px(top_inset - GAP_ABOVE - height));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(crate::popup_window::shown_at(position, drawn), window_size))),
            titlebar: None,
            focus: false,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            // A heavyweight popup (`ComponentValidator.createPopup`): its own border color.
            let (_, border, _) = colors(warning, cx);
            crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
            crate::drag_image::make_unfocusable(window);
            cx.new(|_| Self { lines, warning })
        })
    }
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

/// A component's validation popup as `ComponentValidator` keeps it: shown while a message is
/// wanted (the component has the focus and is invalid), replaced when the message changes, and
/// closed otherwise. A popup that opens after another change outdated it closes again.
pub struct ValidationTooltip {
    state: std::rc::Rc<std::cell::RefCell<TooltipState>>,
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
    /// Counts the changes: a popup opened for an earlier one is out of date even with the same
    /// message.
    change: usize,
    window: Option<WindowHandle<ValidationPopup>>,
}

impl ValidationTooltip {
    /// One level with its component's left (`NewItemSimplePopupPanel.setMessage`).
    pub fn at_left() -> Self {
        Self { offset_x: 0., ..Default::default() }
    }

    /// Shows `wanted` (the message and whether it warns) for a component at `origin` in `parent`,
    /// or nothing.
    pub fn show(&self, wanted: Option<(String, bool)>, origin: Point<Pixels>, top_inset: f32, parent: &Window, cx: &mut App) {
        if self.state.borrow().shown == wanted {
            return;
        }
        let (old, change) = {
            let mut state = self.state.borrow_mut();
            state.shown = wanted.clone();
            state.change += 1;
            (state.window.take(), state.change)
        };
        let state = self.state.clone();
        let parent = parent.window_handle();
        let offset_x = self.offset_x;
        cx.defer(move |cx| {
            if let Some(old) = old {
                old.update(cx, |_, window, _| window.remove_window()).ok();
            }
            let Some((message, warning)) = wanted else { return };
            let Ok(task) =
                cx.update_window(parent, |_, window, cx| ValidationPopup::open(&message, warning, offset_x, origin, top_inset, window, cx))
            else {
                return;
            };
            cx.spawn(async move |cx| {
                let Ok(popup) = task.await else { return };
                cx.update(|cx| {
                    let current = state.borrow().change == change;
                    if current {
                        state.borrow_mut().window = Some(popup);
                    } else {
                        popup.update(cx, |_, window, _| window.remove_window()).ok();
                    }
                });
            })
            .detach();
        });
    }

    /// Closes the popup, as its dialog closes.
    pub fn close(&self, cx: &mut App) {
        let window = {
            let mut state = self.state.borrow_mut();
            state.shown = None;
            state.change += 1;
            state.window.take()
        };
        if let Some(window) = window {
            window.update(cx, |_, window, _| window.remove_window()).ok();
        }
    }
}
