// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapHandler.java.

//! Unwrap/Remove: the list of what can go around the caret.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{AppContext as _, Context, Entity, SharedString, Window};
use jolt_editor::Editor;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};

use crate::editor_area::EditorArea;

pub(crate) const ACTION: &str = "Unwrap";

/// Shows the list at the caret of `editor`, if there is something to choose from.
pub(crate) fn show(area: &mut EditorArea, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<EditorArea>) {
    let options = Rc::new(editor.read(cx).unwrappings());
    if options.is_empty() {
        return;
    }
    let (position, line_top) = {
        let editor = editor.read(cx);
        (editor.popup_position(cx), editor.popup_line_top(cx))
    };
    let entries = options.iter().enumerate().map(|(index, option)| ListEntry::Item(ListItem::new(index.to_string(), option.name.clone())));
    let style = ListStyle { speed_search: true, above: Some(line_top.into()), chooser: true, ..ListStyle::default() };
    let title = ActionTexts::message("messages.CodeInsightBundle", "unwrap.popup.title", &[], cx).map(SharedString::from);
    let option_of = |options: &[jolt_editor::unwrapping::Unwrapping], id: &str| options.get(id.parse::<usize>().ok()?).cloned();
    let (shown, weak) = (options.clone(), editor.downgrade());
    let popup = cx.new(|cx| {
        let list = ListPopup::new(title, entries.collect(), cx).with_style(style).with_speed_search();
        list.with_on_select(move |id, cx| {
            let option = option_of(&shown, id);
            weak.update(cx, |editor, cx| editor.show_unwrapping(option.as_ref(), cx)).ok();
        })
    });
    editor.update(cx, |editor, cx| editor.show_unwrapping(options.first(), cx));
    let (weak, is_chosen) = (editor.downgrade(), Rc::new(Cell::new(false)));
    let chosen = is_chosen.clone();
    let choose = move |_: &mut EditorArea, id: SharedString, _: &mut Window, cx: &mut Context<EditorArea>| {
        if let Some(option) = option_of(&options, &id) {
            chosen.set(true);
            weak.update(cx, |editor, cx| editor.unwrap(&option, cx)).ok();
        }
    };
    ContextMenu::show_popup(area, |area| &mut area.context_menu, popup, position, style.above, choose, window, cx);
    let editor = editor.downgrade();
    area.context_menu.on_close(move |cx| {
        if !is_chosen.get() {
            editor.update(cx, |editor, cx| editor.show_unwrapping(None, cx)).ok();
        }
    });
}
