// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandBuilder.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandMerger.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorState.java (equals)
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorProvider.kt (setStateImpl)

//! Undo and Redo. A step knows where the carets were before its command and after it. With the carets elsewhere, Undo and Redo
//! first take them back there, and change the text only the next time.

use super::caret_state::CaretState;
use super::*;

impl Editor {
    /// A command starts: what the last one did to the carets is known now.
    pub(super) fn start_command(&mut self) {
        self.end_command();
        self.typing_ended = true;
    }

    /// The text changed, by a command that may still move the carets.
    pub(super) fn text_changed_by_command(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.command_open, true) {
            let this = cx.weak_entity();
            cx.defer(move |cx| _ = this.update(cx, |this, _| this.end_command()));
        }
    }

    /// `CommandBuilder.commandFinished`: the last step ends with the carets where they are.
    pub(super) fn end_command(&mut self) {
        if std::mem::take(&mut self.command_open) {
            let (own, others) = (self.own_caret(), self.other_carets());
            if let Some(step) = self.undo.last_mut() {
                (step.after, step.extra_after) = (Some(own), others);
            }
        }
    }

    /// Takes the steps of another editor of the same file.
    pub(super) fn take_steps(&mut self, source: &Self) {
        self.undo.clone_from(&source.undo);
        self.redo.clone_from(&source.redo);
        (self.command_open, self.typing_ended) = (false, source.typing_ended);
        if source.command_open
            && let Some(step) = self.undo.last_mut()
        {
            (step.after, step.extra_after) = (Some(source.own_caret()), source.other_carets());
        }
    }

    /// Whether typing at a caret goes on in the last step.
    pub(super) fn is_still_typing(&self, caret: CaretState) -> bool {
        !self.typing_ended && self.undo.last().is_some_and(|step| step.typing && step.after.is_none_or(|after| after == caret))
    }

    /// `UndoRedo.restore` with `onlyIfDiffers`: takes the carets to where the step that is next left them, or with `redo` found
    /// them. Whether they were elsewhere.
    pub fn take_carets_back(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
        self.end_command();
        let step = if redo { self.redo.last() } else { self.undo.last() };
        // Of a step made for an editor opened anew nothing is known.
        let Some((step, after)) = step.and_then(|step| Some((step, step.after?))) else { return false };
        let (own, others) = if redo { (step.caret_before, &step.extra_before) } else { (after, &step.extra_after) };
        let others: Vec<_> = others.iter().map(|caret| caret.restored()).collect();
        let places = |own: CaretState, others: &[CaretState]| {
            let mut places: Vec<_> = others.iter().chain([&own]).map(|caret| (caret.caret, caret.selection())).collect();
            places.sort_unstable();
            places
        };
        let wanted = places(own, &others);
        let is_there =
            |at: Position| at.line < self.document.line_count() && (self.column_mode || at.column <= self.document.line_len(at.line));
        if wanted == places(self.own_caret(), &self.other_carets())
            || !wanted.iter().all(|(caret, (start, end))| [*caret, *start, *end].into_iter().all(is_there))
        {
            return false;
        }
        self.typing_ended = true;
        self.preferred_column = None;
        self.move_to(own.restored(), cx);
        self.put_other_carets(others);
        cx.notify();
        true
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        self.undo_or_go_back(false, cx);
    }

    pub(super) fn redo(&mut self, cx: &mut Context<Self>) {
        self.undo_or_go_back(true, cx);
    }

    fn undo_or_go_back(&mut self, redo: bool, cx: &mut Context<Self>) {
        // The carets of the editor with all of the text aren't those seen here.
        let (whole, seen) = match self.original() {
            Some(original) => (original, false),
            None => (cx.entity(), true),
        };
        let step = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.viewer && !this.asks_to_undo_command(redo, cx) && !(seen && this.take_carets_back(redo, cx)) {
                this.undo_or_redo(redo, cx);
            }
        };
        if seen { step(self, cx) } else { whole.update(cx, step) }
    }

    pub(super) fn undo_edit(&mut self, cx: &mut Context<Self>) {
        self.joins_step = None;
        self.tag_names = None;
        let Some(edit) = self.undo.pop() else { return };
        if edit.is_mention() {
            return self.redo.push(edit);
        }
        let end = edit.start + edit.inserted.chars().count();
        let templates = self.templates.clone();
        let followed = self.before_step(edit.start..end, &edit.removed, cx);
        self.apply(edit.start, end, &edit.removed, Some(edit.caret_before.restored()), cx);
        self.keep_view(&followed, cx);
        self.scroll_to_caret(cx);
        self.restore_templates(templates);
        self.put_other_carets(edit.extra_before.iter().map(|caret| caret.restored()).collect::<Vec<_>>());
        let more = edit.transparent;
        self.redo.push(edit);
        if more {
            self.undo_edit(cx);
        }
    }

    pub(super) fn redo_edit(&mut self, cx: &mut Context<Self>) {
        self.tag_names = None;
        let Some(edit) = self.redo.pop() else { return };
        if edit.is_mention() {
            return self.undo.push(edit);
        }
        let end = edit.start + edit.removed.chars().count();
        let templates = self.templates.clone();
        let followed = self.before_step(edit.start..end, &edit.inserted, cx);
        self.apply(edit.start, end, &edit.inserted, edit.after.map(CaretState::restored), cx);
        self.keep_view(&followed, cx);
        self.scroll_to_caret(cx);
        self.put_other_carets(edit.extra_after.iter().map(|caret| caret.restored()).collect::<Vec<_>>());
        self.undo.push(edit);
        self.restore_templates(templates);
        if self.redo.last().is_some_and(|edit| edit.transparent) {
            self.redo_edit(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn carets_go_back_before_the_text_does(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text("one\ntwo three\nfour\n"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        // Each as the reference has it.
        let mut check = |keys: &str, actions: &[&str], line: &str, places: [usize; 3]| {
            let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                if !keys.is_empty() {
                    editor.type_text(keys, window, cx);
                }
                let ids: Vec<_> = actions.iter().map(|id| id.to_string()).collect();
                let carets = editor.perform_all(&ids, window, cx);
                (editor.document.line(1).to_string(), carets.last().expect("a caret")[1..].to_vec())
            };
            let (text, carets) = window.update(cx, update).unwrap();
            assert_eq!((text.trim_end(), &carets[..]), (line, &places[..]), "after {keys} {actions:?}");
        };
        let undo = ["$Undo"];
        check("", &["EditorDown", "EditorLineEnd"], "two three", [13; 3]);
        // Moving away and back ends the typing.
        check("x", &["EditorLeft", "EditorRight"], "two threex", [14; 3]);
        check("y", &[], "two threexy", [15; 3]);
        check("z", &["EditorTextStart"], "two threexyz", [0; 3]);
        check("", &undo, "two threexyz", [16; 3]);
        check("", &undo, "two threex", [14; 3]);
        check("", &undo, "two three", [13; 3]);
        check("", &["EditorTextStart"], "two three", [0; 3]);
        check("", &["$Redo"], "two three", [13; 3]);
        check("", &["$Redo"], "two threex", [14; 3]);
        // What is selected counts too.
        check("", &["$SelectAll"], "two threex", [14, 0, 20]);
        check("", &undo, "two threex", [14; 3]);
        check("", &undo, "two three", [13; 3]);
    }
}
