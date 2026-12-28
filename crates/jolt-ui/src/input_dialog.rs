// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/Messages.java
// - platform/platform-api/src/com/intellij/openapi/ui/messages/MessageDialog.java (createIconPanel)
// - platform/platform-api/src/com/intellij/openapi/ui/panel/ComponentPanelBuilder.kt

//! A dialog that asks for a text (`Messages.showInputDialog`): a message, a field under it, OK and Cancel. OK is enabled
//! while the validator accepts the text without the blanks around it, and the validator may give an error to show.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};

use crate::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use crate::form::{BorderedField, field_height, field_width};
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

/// `AllIcons.General.QuestionDialog`, and the gap after it (`createIconPanel`).
const QUESTION_ICON: f32 = 28.;
const ICON_GAP: f32 = 15.;

struct InputDialog {
    has_icon: bool,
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
        let left = if self.has_icon { QUESTION_ICON + ICON_GAP } else { 0. };
        let entry = div()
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
                div().absolute().bottom_0().left(px(COMMENT_LEFT - left)).h(px(height)).child(comment)
            }));
        let icon = self
            .has_icon
            .then(|| div().absolute().left_0().top_0().child(crate::icon("expui/general/questionDialog.svg").size(px(QUESTION_ICON))));
        div().relative().size_full().children(icon).child(div().size_full().pl(px(left)).child(entry))
    }
}

/// Whether a text can be entered, and the error to show for it: as it is typed, or `closing` when OK is pressed, which an
/// error then prevents.
type Accepts = dyn Fn(&str) -> bool;
type TextError = dyn Fn(&str, bool, &App) -> Option<SharedString>;

/// What the dialog asks for (`InputDialog`, with its `InputValidator`). The texts are without the blanks around them.
pub struct InputDialogOptions {
    title: SharedString,
    message: SharedString,
    initial: String,
    comment: Option<SharedString>,
    has_icon: bool,
    ok: SharedString,
    accepts: Rc<Accepts>,
    error: Option<Rc<TextError>>,
}

impl InputDialogOptions {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            initial: String::new(),
            comment: None,
            has_icon: false,
            ok: "OK".into(),
            accepts: Rc::new(|_| true),
            error: None,
        }
    }

    pub fn initial(mut self, text: &str) -> Self {
        self.initial = text.to_owned();
        self
    }

    /// A comment under the field.
    pub fn comment(mut self, comment: Option<SharedString>) -> Self {
        self.comment = comment;
        self
    }

    /// The question mark at the left (`Messages.getQuestionIcon`).
    pub fn question(mut self) -> Self {
        self.has_icon = true;
        self
    }

    /// The text of the OK button.
    pub fn ok(mut self, text: impl Into<SharedString>) -> Self {
        self.ok = text.into();
        self
    }

    /// `InputValidator.checkInput`: OK is enabled for the texts this accepts.
    pub fn accepts(mut self, accepts: impl Fn(&str) -> bool + 'static) -> Self {
        self.accepts = Rc::new(accepts);
        self
    }

    /// `setErrorText`: the error shown above the buttons for a text as it is typed, and with `true` once OK is pressed.
    pub fn error(mut self, error: impl Fn(&str, bool, &App) -> Option<SharedString> + 'static) -> Self {
        self.error = Some(Rc::new(error));
        self
    }

    /// Shows the dialog over `parent`; `on_close` gets the text when it closes with OK.
    pub fn show(self, parent: &Window, on_close: impl FnOnce(String, &mut App) + 'static, cx: &mut App) {
        let Self { title, message, initial, comment, has_icon, ok, accepts, error } = self;
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let icon_room = if has_icon { QUESTION_ICON + ICON_GAP } else { 0. };
        let message_width = icon_room + f32::from(java_string_width(&message, &font, theme.ui_font_size, parent)) + MESSAGE_RIGHT;
        let mut height = metrics(cx).height as f32 + MESSAGE_BOTTOM + field_height(cx);
        let mut width = message_width.max(icon_room + field_width(COLUMNS, parent, cx));
        if let Some(comment) = &comment {
            let line = f32::from(java_string_width(comment, &font, theme.ui_font_size - px(1.), parent));
            height += COMMENT_TOP + crate::form_layout::comment(comment, cx).1;
            width = width.max(COMMENT_LEFT + line);
        }
        let shown_error: Rc<RefCell<Option<SharedString>>> = Rc::default();
        let content = cx.new(|cx| {
            let field = cx.new(TextField::new);
            field.update(cx, |field, cx| field.set_text(&initial, cx));
            let (typed, shown_error) = (error.clone(), shown_error.clone());
            cx.subscribe(&field, move |_, field, _: &TextFieldEvent, cx| {
                *shown_error.borrow_mut() = typed.as_ref().and_then(|error| error(field.read(cx).text().trim(), false, cx));
                cx.notify()
            })
            .detach();
            InputDialog { has_icon, message, field, width: width - icon_room, comment }
        });
        let field = content.read(cx).field.clone();
        let enabled = {
            let (accepts, field) = (accepts.clone(), field.clone());
            move |cx: &App| accepts(field.read(cx).text().trim())
        };
        let before_close = {
            let (field, shown_error) = (field.clone(), shown_error.clone());
            move |result, window: &mut Window, cx: &mut App| {
                if result != DialogResult::Button(1) {
                    return true;
                }
                let text = field.read(cx).text().trim().to_owned();
                *shown_error.borrow_mut() = error.as_ref().and_then(|error| error(&text, true, cx));
                window.refresh();
                shown_error.borrow().is_none() && accepts(&text)
            }
        };
        let options = DialogOptions {
            content_min_size: Some(gpui::size(message_width, height)),
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default(ok).enabled_when(enabled)],
            focus: Some(field.focus_handle(cx)),
            error: Some(Rc::new(move |_| shown_error.borrow().clone())),
            before_close: Some(Rc::new(before_close)),
            ..DialogOptions::new(title, content, gpui::size(width, height))
        };
        let close = move |result, cx: &mut App| {
            if result == DialogResult::Button(1) {
                on_close(field.read(cx).text().trim().to_owned(), cx);
            }
        };
        DialogWrapper::open(options, parent, close, cx);
    }
}
