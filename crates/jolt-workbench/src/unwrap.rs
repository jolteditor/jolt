// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapHandler.java.

//! Unwrap/Remove: the list of what can go around the caret.

use std::rc::Rc;

use gpui::{Context, Entity, SharedString, Window};
use jolt_editor::Editor;
use jolt_ui::popup_menu::ActionTexts;

use crate::editor_area::EditorArea;
use crate::target_chooser;

pub(crate) const ACTION: &str = "Unwrap";

/// Shows the list at the caret of `editor`, if there is something to choose from.
pub(crate) fn show(area: &mut EditorArea, editor: &Entity<Editor>, window: &mut Window, cx: &mut Context<EditorArea>) {
    let options = Rc::new(editor.read(cx).unwrappings());
    if options.is_empty() {
        return;
    }
    let names = options.iter().map(|option| option.name.clone().into()).collect();
    let title = ActionTexts::message("messages.CodeInsightBundle", "unwrap.popup.title", &[], cx).map(SharedString::from);
    let shown = options.clone();
    target_chooser::show(
        area,
        editor,
        target_chooser::Choices { title, names, filters: true },
        move |editor, index, cx| editor.show_unwrapping(index.and_then(|index| shown.get(index)), cx),
        move |editor, index, window, cx| {
            if let Some(option) = options.get(index).cloned() {
                editor.change_with_access(move |editor, _, cx| editor.unwrap(&option, cx), window, cx);
            }
        },
        window,
        cx,
    );
}
