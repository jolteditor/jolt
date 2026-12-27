// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/ShowIntentionActionsHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/IntentionListStep.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/CachedIntentions.java

//! Lists of what can be done in an editor's text, with what each would change beside them.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Pixels, Point, SharedString, Window};
use jolt_editor::{CommandPreview, ContextAction, Editor, Severity};
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::{ActionKeystrokes, ContextMenu};

use crate::intention_preview::{IntentionPreview, Previewed, PreviewedList, advertisement};

/// The menu of a view that shows lists.
type MenuOf<V> = fn(&mut V) -> &mut ContextMenu;

/// `ShowIntentionActionsHandler.invoke`: finds what can be done at the caret for `then`, unless the caret or the text has
/// changed by the time it is known.
pub(crate) fn find<V: 'static>(
    editor: &Entity<Editor>,
    then: impl FnOnce(&mut V, Vec<ContextAction>, &mut Window, &mut Context<V>) + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let asked = match editor.read(cx).known_actions() {
        // The light bulb's.
        Some(actions) => Some(gpui::Task::ready(actions)),
        None => editor.update(cx, |editor, cx| editor.context_actions(cx)),
    };
    let state = |editor: &Entity<Editor>, cx: &App| {
        let editor = editor.read(cx);
        (editor.document().clone(), editor.caret_offset(), editor.selection())
    };
    let (editor, before) = (editor.clone(), state(editor, cx));
    cx.spawn_in(window, async move |this, cx| {
        let actions = match asked {
            Some(asked) => asked.await,
            None => Vec::new(),
        };
        this.update_in(cx, |this, window, cx| {
            let now = state(&editor, cx);
            if Arc::ptr_eq(&now.0, &before.0) && (now.1, now.2) == (before.1, before.2) {
                then(this, actions, window, cx);
            }
        })
        .ok();
    })
    .detach();
}

/// `showIntentionHint`: the list of `actions`, which can be done at the caret of `editor`, the file `file`. The light bulb
/// shows with it.
pub(crate) fn show_at_caret<V: 'static>(
    view: &mut V,
    menu: MenuOf<V>,
    actions: Vec<ContextAction>,
    (editor, file): (Entity<Editor>, PathBuf),
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let at_bulb = editor.update(cx, |editor, cx| editor.list_actions(&actions, cx));
    let place = match at_bulb {
        Some(place) => (place, None),
        None => {
            let editor = editor.read(cx);
            (editor.popup_position(cx), Some(editor.popup_line_top(cx).into()))
        }
    };
    let style = ListStyle { choosing_action: Some("ShowIntentionActions"), speed_search: true, ..ListStyle::default() };
    let entries = entries(&actions);
    let on_close = |editor: &Entity<Editor>, cx: &mut App| editor.update(cx, |editor, cx| editor.actions_closed(cx));
    show_with_previews(view, menu, (None, style), (entries, actions), place, (editor, file), on_close, window, cx);
}

/// A list of actions with what each would change beside it (`PreviewHandler`). An entry's ID is its action's place. The list
/// goes to a place in the window, or to its other side of the line whose top is given too.
#[expect(clippy::too_many_arguments)]
pub(crate) fn show_with_previews<V: 'static>(
    view: &mut V,
    menu: MenuOf<V>,
    (title, style): (Option<SharedString>, ListStyle),
    (entries, actions): (Vec<ListEntry>, Vec<ContextAction>),
    (position, above): (Point<Pixels>, Option<f32>),
    (editor, file): (Entity<Editor>, PathBuf),
    on_close: impl Fn(&Entity<Editor>, &mut App) + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let preview: Rc<RefCell<Option<Entity<IntentionPreview>>>> = Rc::default();
    let (selected, toggled) = (preview.clone(), preview.clone());
    let popup = cx.new(|cx| {
        let list = ListPopup::new(title, entries, cx).with_style(style).with_ad_text(advertisement(cx));
        let list = list.with_on_select(move |_, cx| {
            if let Some(preview) = selected.borrow().clone() {
                preview.update(cx, |preview, cx| preview.update(cx));
            }
        });
        list.with_on_key(move |keystroke, cx| {
            let toggles = ActionKeystrokes::matches("QuickJavaDoc", keystroke, cx);
            if let Some(preview) = toggled.borrow().clone().filter(|_| toggles) {
                // It reads the list.
                cx.defer(move |cx| preview.update(cx, |preview, cx| preview.toggle(cx)));
            }
            toggles
        })
    });
    let list = popup.clone();
    let (document, shown) = (editor.read(cx).document().clone(), actions.clone());
    let choose = move |_: &mut V, id: SharedString, window: &mut Window, cx: &mut Context<V>| {
        if let Some(action) = id.parse::<usize>().ok().and_then(|index| actions.get(index)) {
            let run = action.run.clone();
            // It may change this view.
            window.defer(cx, move |window, cx| run(window, cx));
        }
    };
    ContextMenu::show_popup(view, menu, popup, position, above, choose, window, cx);
    let previewed: PreviewedList = Rc::new(move |cx| {
        let list = list.read(cx);
        let of_action = |key: SharedString| {
            let changed = shown.get(key.parse::<usize>().ok()?)?.changed.clone();
            let preview = changed.map(|changed| CommandPreview::Changed { of: document.clone(), changed, unchanged: None });
            Some(Previewed { key, preview })
        };
        (list.selected_id().and_then(|id| of_action(id.clone().into())), list.screen_bounds())
    });
    *preview.borrow_mut() = Some(cx.new(|cx| IntentionPreview::new(file, previewed, cx)));
    let editor = editor.downgrade();
    menu(view).on_close(move |cx| {
        if let Some(editor) = editor.upgrade() {
            on_close(&editor, cx);
        }
        if let Some(preview) = preview.take() {
            preview.update(cx, |preview, cx| preview.close(cx));
        }
    });
}

/// The actions by group (`IntentionGroup`), a line between groups, each with its place in `actions`
/// as its ID.
fn entries(actions: &[ContextAction]) -> Vec<ListEntry> {
    // `fillIntentionsInfoForHighlightInfo`: beside an error, the fixes of the lesser problems are in
    // its group.
    let error = actions.iter().any(|action| action.fixes == Some(Severity::Error));
    let mut entries = Vec::new();
    for (index, action) in actions.iter().enumerate() {
        let group = |action: &ContextAction| (action.fixes.is_some(), action.is_notice);
        if index > 0 && group(action) != group(&actions[index - 1]) {
            entries.push(ListEntry::Separator);
        }
        let mut item = ListItem::new(index.to_string(), action.text.clone());
        item.shortcut = action.shortcut.clone();
        // `CachedIntentions.getIcon`.
        entries.push(ListEntry::Item(match action.fixes {
            Some(_) if error => item.icon("expui/codeInsight/quickfixBulb.svg"),
            Some(_) => item.icon("expui/codeInsight/intentionBulb.svg"),
            None if action.is_notice => item.icon("expui/codeInsight/intentionBulb.svg"),
            None => item,
        }));
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixes_are_a_group_with_icons() {
        let action = |fixes| ContextAction { fixes, ..ContextAction::new("Do", |_, _| {}) };
        let shown = |actions: &[Option<Severity>]| -> Vec<Option<String>> {
            let actions: Vec<_> = actions.iter().copied().map(action).collect();
            let entries = entries(&actions).into_iter().map(|entry| match entry {
                ListEntry::Item(item) => item.icon.map(|icon| icon.to_string()),
                _ => Some("-".into()),
            });
            entries.collect()
        };
        let bulb = |name: &str| Some(format!("expui/codeInsight/{name}.svg"));
        let (quick, plain, line) = (bulb("quickfixBulb"), bulb("intentionBulb"), Some("-".to_owned()));
        assert_eq!(shown(&[Some(Severity::Error), Some(Severity::Warning), None]), [quick.clone(), quick, line.clone(), None]);
        assert_eq!(shown(&[Some(Severity::Warning), None]), [plain, line, None]);
        // A banner's.
        let notice = ContextAction { is_notice: true, ..action(None) };
        let entries = entries(&[action(Some(Severity::Error)), notice, action(None)]);
        assert_eq!(entries.iter().filter(|entry| matches!(entry, ListEntry::Separator)).count(), 2);
    }
}
