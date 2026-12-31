// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowMessageHistoryAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/VcsActionPromoter.java

//! The list of the last commit messages over a message's field, which shows the selected one.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AppContext as _, Bounds, Context, Entity, Focusable as _, IntoElement, Pixels, SharedString, Styled as _, Subscription, Window, px,
};
use jolt_editor::Editor;
use jolt_settings::commit_message_inspections::{InspectionProfile, MessageInspection};
use jolt_settings::vcs_configuration::{has_recent_messages, recent_messages};
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::{ActionKeystrokes, ContextMenu};
use jolt_ui::{ActionButton, popup_window};
use jolt_util::machine_path::MachinePath;

use crate::commit_message::set_message;
use crate::content_chooser::RETURN_SYMBOL;

pub(crate) const ACTION: &str = "Vcs.ShowMessageHistory";
const VISIBLE_ROWS: usize = 7;
/// Between the popup and the field.
const GAP: f32 = 3.;

/// Where a message's field is in its window.
#[derive(Clone, Default)]
pub(crate) struct FieldBounds(Rc<Cell<Bounds<Pixels>>>);

impl FieldBounds {
    /// Fills the field, which is positioned, to know its bounds.
    pub fn track(&self) -> impl IntoElement + use<> {
        let bounds = self.0.clone();
        gpui::canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
    }
}

/// The action's button, enabled when there are messages to show.
pub(crate) fn button(id: &'static str, root: &MachinePath) -> ActionButton {
    // `AllIcons.Vcs.History`, and `HistoryInline` in the commit toolbar.
    ActionButton::new(id, "expui/general/history.svg").action(ACTION, None).disabled(!has_recent_messages(root))
}

/// Runs `show` on the action's shortcut unless it says that the focus is elsewhere. In a message's editor it goes before the
/// editor's actions (`VcsActionPromoter`).
pub(crate) fn on_shortcut<V: 'static>(
    cx: &mut Context<V>,
    show: impl Fn(&mut V, &mut Window, &mut Context<V>) -> bool + 'static,
) -> Subscription {
    let view = cx.weak_entity();
    cx.intercept_keystrokes(move |event, window, cx| {
        if popup_window::owns_popup(window.window_handle().window_id()) || !ActionKeystrokes::matches(ACTION, &event.keystroke, cx) {
            return;
        }
        if view.update(cx, |view, cx| show(view, window, cx)).unwrap_or(false) {
            cx.stop_propagation();
        }
    })
}

/// A message in the list: its lines in one, as much of them as a subject may have (`getSubjectRightMargin`).
fn shown(message: &str, margin: usize) -> String {
    message.replace("\r\n", "\n").replace(['\n', '\r'], RETURN_SYMBOL).chars().take(margin).collect()
}

/// `actionPerformed`: the messages of the project at `root`, the last one first. The message shows the selected one, and what
/// it said before when none is chosen.
pub(crate) fn show<V: 'static>(
    view: &mut V,
    menu: fn(&mut V) -> &mut ContextMenu,
    root: &MachinePath,
    (message, field): (&Entity<Editor>, &FieldBounds),
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let messages: Rc<[String]> = recent_messages(root).into_iter().rev().collect();
    if messages.is_empty() {
        return;
    }
    let margin = InspectionProfile::read(root).of(MessageInspection::SubjectLimit).right_margin;
    let row = |(index, message): (usize, &String)| {
        let mut item = ListItem::new(index.to_string(), SharedString::from(shown(message, margin)));
        // `setNamerForFiltering`.
        item.indexed = Some(message.clone().into());
        ListEntry::Item(item)
    };
    let entries = messages.iter().enumerate().map(row).collect();
    let style = ListStyle {
        chooser: true,
        speed_search: true,
        // `setAutoPackHeightOnFiltering(false)`.
        keeps_size: true,
        max_rows: Some(VISIBLE_ROWS),
        ..ListStyle::default()
    };
    let selected = Rc::new(Cell::new(0));
    let preview = {
        // All previews are one step to undo (`previewCommandGroup`).
        let (message, messages, selected, is_step) = (message.downgrade(), messages.clone(), selected.clone(), Cell::new(false));
        move |index: usize, cx: &mut gpui::App| {
            let (Some(message), Some(text)) = (message.upgrade(), messages.get(index)) else { return };
            selected.set(index);
            if is_step.get() {
                message.update(cx, |editor, _| editor.join_next_step());
            }
            is_step.set(set_message(&message, text, cx) || is_step.get());
            message.update(cx, |editor, cx| editor.select_all_around_caret(cx));
        }
    };
    preview(0, cx);
    let popup = cx.new(|cx| {
        let list = ListPopup::new(None, entries, cx).with_style(style).with_speed_search();
        let on_key = move |keystroke: &gpui::Keystroke, cx: &mut gpui::App| {
            // `TextCopyProvider`.
            let copies = ActionKeystrokes::matches("$Copy", keystroke, cx);
            if let Some(text) = messages.get(selected.get()).filter(|_| copies) {
                jolt_ui::clipboard::write(text.clone(), cx);
            }
            copies
        };
        list.with_on_key(on_key).with_on_select(move |id, cx| {
            if let Ok(index) = id.parse() {
                preview(index, cx);
            }
        })
    });
    let mut position = field.0.get().origin;
    position.y -= px(GAP + popup.read(cx).size_for_window(window, cx).height);
    let is_chosen = Rc::new(Cell::new(false));
    let chosen = is_chosen.clone();
    let choose = move |_: &mut V, _: SharedString, _: &mut Window, _: &mut Context<V>| chosen.set(true);
    ContextMenu::show_popup(view, menu, popup, position, None, choose, window, cx);
    let message = message.clone();
    menu(view).on_close(move |cx| {
        let (message, is_chosen) = (message.clone(), is_chosen.clone());
        cx.defer(move |cx| {
            cx.with_window(message.entity_id(), |window, cx| message.focus_handle(cx).focus(window, cx));
            if !is_chosen.get() {
                message.update(cx, |editor, cx| editor.undo(cx));
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn messages_show_in_one_line() {
        assert_eq!(shown("Fix it\n\nBody\r\nend", 72), "Fix it⏎⏎Body⏎end");
        assert_eq!(shown(&"é".repeat(80), 72), "é".repeat(72));
    }
}
