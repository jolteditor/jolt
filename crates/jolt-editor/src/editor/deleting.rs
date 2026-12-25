// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/BackspaceAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteToWordBoundaryHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/HungryBackspaceAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/TabAction.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandMerger.java

//! Deletions one after another are undone together (`EditorActionUtil.DELETE_COMMAND_GROUP`), and so are tabs
//! (`EDIT_COMMAND_GROUP`).

use super::*;

/// Actions that are undone together, if they come one after another.
#[derive(Clone, Copy, PartialEq)]
enum Group {
    Deletions,
    Tabs,
}

/// Where the last action of a group left the editor: the steps to undo, and the caret with its selection.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Grouped {
    group: Group,
    steps: usize,
    caret: Position,
    anchor: Option<Position>,
}

impl Editor {
    fn place_in(&self, group: Group) -> Grouped {
        Grouped { group, steps: self.undo.len(), caret: self.caret, anchor: self.anchor }
    }

    fn group_of(&self, id: &str) -> Option<Group> {
        if id == "EditorTab" { Some(Group::Tabs) } else { self.is_deletion(id).then_some(Group::Deletions) }
    }

    /// Whether the action is a deletion that is undone with others. Deleting a line break isn't.
    fn is_deletion(&self, id: &str) -> bool {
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

    /// Performs the action with `perform`, and joins it to the last one if both are of a group with nothing between.
    pub(super) fn joining_group(&mut self, id: &str, perform: impl FnOnce(&mut Self)) {
        let last = self.grouped.take();
        let before = self.group_of(id).map(|group| self.place_in(group));
        perform(self);
        let Some(before) = before.filter(|before| self.undo.len() > before.steps) else { return };
        if last == Some(before) {
            self.join_deletion(before.steps);
        }
        self.grouped = Some(self.place_in(before.group));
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
