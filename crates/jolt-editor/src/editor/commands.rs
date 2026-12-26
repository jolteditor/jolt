// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedoStacksHolder.java

//! An editor's part in a change of several files that is undone as one (a global `UndoableGroup`):
//! its edit names the command, and undoing it is left to the one who knows the other files.

use super::*;

impl Editor {
    /// Whether there is anything to undo or redo.
    pub fn has_history(&self) -> bool {
        !self.undo.is_empty() || !self.redo.is_empty()
    }

    /// Runs `change` as a part of the command `id`; whether it changed the text.
    pub fn in_command(&mut self, id: u64, change: impl FnOnce(&mut Self)) -> bool {
        let before = self.undo.len();
        change(self);
        let edits = self.undo.get_mut(before..).unwrap_or_default();
        edits.iter_mut().for_each(|edit| edit.command = Some(id));
        !edits.is_empty()
    }

    /// Makes the command one to undo here, though it leaves the text as it is
    /// (`MentionOnlyUndoableAction`): one that renamed the file.
    pub fn mention_command(&mut self, id: u64) {
        self.undo.push(self.command_edit(id, 0, String::new(), String::new()));
        self.redo.clear();
    }

    fn command_edit(&self, id: u64, start: usize, removed: String, inserted: String) -> Edit {
        Edit {
            extra_before: Vec::new(),
            extra_after: Vec::new(),
            start,
            removed,
            inserted,
            caret_before: caret_state::CaretState::at(self.position_of(start)),
            after: None,
            typing: false,
            name: None,
            command: Some(id),
            transparent: false,
        }
    }

    /// The command that the last change belongs to, or with `redo` the last undone one.
    pub fn last_command(&self, redo: bool) -> Option<u64> {
        if redo { &self.redo } else { &self.undo }.last()?.command
    }

    /// Whether the command can still be redone, now or after others.
    pub fn may_redo_command(&self, id: u64) -> bool {
        self.redo.iter().any(|edit| edit.command == Some(id))
    }

    /// Forgets a command that can't be redone any more, and what was undone before it.
    pub fn forget_redo(&mut self, id: u64) {
        if let Some(at) = self.redo.iter().position(|edit| edit.command == Some(id)) {
            self.redo.drain(..=at);
        }
    }

    /// Whether nothing was changed or undone here that would come before undoing, or redoing, a command that this knows nothing of.
    pub fn is_untouched(&self, redo: bool) -> bool {
        self.redo.is_empty() && self.undo.iter().all(|edit| redo && edit.command.is_some())
    }

    /// Gives an editor made anew the commands that its file was a part of, the last one first, each with the text before and
    /// after it. Those that didn't lead to the text it has now are left out.
    pub fn recall_commands(&mut self, commands: &[(u64, Arc<Document>, Arc<Document>)]) {
        if self.has_history() {
            return;
        }
        let mut text = self.document.clone();
        for (id, before, after) in commands {
            if !text.same_text(after) {
                break;
            }
            let (start, removed, inserted) = difference(&before.contents(), &after.contents());
            self.undo.insert(0, self.command_edit(*id, start, removed, inserted));
            text = before.clone();
        }
    }

    /// Gives an editor made anew the edit that its file's last editor had for the command, which
    /// turned `before` into `after`; whether it could, having no history and the text for it.
    pub fn restore_command(&mut self, id: u64, before: &Document, after: &Document, redo: bool) -> bool {
        let text = if redo { before } else { after };
        if !self.is_untouched(redo) || !self.document.same_text(text) {
            return false;
        }
        let (start, removed, inserted) = difference(&before.contents(), &after.contents());
        let edit = self.command_edit(id, start, removed, inserted);
        if redo { &mut self.redo } else { &mut self.undo }.push(edit);
        true
    }

    /// Undoes or redoes the last edit, whatever command it belongs to.
    pub fn undo_or_redo(&mut self, redo: bool, cx: &mut Context<Self>) {
        if redo {
            self.redo_edit(cx)
        } else {
            self.undo_edit(cx)
        }
        // `UndoClientState.undoOrRedo` flushes the command merger: typing after it is a step of its own.
        self.typing_ended = true;
    }

    /// Hands undoing a command's edit to the owner; whether the next edit was one.
    pub(super) fn asks_to_undo_command(&self, redo: bool, cx: &mut Context<Self>) -> bool {
        let command = self.last_command(redo);
        if let Some(id) = command {
            cx.emit(EditorEvent::UndoCommand { id, redo });
        }
        command.is_some()
    }
}

/// Where two texts differ: from which character on, and what stands there in each.
pub(super) fn difference(before: &str, after: &str) -> (usize, String, String) {
    let same = before.chars().zip(after.chars()).take_while(|(a, b)| a == b);
    let (characters, bytes) = same.fold((0, 0), |(count, bytes), (character, _)| (count + 1, bytes + character.len_utf8()));
    let (before, after) = (&before[bytes..], &after[bytes..]);
    let end: usize =
        before.chars().rev().zip(after.chars().rev()).take_while(|(a, b)| a == b).map(|(character, _)| character.len_utf8()).sum();
    (characters, before[..before.len() - end].to_owned(), after[..after.len() - end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_differ_in_one_place() {
        assert_eq!(difference("é a b", "é xa b"), (2, String::new(), "x".into()));
        assert_eq!(difference("aa", "aaa"), (2, String::new(), "a".into()));
        assert_eq!(difference("one two", "one"), (3, " two".into(), String::new()));
        assert_eq!(difference("ab", "cd"), (0, "ab".into(), "cd".into()));
        assert_eq!(difference("", ""), (0, String::new(), String::new()));
    }
}
