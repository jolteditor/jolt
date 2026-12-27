// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBList.java (installDefaultCopyAction, doCopyToClipboardAction)
// - platform/platform-api/src/com/intellij/openapi/ui/ComboBox.java (installComboBoxCopyAction)

//! Copying what is selected in a list, a table, a tree or a combo box as text, with the keys that the look and feel has for it. They
//! come after the keymap's: where something around the component handles the Copy action, as a copy provider does, that copies.

use gpui::{App, Context, Focusable, InteractiveElement, KeyDownEvent, Keystroke, Modifiers};

/// Whether a key copies in the look and feel's own input maps.
fn is_copy_key(stroke: &Keystroke, cx: &App) -> bool {
    match stroke.key.as_str() {
        "c" => stroke.modifiers == Modifiers::secondary_key(cx),
        "insert" => stroke.modifiers == Modifiers::control(),
        "copy" => true,
        _ => false,
    }
}

/// Something whose selected rows can be copied.
pub(crate) trait CopiesRows: Focusable + Sized + 'static {
    /// The texts of the selected rows, from the top; none where it doesn't say what they are.
    fn copied_rows(&self, cx: &App) -> Vec<String>;

    fn with_copy_keys<E: InteractiveElement>(element: E, cx: &mut Context<Self>) -> E {
        element.on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            // A field in it, such as one that edits a cell, copies its own text.
            if !is_copy_key(&event.keystroke, cx) || !this.focus_handle(cx).is_focused(window) {
                return;
            }
            let rows = this.copied_rows(cx);
            if !rows.is_empty() {
                crate::clipboard::write(rows.join("\n"), cx);
                cx.stop_propagation();
            }
        }))
    }
}
