// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/MethodDownHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/navigation/MethodUpHandler.java

//! Next Method and Previous Method.

use super::*;

/// The place to go to from `caret`: the nearest in `offsets` that is on a line below, or above.
fn next_place(offsets: &[usize], caret: usize, down: bool, line_of: impl Fn(usize) -> usize) -> Option<usize> {
    let line = line_of(caret);
    if down {
        offsets.iter().copied().find(|&offset| offset > caret && line_of(offset) > line)
    } else {
        offsets.iter().copied().rev().find(|&offset| offset < caret && line_of(offset) < line)
    }
}

impl Editor {
    pub(super) fn go_to_declaration(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(found) = self.navigation.declarations(cx) else { return };
        cx.spawn(async move |this, cx| {
            let offsets = found.await;
            this.update(cx, |this, cx| {
                let len = this.document.len_chars();
                let target = next_place(&offsets, this.caret_offset(), down, |offset| this.position_of(offset.min(len)).line);
                let Some(target) = target else { return };
                let from = this.saved_place(cx);
                this.secondary.clear();
                this.anchor = None;
                this.column_mode = false;
                this.layout.reveal(target);
                this.move_caret(this.position_of(target), cx);
                this.scroll_toward(this.caret, down, cx);
                this.navigated(from, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Tells the owner that the caret was led away from `from`, for Back to return there
    /// (`IdeDocumentHistory.includeCurrentCommandAsNavigation`).
    pub(super) fn navigated(&self, from: crate::ViewState, cx: &mut Context<Self>) {
        if self.caret.line != from.caret().0 {
            cx.emit(EditorEvent::Navigated { from });
        }
    }
}

/// Whether Back returns from where an action led.
pub(super) fn is_navigation(id: &str) -> bool {
    matches!(
        id,
        "EditorTextStart"
            | "EditorTextEnd"
            | "EditorCodeBlockStart"
            | "EditorCodeBlockEnd"
            | "EditorCodeBlockStartWithSelection"
            | "EditorCodeBlockEndWithSelection"
            | "GotoNextError"
            | "GotoPreviousError"
            | "FindNext"
            | "FindPrevious"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn declarations_on_other_lines() {
        // Ten characters a line.
        let next = |caret, down| super::next_place(&[5, 7, 23, 48], caret, down, |offset| offset / 10);
        assert_eq!([next(0, true), next(23, true), next(48, true)], [Some(23), Some(48), None]);
        assert_eq!([next(49, false), next(25, false), next(8, false)], [Some(23), Some(7), None]);
    }
}
