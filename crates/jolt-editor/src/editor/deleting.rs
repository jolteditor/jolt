// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/BackspaceAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteToWordBoundaryHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/HungryBackspaceAction.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandMerger.java

//! Deletions one after another are undone together (`EditorActionUtil.DELETE_COMMAND_GROUP`).

use super::*;

/// Where the last deletion left the editor: the steps to undo, and the caret with its selection.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Deleted {
    steps: usize,
    caret: Position,
    anchor: Option<Position>,
}

impl Editor {
    fn deleted(&self) -> Deleted {
        Deleted { steps: self.undo.len(), caret: self.caret, anchor: self.anchor }
    }

    /// Whether the action is one of those that are undone together. Deleting a line break isn't.
    fn is_in_delete_group(&self, id: &str) -> bool {
        let at_line_end = |at: Position| at.column >= self.document.line_len(at.line);
        let mut carets = self.ranges().into_iter().filter(|(a, b)| a == b).map(|(caret, _)| caret);
        match id {
            "EditorDeleteToWordStart" | "EditorDeleteToWordEnd" => true,
            "EditorDeleteToWordStartInDifferentHumpsMode" | "EditorDeleteToWordEndInDifferentHumpsMode" => true,
            _ if self.block().is_some() => matches!(id, "EditorBackSpace" | "EditorDelete" | "$Delete"),
            "EditorBackSpace" => carets.all(|caret| caret.column > 0),
            "EditorDelete" | "$Delete" => !carets.any(at_line_end),
            // Several blanks are a step of their own.
            "EditorHungryBackSpace" => {
                let is_blank = |at: Position| self.document.char_at(at.line, at.column - 1).is_some_and(char::is_whitespace);
                carets.all(|caret| caret.column > 0 && !is_blank(caret))
            }
            _ => false,
        }
    }

    /// Performs the action with `perform`, and joins it to the deletion before if both are deletions with nothing between.
    pub(super) fn joining_deletions(&mut self, id: &str, perform: impl FnOnce(&mut Self)) {
        let last = self.deleted.take();
        let is_deletion = self.is_in_delete_group(id);
        let before = self.deleted();
        perform(self);
        if !is_deletion || self.undo.len() <= before.steps {
            return;
        }
        if last == Some(before) {
            self.join_deletion(before.steps);
        }
        self.deleted = Some(self.deleted());
    }

    /// Makes the step at `index` one with that before it.
    fn join_deletion(&mut self, index: usize) {
        let is_plain =
            |edit: &Edit| edit.inserted.is_empty() && edit.extra_before.is_empty() && edit.extra_after.is_empty() && edit.command.is_none();
        if self.undo.len() == index + 1
            && let [.., last, next] = self.undo.as_mut_slice()
            && is_plain(last)
            && is_plain(next)
        {
            let is_before = next.start + next.removed.chars().count() == last.start;
            if is_before || next.start == last.start {
                last.removed = if is_before { next.removed.clone() + &last.removed } else { last.removed.clone() + &next.removed };
                last.start = next.start;
                last.after = next.after;
                self.undo.pop();
                return;
            }
        }
        self.undo[index].transparent = true;
    }
}
