// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedoStacksHolder.java

//! An editor's part in a change of several files that is undone as one (a global `UndoableGroup`):
//! its edit names the command, and undoing it is left to the one who knows the other files.

use super::*;
use jolt_ui::popup_menu::ActionTexts;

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
    pub fn mention_command(&mut self, id: u64, cx: &mut Context<Self>) {
        self.undo.push(self.command_edit(id, 0, String::new(), String::new()));
        self.redo.clear();
        cx.emit(EditorEvent::HistoryChanged);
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
            unseen: false,
            asks: false,
        }
    }

    /// The command that the last change belongs to, or with `redo` the last undone one.
    pub fn last_command(&self, redo: bool) -> Option<u64> {
        if redo { &self.redo } else { &self.undo }.last()?.command
    }

    /// Whether something was changed after the last step that is undone with it, as spaces stripped by a save are.
    pub fn has_transparent_step(&self) -> bool {
        self.undo.last().is_some_and(|step| step.transparent)
    }

    /// Whether the command can still be redone, now or after others.
    pub fn may_redo_command(&self, id: u64) -> bool {
        self.redo.iter().any(|edit| edit.command == Some(id))
    }

    /// Forgets a command that can't be redone any more, and what was undone before it.
    pub fn forget_redo(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(at) = self.redo.iter().position(|edit| edit.command == Some(id)) {
            self.redo.drain(..=at);
            cx.emit(EditorEvent::HistoryChanged);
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

    /// Asks before undoing that the file was read again, or a step that goes with it (`UndoableGroup.shouldAskConfirmation`);
    /// whether it did.
    pub(super) fn asks_to_undo_reload(&self, redo: bool, cx: &mut Context<Self>) -> bool {
        // A step and those that go with it.
        let asks = if redo {
            let more = self.redo.iter().rev().skip(1).take_while(|step| step.transparent);
            self.redo.last().into_iter().chain(more).any(|step| step.asks)
        } else {
            let first = self.undo.iter().rposition(|step| !step.transparent).unwrap_or(0);
            self.undo[first..].iter().any(|step| step.asks)
        };
        if asks {
            let text = undo_question(&self.step_name(redo, cx).unwrap_or_default(), redo, cx);
            let this = cx.entity();
            cx.defer(move |cx| {
                let editor = this.clone();
                let undo = move |cx: &mut App| editor.update(cx, |editor, cx| editor.undo_or_redo(redo, cx));
                cx.with_window(this.entity_id(), |window, cx| confirm_undo(text, redo, undo, window, cx));
            });
        }
        asks
    }
}

const IDE: &str = "messages.IdeBundle";

/// The question whether to undo or redo the command `name` (`UndoRedo.askUser`, `Undo.getActionName`), which may have none.
pub fn undo_question(name: &str, redo: bool, cx: &App) -> String {
    let (key, unnamed) =
        if redo { ("redo.command", "action.redo.description.empty") } else { ("undo.command", "action.undo.description.empty") };
    let unnamed = name.is_empty().then(|| ActionTexts::message("messages.ActionsBundle", unnamed, &[], cx)).flatten();
    format!("{}?", ActionTexts::message(IDE, key, &[unnamed.as_deref().unwrap_or(name)], cx).unwrap_or_default())
}

/// Asks `question` before undoing or redoing (`UndoRedo.showDialog`: `Messages.showOkCancelDialog`); then does it, if the answer
/// is yes.
pub fn confirm_undo(question: String, redo: bool, undo: impl FnOnce(&mut App) + 'static, window: &Window, cx: &mut App) {
    let title = if redo { "redo.dialog.title" } else { "undo.dialog.title" };
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: ActionTexts::message(IDE, title, &[], cx).unwrap_or_default().into(),
        message: question.into(),
        options: vec!["OK".into(), "Cancel".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Question,
        do_not_ask: None,
        help: false,
    };
    let answered = move |choice, cx: &mut App| {
        if choice == Some(0) {
            cx.defer(undo);
        }
    };
    jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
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
