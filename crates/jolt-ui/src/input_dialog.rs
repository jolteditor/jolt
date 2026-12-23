// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/Messages.java
// - platform/platform-api/src/com/intellij/openapi/ui/panel/ComponentPanelBuilder.kt

//! A dialog that asks for a text (`Messages.showInputDialog`): a message, a field under it, OK and Cancel. OK is enabled
//! while the validator accepts the text without the blanks around it.

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};

use crate::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use crate::form::{BorderedField, FIELD_HEIGHT, field_width};
use crate::text_field::{TextField, TextFieldEvent};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `InputDialog.INPUT_DIALOG_COLUMNS`.
const COLUMNS: usize = 30;
/// The message's border (`createTextComponent`), below and at its right.
const MESSAGE_BOTTOM: f32 = 5.;
const MESSAGE_RIGHT: f32 = 20.;
/// The border of a comment under the dialog's panel (`ComponentPanelBuilder.computeCommentInsets`), above and at its left.
const COMMENT_TOP: f32 = 8.;
const COMMENT_LEFT: f32 = 2.;

struct InputDialog {
    message: SharedString,
    field: Entity<TextField>,
    width: f32,
    comment: Option<SharedString>,
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
}

impl Render for InputDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let metrics = metrics(cx);
        let baseline = metrics.label_baseline(0, metrics.height);
        let color = cx.theme().color_or("Label.foreground", 0xD1D3D9);
        let message = crate::form::text_at(self.message.clone(), 0., baseline, cx.theme().ui_font_size, color, cx);
        div()
            .relative()
            .size_full()
            .child(message)
            .child(
                div()
                    .absolute()
                    .top(px(metrics.height as f32 + MESSAGE_BOTTOM))
                    .left_0()
                    .w_full()
                    .child(BorderedField::new(self.field.clone(), self.width)),
            )
            .children(self.comment.as_ref().map(|text| {
                let (comment, height) = crate::form_layout::comment(text, cx);
                div().absolute().bottom_0().left(px(COMMENT_LEFT)).h(px(height)).child(comment)
            }))
    }
}

/// Shows the dialog over `parent`, with a comment under the field if there is one; `on_close` gets the text when it
/// closes with OK.
#[expect(clippy::too_many_arguments, reason = "`Messages.showInputDialog`'s")]
pub fn show(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    initial: &str,
    comment: Option<SharedString>,
    accepts: impl Fn(&str) -> bool + 'static,
    parent: &Window,
    on_close: impl FnOnce(String, &mut App) + 'static,
    cx: &mut App,
) {
    let message = message.into();
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let message_width = f32::from(java_string_width(&message, &font, theme.ui_font_size, parent)) + MESSAGE_RIGHT;
    let mut height = metrics(cx).height as f32 + MESSAGE_BOTTOM + FIELD_HEIGHT;
    let mut width = message_width.max(field_width(COLUMNS, parent, cx));
    if let Some(comment) = &comment {
        let line = f32::from(java_string_width(comment, &font, theme.ui_font_size - px(1.), parent));
        height += COMMENT_TOP + crate::form_layout::comment(comment, cx).1;
        width = width.max(COMMENT_LEFT + line);
    }
    let content = cx.new(|cx| {
        let field = cx.new(TextField::new);
        field.update(cx, |field, cx| field.set_text(initial, cx));
        cx.subscribe(&field, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
        InputDialog { message, field, width, comment }
    });
    let field = content.read(cx).field.clone();
    let accepts: Rc<dyn Fn(&App) -> bool> = Rc::new({
        let field = field.clone();
        move |cx| accepts(field.read(cx).text().trim())
    });
    let (enabled, closes) = (accepts.clone(), accepts);
    let ok = DialogButton::default("OK").enabled_when(move |cx| enabled(cx));
    let options = DialogOptions {
        title: title.into(),
        content: content.into(),
        content_size: gpui::size(width, height),
        content_min_size: Some(gpui::size(message_width, height)),
        buttons: vec![DialogButton::new("Cancel"), ok],
        help: false,
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        focus: Some(field.focus_handle(cx)),
        error: None,
        before_close: Some(Rc::new(move |result, _, cx| result != DialogResult::Button(1) || closes(cx))),
    };
    let close = move |result, cx: &mut App| {
        if result == DialogResult::Button(1) {
            on_close(field.read(cx).text().trim().to_owned(), cx);
        }
    };
    DialogWrapper::open(options, parent, close, cx);
}
