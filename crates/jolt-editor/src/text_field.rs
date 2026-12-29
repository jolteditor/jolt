// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/EditorTextField.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaEditorTextFieldBorder.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/DarculaUIUtil.java (doPaint)

//! A one-line text field holding an editor (`EditorTextField`): the editor in the look and feel's
//! text field font, inside `DarculaEditorTextFieldBorder`: the field's background and a square
//! one-pixel outline two pixels in, and while focused the focus ring outside it.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, IntoElement, ParentElement, Render, Styled, Window, canvas, div, px,
};
use jolt_ui::ActiveTheme;
use jolt_ui::java2d;

use crate::{Document, Editor};

/// `DarculaEditorTextFieldBorder.getBorderInsets`: the editor's room inside the border.
pub const INSET_Y: f32 = 6.;
pub const INSET_X: f32 = 8.;
/// `getVisualPaddings`: the focus room around the outline, which layouts leave out.
pub const VISUAL_PADDING: f32 = 3.;
/// `DarculaUIUtil.BW` (`Component.focusWidth`) and `LW`.
const FOCUS_WIDTH: f32 = 2.;
const LINE_WIDTH: f32 = 1.;

pub use jolt_ui::form::Outline;

pub struct EditorTextField {
    editor: Entity<Editor>,
    outline: Option<Outline>,
    enabled: bool,
}

/// The editor of a one-line field holding `text`, in `TextField.font` (`setFontInheritedFromLAF`), which editors lay out with
/// fractional metrics.
pub fn field_editor(text: &str, window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::new(Arc::new(Document::from_text(text)), window, cx);
        editor.set_embedded("", cx);
        editor.set_one_line(cx);
        let theme = cx.theme();
        let font = jolt_ui::fonts::fractional_ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        editor.set_field_font(font, size, cx);
        // `EditorTextField.setupTextFieldEditor`: `setLineCursorWidth(1)`.
        editor.set_line_cursor_width(1., cx);
        editor
    })
}

impl EditorTextField {
    pub fn new(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = field_editor(text, window, cx);
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        Self { editor, outline: None, enabled: true }
    }

    /// Shows a validation outline in place of the border (`ComponentValidator` sets
    /// `JComponent.outline`), or none.
    pub fn set_outline(&mut self, outline: Option<Outline>, cx: &mut Context<Self>) {
        if self.outline != outline {
            self.outline = outline;
            cx.notify();
        }
    }

    /// A disabled field has no border and no caret, and its text is gray and can't be changed.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        self.editor.update(cx, |editor, cx| editor.set_enabled(enabled, cx));
        cx.notify();
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    pub fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text()
    }

    /// The width the field asks for: its text's inside the insets.
    pub fn preferred_width(&self, cx: &App) -> f32 {
        self.editor.read(cx).one_line_width(cx) + 2. * INSET_X
    }

    /// The field's height: a line of the font inside the insets.
    pub fn height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        metrics.height as f32 + 2. * INSET_Y
    }

    /// The text's baseline from the field's top.
    pub fn baseline(cx: &App) -> i32 {
        let theme = cx.theme();
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        INSET_Y as i32 + metrics.ascent
    }
}

impl Focusable for EditorTextField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl Render for EditorTextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = jolt_ui::popup_window::contains_focus(&self.editor.focus_handle(cx), window, cx);
        let theme = cx.theme();
        let background = theme.color_or("TextField.background", 0x191A1C);
        // `DarculaUIUtil.getOutlineColor`.
        let outline = if focused {
            theme.color_or("Component.focusedBorderColor", 0x3871E1)
        } else {
            theme.color_or("Component.borderColor", 0x40434A)
        };
        // `DarculaEditorTextFieldBorder`: a disabled one has neither.
        let ring = if self.enabled { jolt_ui::form::outline_ring(self.outline, focused, cx) } else { None };
        // An outline replaces the border line.
        let border_line = self.enabled && self.outline.is_none();
        // The border paints inside a pixel of the field; the outline the focus width in from that.
        let edge = 1.;
        let inner = edge + FOCUS_WIDTH;
        div()
            .relative()
            .size_full()
            .child(div().absolute().top(px(inner)).left(px(inner)).bottom(px(inner)).right(px(inner)).bg(background))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        if let Some(color) = ring {
                            let x = f32::from(bounds.origin.x) + edge;
                            let y = f32::from(bounds.origin.y) + edge;
                            let width = f32::from(bounds.size.width) - 2. * edge;
                            let height = f32::from(bounds.size.height) - 2. * edge;
                            // `DarculaUIUtil.doPaint` with no arc.
                            java2d::fill_even_odd(
                                &jolt_ui::darcula::do_paint(x, y, width, height, 0., FOCUS_WIDTH),
                                color,
                                bounds,
                                window,
                                cx,
                            );
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(border_line.then(|| {
                div()
                    .absolute()
                    .top(px(inner))
                    .left(px(inner))
                    .bottom(px(inner))
                    .right(px(inner))
                    .border(px(LINE_WIDTH))
                    .border_color(outline)
            }))
            .child(div().absolute().top(px(INSET_Y)).left(px(INSET_X)).bottom(px(INSET_Y)).right(px(INSET_X)).child(self.editor.clone()))
    }
}
