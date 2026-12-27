// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorImpl.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleStickySelectionModeAction.java

//! Sticky selection: from where it was switched on, every move of the caret selects, until the text changes or it is copied.

use super::*;

impl Editor {
    /// `ToggleStickySelectionModeAction`.
    pub(super) fn toggle_sticky_selection(&mut self, cx: &mut Context<Self>) {
        if !self.end_sticky_selection(cx) {
            self.sticky_start = Some(self.in_text(self.caret));
        }
    }

    /// `setStickySelection(false)`: what is selected is so no more. Whether it was on.
    pub(super) fn end_sticky_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let was_on = self.sticky_start.take().is_some();
        if was_on {
            self.put_own_caret(CaretState::at(self.caret));
            cx.notify();
        }
        was_on
    }

    /// Runs a move of the caret as if nothing were selected: it doesn't go to the selection's end first. False if `id` isn't one,
    /// or sticky selection is off.
    pub(super) fn move_sticking(&mut self, id: &str, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.sticky_start.is_none() || !matches!(id, "EditorLeft" | "EditorRight" | "EditorUp" | "EditorDown") {
            return false;
        }
        let Some(lead) = self.anchor.take() else { return false };
        let from = self.caret;
        self.perform_action(action, window, cx);
        if self.caret == from {
            self.anchor = Some(lead);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text with the selection between bars, its caret at the last of `at`, after actions and what is typed with sticky
    /// selection. As the reference has it.
    fn after(text: &str, steps: &[&str], cx: &mut gpui::TestAppContext) -> (String, bool) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let document = Document::from_text(&text.replace('|', ""));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(document), window, cx));
        let caret = text.chars().position(|c| c == '|').expect("a caret");
        let done = window.update(cx, |editor, window, cx| {
            editor.type_at(caret, None, "", window, cx);
            for step in ["EditorToggleStickySelection"].iter().chain(steps) {
                if step.starts_with("Editor") {
                    editor.perform_all(&[step.to_string()], window, cx);
                } else {
                    editor.type_keys(step, window, cx);
                }
            }
            let mut text: Vec<char> = editor.text().chars().collect();
            let (start, end) = editor.selected_range();
            text.insert(end, '|');
            if start != end {
                text.insert(start, '|');
            }
            (text.into_iter().collect::<String>(), editor.sticky_start.is_some())
        });
        done.unwrap()
    }

    #[gpui::test]
    fn moves_select_from_where_it_began(cx: &mut gpui::TestAppContext) {
        let mut done = |steps: &[&str]| after("one two\nth|ree\nfour", steps, cx);
        assert_eq!(done(&["EditorRight", "EditorRight"]), ("one two\nth|re|e\nfour".into(), true));
        assert_eq!(done(&["EditorRight", "EditorLeft", "EditorLeft"]), ("one two\nt|h|ree\nfour".into(), true));
        assert_eq!(done(&["EditorRight", "EditorDown"]), ("one two\nth|ree\nfou|r".into(), true));
        assert_eq!(done(&["EditorSelectLine"]), ("one two\nth|ree\n|four".into(), true));
        // Swapped, it goes on from the other end.
        let swapped = ["EditorRight", "EditorSwapSelectionBoundaries", "EditorLeft"];
        assert_eq!(done(&swapped), ("one two\nt|hr|ee\nfour".into(), true));
        // Off, nothing is selected.
        assert_eq!(done(&["EditorRight", "EditorToggleStickySelection"]), ("one two\nthr|ee\nfour".into(), false));
        assert_eq!(done(&["EditorRight", "EditorEscape", "EditorRight"]), ("one two\nthre|e\nfour".into(), false));
    }

    #[gpui::test]
    fn a_change_ends_it(cx: &mut gpui::TestAppContext) {
        let mut done = |steps: &[&str]| after("one two\nth|ree\nfour", steps, cx);
        assert_eq!(done(&["EditorRight", "x", "EditorRight"]), ("one two\nthxe|e\nfour".into(), false));
        assert_eq!(done(&["EditorRight", "EditorBackSpace"]), ("one two\nth|ee\nfour".into(), false));
        assert_eq!(done(&["EditorRight", "EditorIndentLineOrSelection"]), ("one two\n    thr|ee\nfour".into(), false));
        // Around what is selected brackets go, and it goes on between them.
        assert_eq!(done(&["EditorRight", "(", "EditorRight"]), ("one two\nth(|r)|ee\nfour".into(), true));
    }
}
