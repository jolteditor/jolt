// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/rebase/log/GitNewCommitMessageActionDialog.kt.

//! A commit's message in a dialog: its field under a label, with the button of the last messages at the label's right
//! (`commitMessageWithLabelAndToolbar`).

use gpui::{
    App, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, SharedString, Size, Styled as _,
    Subscription, Window, div, px, size,
};
use jolt_editor::{Editor, Excerpt};
use jolt_ui::ActiveTheme as _;
use jolt_ui::form_layout::{Cell, Padding, Row};
use jolt_ui::popup_menu::ContextMenu;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::commit_message::{self, CommitMessage, message_text};
use crate::message_history::{self, FieldBounds};

/// The field's border (`EditorTablessBorder`, a `SideBorder` on all sides).
const BORDER: f32 = 1.;
/// The gap between the label and the toolbar (`DEFAULT_GAP`).
const TOOLBAR_GAP: f32 = 16.;

pub(crate) struct LabeledMessage {
    project: MachinePathBuf,
    label: SharedString,
    field: Entity<CommitMessage>,
    editor: Entity<Editor>,
    bounds: FieldBounds,
    menu: ContextMenu,
    _subscriptions: [Subscription; 2],
}

impl LabeledMessage {
    pub fn new(project: &MachinePath, label: impl Into<SharedString>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let field = commit_message::field(project, text, "", window, cx);
        let editor = field.read(cx).editor().clone();
        let changed = cx.observe(&editor, |_, _, cx| cx.notify());
        let history = message_history::on_shortcut(cx, |this: &mut Self, window, cx| {
            // Only the message is a `COMMIT_MESSAGE_CONTROL`.
            let is_here = this.editor.focus_handle(cx).is_focused(window);
            if is_here {
                this.show_history(window, cx);
            }
            is_here
        });
        Self {
            project: project.to_owned(),
            label: label.into(),
            field,
            editor,
            bounds: FieldBounds::default(),
            menu: ContextMenu::default(),
            _subscriptions: [changed, history],
        }
    }

    pub fn editor(&self) -> &Entity<Editor> {
        &self.editor
    }

    /// `getComment`.
    pub fn text(&self, cx: &App) -> String {
        message_text(&self.editor, cx)
    }

    pub fn focus(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }

    /// The size at which the field shows all of the message.
    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        let (width, height) = Excerpt::wrapped_field_size(self.editor.read(cx).document(), cx);
        size(width + 2. * BORDER, height + 2. * BORDER)
    }

    fn show_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (project, editor, bounds) = (self.project.clone(), self.editor.clone(), self.bounds.clone());
        message_history::show(self, |this| &mut this.menu, &project, (&editor, &bounds), window, cx);
    }

    /// The label's and the field's row for a field of this size.
    pub fn rows(this: &Entity<Self>, field: Size<f32>, window: &Window, cx: &App) -> [Row; 2] {
        let view = this.downgrade();
        let button = message_history::button("message-history", &this.read(cx).project)
            .on_click(move |_, window, cx| _ = view.update(cx, |this, cx| this.show_history(window, cx)));
        let (width, height) = (jolt_ui::action_toolbar::BUTTON_WIDTH, jolt_ui::action_toolbar::BUTTON_HEIGHT);
        let mut label = Cell::label(this.read(cx).label.clone(), window, cx);
        label.width = label.width.max(field.width - TOOLBAR_GAP - width);
        label.right_gap = Some(TOOLBAR_GAP);
        let mut message = Cell::new(this.clone(), field.width, field.height, Padding::default(), None);
        // `CommitMessage` is a panel: the DSL gives it no component gaps.
        message.is_panel = true;
        [Row::new(vec![label, Cell::new(button, width, height, Padding::default(), None)]), Row::new(vec![message])]
    }
}

impl Render for LabeledMessage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .border(px(BORDER))
            .border_color(cx.theme().color_or("Borders.color", 0x26282C))
            .bg(jolt_ui::current_theme::editor::background(cx.theme()))
            .child(self.bounds.track())
            .child(self.field.clone())
            .children(self.menu.render(window))
    }
}
