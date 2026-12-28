// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/rebase/interactive/dialog/view/CommitMessageCellEditor.kt.

//! Editing a commit's message in the list of a rebase: a message field in the commit's row, which the mouse makes higher.

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, Keystroke, MouseButton,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Styled as _, Subscription, WeakEntity, Window, canvas, div, px,
};
use jolt_git::RebaseAction;
use jolt_settings::ProjectProperties;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::CancelDialog;
use jolt_ui::text_metrics::FontMetrics;
use jolt_ui::{ActiveTheme as _, Insets, current_theme};

use super::cells::CELL_HEIGHT;
use super::{GIT, InteractiveRebaseDialog, MESSAGE_HEIGHT, SUBJECT_COLUMN};
use crate::commit_message::{self, CommitMessage, message_text, set_message};
use crate::main_menu::{git_message, message};

/// `DEFAULT_COMMIT_MESSAGE_HEIGHT`, `HINT_HEIGHT`.
pub(super) const LEAST_HEIGHT: f32 = CELL_HEIGHT * 5.;
const HINT_HEIGHT: f32 = 17.;
/// The panel's empty edges at the top and right, its line, and the field's empty left edge.
const GAP: f32 = 6.;
const LINE: f32 = 1.;

/// A commit's message that is being edited in its row.
pub(super) struct Editing {
    pub row: usize,
    field: Entity<CommitMessage>,
    /// The commit's message as the editing began.
    before: String,
    _blur: Subscription,
}

impl Editing {
    /// The panel in the commit's row (`getTableCellEditorComponent`).
    pub fn render(&self, dialog: WeakEntity<InteractiveRebaseDialog>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let resize = div().absolute().left_0().right_0().bottom_0().h(px(HINT_HEIGHT)).cursor(CursorStyle::ResizeUpDown);
        let field = div().occlude().flex_1().min_h_0().pl(px(GAP)).bg(current_theme::editor::background(theme)).child(self.field.clone());
        let panel = div()
            .size_full()
            .border(px(LINE))
            .border_color(theme.color_or("Borders.color", 0x26282C))
            .flex()
            .flex_col()
            .child(field)
            .child(hint(cx));
        div()
            .relative()
            .size_full()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .bg(current_theme::table::background(theme))
            .pt(px(GAP))
            .pr(px(GAP))
            // `HeightResizeMouseListener`: wherever the panel itself is pressed.
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                cx.stop_propagation();
                dialog.update(cx, |this, _| this.resizing = Some((event.position.y, this.state.borrow().height))).ok();
            })
            .child(panel)
            .child(resize)
            .into_any_element()
    }
}

/// `createHint`: the line under the message, as popups advertise something.
fn hint(cx: &App) -> Div {
    let theme = cx.theme();
    let mac = cfg!(target_os = "macos");
    let key = jolt_ui::keymap_text::shortcut_text(&[(!mac, false, false, mac, "enter")]);
    let size = jolt_ui::fonts::relative_size(theme.ui_font_size, theme.int("Popup.Advertiser.fontSizeOffset", -2)).max(px(11.));
    let insets = theme.insets("SearchEverywhere.Advertiser.borderInsets", Insets::new(6, 20, 6, 20));
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let (top, bottom) = (f32::from(insets.top) as i32, f32::from(insets.bottom) as i32);
    let baseline = metrics.label_baseline(top, HINT_HEIGHT as i32 - top - bottom);
    let text = div()
        .absolute()
        .left(insets.left)
        .top(metrics.top_for_baseline(baseline))
        .text_size(size)
        .line_height(metrics.line_height())
        .whitespace_nowrap()
        .child(message(GIT, "rebase.interactive.dialog.reword.hint.text", &[&key], cx));
    div()
        .relative()
        .flex_none()
        .h(px(HINT_HEIGHT))
        .overflow_hidden()
        .bg(theme.color_or("SearchEverywhere.Advertiser.background", 0xF2F2F2))
        .text_color(theme.color_or("SearchEverywhere.Advertiser.foreground", 0x808080))
        .child(text)
}

impl InteractiveRebaseDialog {
    /// Lets a commit's message be edited in its row (`TableUtil.editCellAt`).
    pub(super) fn edit_message(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_message(window, cx);
        let (commit, before) = {
            let state = self.state.borrow();
            let model = state.list.model();
            let Some(message) = model.message(row) else { return };
            (model.elements()[row].entry.commit.clone(), message.trim_end().to_owned())
        };
        let field = match self.fields.get(&commit) {
            Some(field) => field.clone(),
            None => {
                let field = commit_message::field(&self.root, &before, "", window, cx);
                self.fields.insert(commit, field.clone());
                field
            }
        };
        let editor = field.read(cx).editor().clone();
        set_message(&editor, &before, cx);
        let focus = gpui::Focusable::focus_handle(&editor, cx);
        // Another window that takes the focus gives it back.
        let blur = cx.on_blur(&focus, window, |this, window, cx| {
            if window.is_window_active() {
                this.apply_message(window, cx);
            }
        });
        self.state.borrow_mut().editing = Some(Editing { row, field, before, _blur: blur });
        let height = self.state.borrow().height;
        self.set_row_height(row, height, cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn set_row_height(&mut self, row: usize, height: f32, cx: &mut Context<Self>) {
        self.state.borrow_mut().heights.insert(row, height);
        self.table.update(cx, |table, cx| table.set_row_height(row, Some(height), cx));
    }

    /// What was typed over the edited message, unless that is the same.
    pub(super) fn typed_text(&self, cx: &App) -> Option<String> {
        let state = self.state.borrow();
        let editing = state.editing.as_ref()?;
        Some(message_text(editing.field.read(cx).editor(), cx)).filter(|text| *text != editing.before)
    }

    /// Ends the editing, whose row gets the height of one that was never edited but for a pixel (`DEFAULT_CELL_HEIGHT`).
    fn end_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Editing> {
        let editing = self.state.borrow_mut().editing.take()?;
        self.resizing = None;
        self.set_row_height(editing.row, CELL_HEIGHT, cx);
        let editor = editing.field.read(cx).editor().clone();
        if gpui::Focusable::focus_handle(&editor, cx).contains_focused(window, cx) {
            let table = gpui::Focusable::focus_handle(&self.table, cx);
            window.focus(&table, cx);
        }
        cx.notify();
        Some(editing)
    }

    /// `stopCellEditing`: the commit gets the message, or stays as it is with its own.
    pub(super) fn apply_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.end_editing(window, cx) else { return };
        let text = message_text(editing.field.read(cx).editor(), cx);
        let action = {
            let state = self.state.borrow();
            let element = &state.list.model().elements()[editing.row];
            let is_own = element.entry.message.as_deref().is_some_and(|own| own.trim_end() == text);
            let action = if is_own { RebaseAction::Pick } else { RebaseAction::Reword(text) };
            Some(action).filter(|action| *action != element.action)
        };
        let Some(action) = action else { return };
        self.state.borrow_mut().list.update(|model| match action {
            RebaseAction::Reword(text) => model.reword(editing.row, text),
            _ => model.pick(&[editing.row]),
        });
        self.changed(cx);
    }

    /// `GitRebaseCommitsTableView.removeEditor`: the same, once it is clear that the text may go, and what is to be done `then`.
    pub(super) fn cancel_message(
        &mut self,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.typed_text(cx).is_none() {
            self.end_editing(window, cx);
            return then(self, window, cx);
        }
        let options = AlertOptions {
            title: git_message("rebase.interactive.dialog.cancel.reword.warning.title", cx).into(),
            message: git_message("rebase.interactive.dialog.cancel.reword.warning.body", cx).into(),
            options: vec![
                git_message("rebase.interactive.dialog.cancel.reword.warning.cancel", cx).into(),
                git_message("rebase.interactive.dialog.cancel.reword.warning.continue", cx).into(),
            ],
            default: 0,
            icon: AlertIcon::Warning,
            do_not_ask: None,
            help: None,
        };
        let (this, dialog) = (cx.weak_entity(), window.window_handle());
        let answered = move |chosen: Option<usize>, cx: &mut App| {
            if chosen != Some(0) {
                return;
            }
            let drop = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.end_editing(window, cx);
                then(this, window, cx);
            };
            dialog.update(cx, |_, window, cx| this.update(cx, |this, cx| drop(this, window, cx)).ok()).ok();
        };
        AlertDialog::show(options, window, answered, cx);
    }

    /// The keys while a message is edited: Control or Command and Enter end it.
    pub(super) fn message_key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_here = self.state.borrow().editing.as_ref().is_some_and(|editing| {
            let editor = editing.field.read(cx).editor().clone();
            gpui::Focusable::focus_handle(&editor, cx).is_focused(window)
        });
        let applies = ["cmd-enter", "ctrl-enter"]
            .into_iter()
            .filter_map(|key| Keystroke::parse(key).ok())
            .any(|key| key.key == stroke.key && key.modifiers == stroke.modifiers);
        if is_here && applies {
            self.apply_message(window, cx);
        }
        is_here && applies
    }

    /// Escape in the edited message, and the mouse that changes its height.
    pub(super) fn with_message_keys(&self, content: Div, cx: &mut Context<Self>) -> Div {
        let this = cx.weak_entity();
        let follow = move |_: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let released = this.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    this.update(cx, |this, cx| this.resize_message(event, cx)).ok();
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    released.update(cx, |this, _| this.resizing = None).ok();
                }
            });
        };
        content.child(canvas(|_, _, _| {}, follow).absolute().size_0()).on_action(cx.listener(|this, _: &CancelDialog, window, cx| {
            if this.state.borrow().editing.is_some() { this.cancel_message(|_, _, _| {}, window, cx) } else { cx.propagate() }
        }))
    }

    /// `mouseDragged`: the height goes on from what the mouse asked for, below the least one, too.
    fn resize_message(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((from, wanted)) = self.resizing.filter(|_| event.pressed_button == Some(MouseButton::Left)) else { return };
        let wanted = wanted + f32::from(event.position.y - from).round();
        self.resizing = Some((event.position.y, wanted));
        let Some(row) = self.state.borrow().editing.as_ref().map(|editing| editing.row) else { return };
        let height = wanted.max(LEAST_HEIGHT);
        self.state.borrow_mut().height = height;
        // `PropertiesComponent.setValue(name, value, default)`: nothing for the default.
        let kept = if height == LEAST_HEIGHT { serde_json::Value::Null } else { height.into() };
        ProjectProperties::set(&self.root, MESSAGE_HEIGHT, kept);
        self.set_row_height(row, height, cx);
    }
}

/// The columns that can be edited.
pub(super) fn is_editable(column: usize) -> bool {
    column == SUBJECT_COLUMN
}
