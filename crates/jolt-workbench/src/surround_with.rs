// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/generation/surroundWith/SurroundWithHandler.java.

//! Surround With: a list of what can go around the selection or the caret's line, with what each would make of the text.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{App, Context, Entity, Task, Window};
use jolt_editor::{ContextAction, Editor};
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::popup_menu::ActionTexts;

use crate::editor_area::EditorArea;

pub(crate) const ACTION: &str = "SurroundWith";

/// `LangBundle`'s `hint.text.couldn.t.find.surround`.
const NOTHING: &str = "Couldn't find Surround With variants applicable to the current context";

/// The digits from 1 on, then 0, then the letters.
fn mnemonic(index: usize) -> char {
    let signs = b"1234567890ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    signs.get(index).map_or(' ', |sign| char::from(*sign))
}

/// Shows the list at the caret of `editor`, the file at `path`.
pub(crate) fn show(area: &mut EditorArea, editor: &Entity<Editor>, path: PathBuf, window: &mut Window, cx: &mut Context<EditorArea>) {
    let found = editor.update(cx, |editor, cx| {
        let found = editor.surroundings(cx);
        if found.is_empty() {
            editor.error_hint(NOTHING, cx);
        }
        found
    });
    if found.is_empty() {
        return;
    }
    let (position, line_top) = {
        let editor = editor.read(cx);
        (editor.popup_position(cx), editor.popup_line_top(cx))
    };
    let entries = found.iter().enumerate().map(|(index, with)| {
        let sign = mnemonic(index);
        ListEntry::Item(ListItem::new(index.to_string(), format!("{sign}. {}", with.name)).mnemonic(sign))
    });
    let entries = entries.collect();
    let actions = found.into_iter().map(|with| {
        let with = Rc::new(with);
        let (weak, chosen) = (editor.downgrade(), with.clone());
        let run = move |_: &mut Window, cx: &mut App| {
            weak.update(cx, |editor, cx| editor.surround(&chosen, cx)).ok();
        };
        let weak = editor.downgrade();
        let changed = move |cx: &mut App| Task::ready(weak.read_with(cx, |editor, _| editor.surrounded(&with)).ok());
        ContextAction { text: "".into(), fixes: None, run: Rc::new(run), changed: Some(Rc::new(changed)) }
    });
    let actions = actions.collect();
    let title = ActionTexts::message("messages.CodeInsightBundle", "surround.with.chooser.title", &[], cx).map(Into::into);
    let on_close = |editor: &Entity<Editor>, cx: &mut App| editor.update(cx, |editor, cx| editor.forget_surroundings(cx));
    let at = (position, Some(line_top.into()));
    area.show_with_previews(title, entries, actions, ListStyle::default(), at, (editor.clone(), path), on_close, window, cx);
}
