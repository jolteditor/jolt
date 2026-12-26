// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/ui/CommitMessage.java.

//! The field for a commit's message.

use std::sync::Arc;

use gpui::{App, AppContext as _, Entity, SharedString, Window};
use jolt_editor::{Document, Editor};

/// `createCommitMessageEditor`: plain text in the editors' font, its lines wrapped at the field's width.
pub(crate) fn editor(text: &str, placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::new(Arc::new(Document::from_text(text)), window, cx);
        editor.set_embedded(placeholder, cx);
        // `SoftWrapsEditorCustomization.ENABLED`.
        editor.set_soft_wraps(true, cx);
        // `ErrorStripeEditorCustomization.ENABLED`.
        editor.show_field_bars(cx);
        // A one-pixel caret (`EditorTextField.setupTextFieldEditor`).
        editor.set_line_cursor_width(1., cx);
        editor
    })
}

/// `getComment`.
pub(crate) fn message_text(message: &Entity<Editor>, cx: &App) -> String {
    message.read(cx).text().trim_end().to_owned()
}

/// `setText`: one step to undo, unless it is the text already. Whether it wasn't.
pub(crate) fn set_message(message: &Entity<Editor>, text: &str, cx: &mut App) -> bool {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    message.update(cx, |editor, cx| {
        let changes = editor.text() != text;
        if changes {
            editor.replace_text(0, editor.document().len_chars(), &text, cx);
        }
        changes
    })
}
