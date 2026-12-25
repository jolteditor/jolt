// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/IntroduceTargetChooser.java
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapHandler.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/GotoCustomRegionAction.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/CustomFoldingRegionsPopup.java

//! A list at the caret of what something can be done to, with the selected one highlighted in the editor.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, SharedString, Window};
use jolt_editor::{Editor, EditorEvent, Expressions};
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu};

use crate::editor_area::EditorArea;

/// `getTextFor`: the first line, or as much of it as this.
const LONGEST: usize = 100;

fn shortened(text: &str) -> SharedString {
    let line = text.lines().next().unwrap_or_default();
    let end = if line.len() < text.len() { None } else { line.char_indices().nth(LONGEST).map(|(end, _)| end) };
    let shown = &line[..end.unwrap_or(line.len())];
    if shown.len() < text.len() { format!("{shown} ...").into() } else { shown.to_owned().into() }
}

/// What there is to choose from.
pub(crate) struct Choices {
    pub title: Option<SharedString>,
    pub names: Vec<SharedString>,
    /// Typing filters them (`PopupChooserBuilder.setNamerForFiltering`).
    pub filters: bool,
}

/// Shows the list; `show` highlights the one with an index, or none, and `choose` does it.
pub(crate) fn show(
    area: &mut EditorArea,
    editor: &Entity<Editor>,
    choices: Choices,
    show: impl Fn(&mut Editor, Option<usize>, &mut Context<Editor>) + 'static,
    choose: impl Fn(&mut Editor, usize, &mut Window, &mut Context<Editor>) + 'static,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let (position, line_top) = {
        let editor = editor.read(cx);
        (editor.popup_position(cx), editor.popup_line_top(cx))
    };
    let Choices { title, names, filters } = choices;
    let entries = names.into_iter().enumerate().map(|(index, name)| ListEntry::Item(ListItem::new(index.to_string(), name))).collect();
    let style = ListStyle { speed_search: filters, above: Some(line_top.into()), chooser: true, ..ListStyle::default() };
    let show = Rc::new(show);
    let (weak, shown) = (editor.downgrade(), show.clone());
    let popup = cx.new(|cx| {
        let list = ListPopup::new(title, entries, cx).with_style(style);
        let list = if filters { list.with_speed_search() } else { list };
        list.with_on_select(move |id, cx| {
            weak.update(cx, |editor, cx| shown(editor, id.parse().ok(), cx)).ok();
        })
    });
    editor.update(cx, |editor, cx| show(editor, Some(0), cx));
    let (weak, is_chosen) = (editor.downgrade(), Rc::new(Cell::new(false)));
    let chosen = is_chosen.clone();
    let choose = move |_: &mut EditorArea, id: SharedString, window: &mut Window, cx: &mut Context<EditorArea>| {
        if let Ok(index) = id.parse() {
            chosen.set(true);
            weak.update(cx, |editor, cx| choose(editor, index, window, cx)).ok();
        }
    };
    ContextMenu::show_popup(area, |area| &mut area.context_menu, popup, position, style.above, choose, window, cx);
    let editor = editor.downgrade();
    area.context_menu.on_close(move |cx| {
        if !is_chosen.get() {
            editor.update(cx, |editor, cx| show(editor, None, cx)).ok();
        }
    });
}

/// The expressions that a postfix template can be for.
pub(crate) fn show_expressions(
    area: &mut EditorArea,
    editor: &Entity<Editor>,
    of: &Expressions,
    window: &mut Window,
    cx: &mut Context<EditorArea>,
) {
    let title = ActionTexts::message("messages.CodeInsightBundle", "dialog.title.expressions", &[], cx).map(SharedString::from);
    let names = of.texts().map(|text| shortened(&text)).collect();
    let (shown, chosen) = (of.clone(), of.clone());
    show(
        area,
        editor,
        Choices { title, names, filters: false },
        move |editor, index, cx| editor.show_expression(&shown, index, cx),
        move |editor, index, _, cx| editor.choose_expression(&chosen, index, cx),
        window,
        cx,
    );
}

/// `GotoCustomRegionAction`: the regions that comments name in the editor's file, to go to one.
pub(crate) fn show_named_regions(editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<EditorArea>) {
    let (found, editor) = (editor.read(cx).named_regions(cx), editor.clone());
    cx.spawn_in(window, async move |area, cx| {
        let regions = found.await;
        area.update_in(cx, |area, window, cx| {
            let message = |key: &str, cx: &App| ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default();
            if regions.is_empty() {
                let text = message("goto.custom.region.message.unavailable", cx);
                return editor.update(cx, |editor, cx| editor.information_hint(text, cx));
            }
            let title = message("goto.custom.region.command", cx);
            let names = regions.iter().map(|region| region.text.clone()).collect();
            let choose = move |editor: &mut Editor, index: usize, _: &mut Window, cx: &mut Context<Editor>| {
                if let Some(region) = regions.get(index) {
                    editor.go_to_region(region, cx);
                }
            };
            let choices = Choices { title: Some(title), names, filters: false };
            show(area, &editor, choices, |_, _, _| {}, choose, window, cx);
        })
        .ok();
    })
    .detach();
}

/// Shows the list that an editor asks for.
pub(crate) fn on_event(editor: &Entity<Editor>, event: &EditorEvent, cx: &mut Context<EditorArea>) {
    let EditorEvent::ChooseExpression(of) = event else { return };
    let (area, editor, of) = (cx.weak_entity(), editor.clone(), of.clone());
    cx.defer(move |cx| {
        cx.with_window(editor.entity_id(), |window, cx| {
            area.update(cx, |area, cx| show_expressions(area, &editor, &of, window, cx)).ok();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::shortened;

    #[test]
    fn long_texts_are_cut() {
        assert_eq!(shortened("a + b"), "a + b");
        assert_eq!(shortened("a(\n  b)"), "a( ...");
        assert_eq!(shortened(&"x".repeat(120)), format!("{} ...", "x".repeat(100)));
    }
}
