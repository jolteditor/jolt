// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/undo/src/com/intellij/openapi/command/impl/UndoRedo.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandBuilder.java
// - platform/undo/src/com/intellij/openapi/command/impl/CommandMerger.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorState.java (equals)
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorProvider.kt (setStateImpl)

//! Undo and Redo. A step knows where the carets were before its command and after it. With the carets elsewhere, Undo and Redo
//! first take them back there, and change the text only the next time. The Edit menu calls a step by its command.

use jolt_ui::advanced_settings::UNDO_LEAVES_CARET;
use jolt_ui::popup_menu::ActionTexts;

use super::caret_state::CaretState;
use super::*;

/// What an action's command is called (`EditorAction.actionPerformed`): as the action, but for those that rename it
/// (`TabAction`, `EnterAction`), leave the work to another (`MultiplePasteAction`) or have none (`CodeCompletionHandlerBase`).
pub(super) fn name_of_action(id: &str, cx: &App) -> Option<SharedString> {
    match id {
        "EditorTab" | "EditorEnter" | "EditorSplitLine" | "EditorStartNewLine" | "EditorStartNewLineBefore" => name_of_typing(cx),
        "PasteMultiple" => ActionTexts::text("$Paste", None, cx),
        "CodeCompletion" | "SmartTypeCompletion" => None,
        _ => ActionTexts::text(id, None, cx),
    }
}

pub(super) fn name_of_typing(cx: &App) -> Option<SharedString> {
    ActionTexts::message("messages.EditorBundle", "typing.command.name", &[], cx)
}

impl Editor {
    /// `CommandProcessor.executeCommand`: what `change` does is called `name`, unless it is a part of another command.
    pub fn in_named_command<R>(&mut self, name: Option<SharedString>, change: impl FnOnce(&mut Self) -> R) -> R {
        if self.command_name.is_some() {
            return change(self);
        }
        self.command_name = Some(name);
        let result = change(self);
        self.command_name = None;
        result
    }

    /// Runs `change` as a command of an editor that hasn't the focus: undoing it leaves the carets alone, and doesn't first take
    /// them back to where they were (`EditorAndState.canBeAppliedTo`).
    pub fn without_focus<R>(&mut self, change: impl FnOnce(&mut Self) -> R) -> R {
        let unseen = std::mem::replace(&mut self.unseen, true);
        let result = change(self);
        self.unseen = unseen;
        result
    }

    /// `CommandProcessor.setCurrentCommandName`. Returns the name so far.
    pub(super) fn rename_command(&mut self, name: Option<SharedString>) -> Option<SharedString> {
        self.command_name.as_mut().and_then(|current| std::mem::replace(current, name))
    }

    /// `UndoManagerImpl.getUndoActionNameAndDescription`: what the step that Undo or Redo comes to next is called. Of those that
    /// go together it is the first that has a name (`CommandMerger.merge`).
    pub fn step_name(&self, redo: bool, cx: &App) -> Option<SharedString> {
        if let Some(original) = self.original() {
            return original.read(cx).step_name(redo, cx);
        }
        let name = |edit: &Edit| edit.name.clone().filter(|name| !name.is_empty());
        if redo {
            let (first, later) = self.redo.split_last()?;
            return name(first).or_else(|| later.iter().rev().take_while(|edit| edit.transparent).find_map(name));
        }
        let first = self.undo.iter().rposition(|edit| !edit.transparent).unwrap_or(0);
        self.undo[first..].iter().find_map(name)
    }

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
                (step.after, step.extra_after) = if step.unseen { (None, Vec::new()) } else { (Some(own), others) };
            }
        }
    }

    /// Takes the steps of another editor of the same file, whose text it has already.
    pub fn follow_history(&mut self, source: &Entity<Self>, cx: &mut Context<Self>) {
        self.take_steps(source.read(cx));
        cx.notify();
    }

    /// Takes the steps of another editor of the same file.
    pub(super) fn take_steps(&mut self, source: &Self) {
        self.undo.clone_from(&source.undo);
        self.redo.clone_from(&source.redo);
        (self.command_open, self.typing_ended) = (false, source.typing_ended);
        if source.command_open
            && let Some(step) = self.undo.last_mut()
        {
            let carets = (Some(source.own_caret()), source.other_carets());
            (step.after, step.extra_after) = if step.unseen { (None, Vec::new()) } else { carets };
        }
    }

    /// Whether typing at a caret goes on in the last step.
    pub(super) fn is_still_typing(&self, caret: CaretState) -> bool {
        !self.typing_ended && self.undo.last().is_some_and(|step| step.typing && step.after.is_none_or(|after| after == caret))
    }

    /// `UndoRedo.restore` with `onlyIfDiffers`: takes the carets to where the step that is next left them, or with `redo` found
    /// them. Whether they were elsewhere, and that is a step of its own (`isCaretMovementUndoTransparent`).
    pub fn take_carets_back(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
        self.end_command();
        if UNDO_LEAVES_CARET.is_on() {
            return false;
        }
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
        let past_end = self.has_virtual_space(cx);
        let is_there = |at: Position| at.line < self.document.line_count() && (past_end || at.column <= self.document.line_len(at.line));
        if wanted == places(self.own_caret(), &self.other_carets())
            || !wanted.iter().all(|(caret, (start, end))| [*caret, *start, *end].into_iter().all(is_there))
        {
            return false;
        }
        self.typing_ended = true;
        self.desired_x = None;
        self.move_to(own.restored(), cx);
        self.put_other_carets(others);
        cx.notify();
        true
    }

    /// `UndoManager.undo`.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.undo_or_go_back(false, cx);
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.undo_or_go_back(true, cx);
    }

    fn undo_or_go_back(&mut self, redo: bool, cx: &mut Context<Self>) {
        // The carets of the editor with all of the text aren't those seen here.
        let (whole, seen) = match self.original() {
            Some(original) => (original, false),
            None => (cx.entity(), true),
        };
        let step = |this: &mut Self, cx: &mut Context<Self>| {
            if !this.viewer
                && !this.asks_to_undo_command(redo, cx)
                && !this.asks_to_undo_reload(redo, cx)
                && !(seen && this.take_carets_back(redo, cx))
            {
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
            cx.emit(EditorEvent::HistoryChanged);
            return self.redo.push(edit);
        }
        let end = edit.start + edit.inserted.chars().count();
        let templates = self.templates.clone();
        let followed = self.before_step(edit.start..end, &edit.removed, cx);
        self.apply(edit.start, end, &edit.removed, Some(edit.caret_before.restored()), cx);
        if edit.unseen {
            self.after_edits(followed, cx);
        } else {
            self.keep_view(&followed, cx);
            self.scroll_to_caret(cx);
            self.put_other_carets(edit.extra_before.iter().map(|caret| caret.restored()).collect::<Vec<_>>());
        }
        self.restore_templates(templates);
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
            cx.emit(EditorEvent::HistoryChanged);
            return self.undo.push(edit);
        }
        let end = edit.start + edit.removed.chars().count();
        let templates = self.templates.clone();
        let followed = self.before_step(edit.start..end, &edit.inserted, cx);
        self.apply(edit.start, end, &edit.inserted, edit.after.map(CaretState::restored), cx);
        if edit.unseen {
            self.after_edits(followed, cx);
        } else {
            self.keep_view(&followed, cx);
            self.scroll_to_caret(cx);
            self.put_other_carets(edit.extra_after.iter().map(|caret| caret.restored()).collect::<Vec<_>>());
        }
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
    fn changes_made_out_of_sight_leave_the_caret(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text("one\ntwo\nthree\n"));
        let source = cx.add_window(|window, cx| {
            let mut editor = Editor::new(document.clone(), window, cx);
            editor.set_unseen();
            editor
        });
        let seen = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let root = source.root(cx).unwrap();
        let follow = |cx: &mut gpui::TestAppContext| {
            seen.update(cx, |editor, _, cx| {
                editor.sync_document(&root, cx);
                editor.move_caret_to(Position { line: 2, column: 1 }, cx);
            })
            .unwrap();
        };
        source.update(cx, |editor, _, cx| editor.replace_text(0, 3, "1", cx)).unwrap();
        follow(cx);
        let mut step = |redo: bool| {
            let run = |editor: &mut Editor, _: &mut Window, cx: &mut Context<Editor>| {
                if redo {
                    editor.redo(cx)
                } else {
                    editor.undo(cx)
                }
                (editor.text(), editor.caret())
            };
            seen.update(cx, run).unwrap()
        };
        assert_eq!(step(false), ("one\ntwo\nthree\n".to_owned(), Position { line: 2, column: 1 }));
        assert_eq!(step(true), ("1\ntwo\nthree\n".to_owned(), Position { line: 2, column: 1 }));
    }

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

    #[gpui::test]
    fn undoing_leaves_carets_with_the_setting(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        jolt_ui::advanced_settings::load([("editor.undo.transparent.caret.movement", "true")]);
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("one\ntwo\n")), window, cx));
        let mut check = |keys: &str, actions: &[&str], text: &str, caret: usize| {
            let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                if !keys.is_empty() {
                    editor.type_text(keys, window, cx);
                }
                let carets = editor.perform_all(&actions.iter().map(|id| id.to_string()).collect::<Vec<_>>(), window, cx);
                (editor.text(), carets.last().expect("a caret")[0])
            };
            assert_eq!(window.update(cx, update).unwrap(), (text.to_owned(), caret), "after {keys} {actions:?}");
        };
        check("x", &["EditorTextEnd"], "xone\ntwo\n", 9);
        // The text at once, not first the caret where it was typed.
        check("", &["$Undo"], "one\ntwo\n", 0);
        check("", &["EditorTextEnd", "$Redo"], "xone\ntwo\n", 1);
        jolt_ui::advanced_settings::load([]);
    }

    #[gpui::test]
    fn typing_after_undoing_is_a_step_of_its_own(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(Document::from_text("")), window, cx));
        let mut step = |act: &dyn Fn(&mut Editor, &mut Window, &mut Context<Editor>)| {
            window.update(cx, |editor, window, cx| act(editor, window, cx)).unwrap();
            window.update(cx, |editor, _, _| editor.text()).unwrap()
        };
        assert_eq!(step(&|editor, window, cx| editor.type_text("one", window, cx)), "one");
        assert_eq!(step(&|editor, _, cx| editor.replace_text(0, 3, "message", cx)), "message");
        assert_eq!(step(&|editor, _, cx| editor.undo(cx)), "one");
        assert_eq!(step(&|editor, window, cx| editor.type_text("!", window, cx)), "one!");
        assert_eq!(step(&|editor, _, cx| editor.undo(cx)), "one");
        assert_eq!(step(&|editor, _, cx| editor.undo(cx)), "");
    }

    #[gpui::test]
    fn steps_are_called_by_their_commands(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(ActionTexts {
                text: std::rc::Rc::new(|id, _| Some(id.to_owned().into())),
                description: std::rc::Rc::new(|_| None),
                message: std::rc::Rc::new(|_, key| Some(key.to_owned().into())),
            });
        });
        let document = Arc::new(Document::from_text("one\ntwo\nthree four"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let check = |cx: &mut gpui::TestAppContext, keys: &str, actions: &[&str], undo: Option<&str>, redo: Option<&str>| {
            let update = |editor: &mut Editor, window: &mut Window, cx: &mut Context<Editor>| {
                if !keys.is_empty() {
                    editor.type_text(keys, window, cx);
                }
                editor.perform_all(&actions.iter().map(|id| id.to_string()).collect::<Vec<_>>(), window, cx);
                [false, true].map(|redo| editor.step_name(redo, cx))
            };
            let names = window.update(cx, update).unwrap();
            assert_eq!(names.each_ref().map(|name| name.as_deref()), [undo, redo], "after {keys} {actions:?}");
        };
        let (typing, delete) = (Some("typing.command.name"), Some("EditorBackSpace"));
        check(cx, "", &[], None, None);
        check(cx, "x", &["EditorTextEnd"], typing, None);
        check(cx, "", &["EditorTab", "EditorTab"], typing, None);
        check(cx, "", &["EditorDeleteToWordStart", "EditorBackSpace"], Some("EditorDeleteToWordStart"), None);
        check(cx, "", &["EditorTextStart", "EditorDuplicate"], Some("EditorDuplicate"), None);
        check(cx, "", &["$Undo", "EditorTextEnd", "EditorBackSpace"], delete, None);
        check(cx, "", &["$Undo"], Some("EditorDeleteToWordStart"), delete);
        check(cx, "", &["$Undo"], typing, Some("EditorDeleteToWordStart"));
        // One that has no name, and those after it.
        window.update(cx, |editor, _, cx| editor.replace_text(0, 3, "1", cx)).unwrap();
        check(cx, "", &[], None, None);
    }
}
