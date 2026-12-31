// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/rebase/log/GitNewCommitMessageActionDialog.kt.

//! The dialog for the message of a commit that is made anew: one that gets another message, or several that become one.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Size, Styled as _, Window, div, size,
};
use jolt_settings::vcs_configuration::save_commit_message;
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, ErrorCheck};
use jolt_ui::form_layout::{Row, layout_dialog};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::labeled_message::LabeledMessage;
use crate::log_view::GitLogView;

/// The message's `minimumSize`.
const LEAST_FIELD: Size<f32> = Size { width: 300., height: 60. };

pub(crate) struct NewCommitMessageDialog {
    message: Entity<LabeledMessage>,
}

/// What the dialog says and asks.
pub(crate) struct NewMessage {
    pub title: String,
    pub label: String,
    /// The message to start with.
    pub message: String,
    /// Why the commits can't be changed any more (`doValidate`), which the log tells.
    pub problem: Rc<ErrorCheck>,
    pub log: Entity<GitLogView>,
}

impl NewCommitMessageDialog {
    fn new(project: &MachinePath, label: SharedString, message: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| LabeledMessage::new(project, label, message, window, cx));
        cx.observe(&message, |_, _, cx| cx.notify()).detach();
        Self { message }
    }

    /// Asks for a message, and gives it to `done` when it is confirmed.
    pub fn show(project: &MachinePath, new: NewMessage, window: &mut Window, done: impl FnOnce(String, &mut App) + 'static, cx: &mut App) {
        let NewMessage { title, label, message: original, problem, log } = new;
        let content = cx.new(|cx| Self::new(project, label.into(), &original, window, cx));
        content.update(cx, |_, cx| cx.observe(&log, |_, _, cx| cx.notify()).detach());
        // `OkAction.doAction`: the problem is looked for once OK is pressed, and always from then on (`startTrackingValidation`).
        let is_tracking = Rc::new(Cell::new(false));
        let error = {
            let (problem, is_tracking) = (problem.clone(), is_tracking.clone());
            Rc::new(move |cx: &App| is_tracking.get().then(|| problem(cx)).flatten())
        };
        let before_close = {
            let content = content.downgrade();
            move |result: DialogResult, _: &mut Window, cx: &mut App| {
                let is_wrong = result == DialogResult::Button(1) && problem(cx).is_some();
                if is_wrong {
                    is_tracking.set(true);
                    content.update(cx, |_, cx| cx.notify()).ok();
                }
                !is_wrong
            }
        };
        let dialog = content.read(cx);
        let (message, focus) = (dialog.message.clone(), dialog.message.read(cx).focus(cx));
        let preferred = dialog.size_for(message.read(cx).preferred_size(cx), window, cx);
        let least = dialog.size_for(LEAST_FIELD, window, cx);
        let is_ok = {
            let (message, error) = (message.clone(), error.clone());
            move |cx: &App| error(cx).is_none() && !message.read(cx).text(cx).trim().is_empty()
        };
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK").enabled_when(is_ok)],
            focus: Some(focus),
            content_min_size: Some(least),
            place: Some(jolt_settings::window_state::dialog_place(project, "Git.Rebase.Log.Action.NewCommitMessage.Dialog", window, cx)),
            error: Some(error),
            before_close: Some(Rc::new(before_close)),
            modal: false,
            ..DialogOptions::new(title, content, size(preferred.width.max(least.width), preferred.height.max(least.height)))
        };
        let project: MachinePathBuf = project.to_owned();
        let closed = move |result, cx: &mut App| {
            let text = message.read(cx).text(cx);
            // `dispose`, however it closes.
            if text != original {
                save_commit_message(&project, &text);
            }
            if result == DialogResult::Button(1) {
                done(text, cx);
            }
        };
        DialogWrapper::open(options, window, closed, cx);
    }

    fn rows(&self, field: Size<f32>, window: &Window, cx: &App) -> Vec<Row> {
        LabeledMessage::rows(&self.message, field, window, cx).into()
    }

    /// The dialog's content with a field of this size.
    fn size_for(&self, field: Size<f32>, window: &Window, cx: &App) -> Size<f32> {
        let field = size(field.width.max(LEAST_FIELD.width), field.height.max(LEAST_FIELD.height));
        let (_, width, height) = layout_dialog(self.rows(field, window, cx), window, cx);
        size(width, height)
    }
}

impl Render for NewCommitMessageDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The field takes the room that the dialog has.
        let laid_out = |this: &mut Self, area: Size<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>| {
            let wide = size(f32::from(area.width), LEAST_FIELD.height);
            let around = this.size_for(wide, window, cx);
            let field = size(2. * wide.width - around.width, wide.height + f32::from(area.height) - around.height);
            let (form, _, _) = layout_dialog(this.rows(field, window, cx), window, cx);
            div().size_full().child(form)
        };
        jolt_ui::size_aware(cx.processor(laid_out))
    }
}
