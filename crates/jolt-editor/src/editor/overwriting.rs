// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/code-style-api/src/com/intellij/openapi/editor/EditorModificationUtilEx.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/EnterAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/StartNewLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/StartNewLineBeforeAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleInsertStateAction.java

//! Overwrite mode: what is typed takes the place of what is there. Nothing comes with it, no closing brackets and no indents.

use super::carets::Change;
use super::*;

impl Editor {
    /// `ToggleInsertStateAction`.
    pub(super) fn toggle_overwriting(&mut self, cx: &mut Context<Self>) {
        self.overwriting = !self.overwriting;
        cx.notify();
    }

    /// `insertStringAtCaretNoScrolling`: the text goes over as many characters after each caret, up to its line's end. Where
    /// something is selected, over that and as many characters after it.
    pub(super) fn overwrite(&mut self, text: &str, cx: &mut Context<Self>) {
        let length = text.chars().count();
        if self.marked.is_none()
            && let Some(block) = self.block()
        {
            let covered = crate::column::Block { right: block.right + length, ..block };
            return self.replace_lines(covered.replace(&self.document, text, false, false), cx);
        }
        let covered = |start: usize, end: usize| {
            let line_end = crate::line_actions::line_end(&self.document, self.position_of(end).line);
            start..(end + length).min(line_end)
        };
        if self.secondary.is_empty() || self.marked.is_some() {
            let (start, end) = self.marked.unwrap_or_else(|| self.selected_chars());
            let range = covered(start, end);
            self.marked = None;
            return self.edit(range.start, range.end, text, true, cx);
        }
        let changes = self.ranges().into_iter().map(|(start, end)| {
            let range = covered(self.char_index(start), self.char_index(end));
            Change { range, text: text.to_owned(), caret: Some(length), selects: None }
        });
        let changes = changes.collect();
        self.replace_at_carets(changes, true, cx);
    }

    fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(block) = self.block() {
            return self.replace_lines(block.replace(&self.document, "", false, false), cx);
        }
        self.delete_at_carets(self.ranges().into_iter().map(|(a, b)| self.char_index(a)..self.char_index(b)).collect(), cx);
    }

    /// Enter and its like, which go to the next line and leave the text alone; whether `id` is one.
    pub(super) fn go_to_next_line(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        // `StartNewLineBeforeAction` goes back to the end of the line it came from.
        let stays = match id {
            "EditorEnter" | "EditorStartNewLine" => false,
            "EditorStartNewLineBefore" => true,
            _ => return false,
        };
        if self.viewer {
            return true;
        }
        // `EnterHandler` deletes what is selected first.
        let deletes = id == "EditorEnter" && self.has_selection();
        if deletes {
            self.delete_selected(cx);
        }
        let mut lines: Vec<usize> = match self.block() {
            Some(block) => (block.first..=block.last).filter(|line| *line != self.caret.line).collect(),
            None => self.secondary.iter().map(|(_, caret)| caret.line).collect(),
        };
        lines.push(self.caret.line);
        let own = self.caret;
        let mut carets: Vec<_> = lines
            .iter()
            .map(|line| {
                CaretState::at(if stays {
                    // As End goes, from the line's start.
                    self.caret = Position { line: *line, column: 0 };
                    self.line_end(cx).0
                } else {
                    Position { line: line + 1, column: 0 }
                })
            })
            .collect();
        self.caret = own;
        self.desired_x = None;
        // An empty text has no lines there (`getLineCount`), and stays empty.
        if self.document.len_chars() > 0 && lines.contains(&(self.document.line_count() - 1)) {
            let end = self.document.len_chars();
            if deletes {
                self.join_next_step();
            }
            self.replace_and_place(end..end, "\n".to_owned(), carets, false, cx);
        } else if self.document.len_chars() > 0
            && let Some(own) = carets.pop()
        {
            self.put_other_carets(carets);
            self.set_caret(own.caret, false, cx);
        }
        self.merge_carets();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text with its caret as a bar, or its selection between two, after actions and what is typed. As the reference has it.
    fn after(text: &str, steps: &[&str], cx: &mut gpui::TestAppContext) -> String {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the themes"));
        let mut document = Document::from_text(&text.replace('|', ""));
        document.set_language(jolt_util::machine_path::MachinePath::new("A.java"));
        let window = cx.add_window(|window, cx| Editor::new(Arc::new(document), window, cx));
        let bars: Vec<_> = text.chars().enumerate().filter(|(_, c)| *c == '|').map(|(at, _)| at).collect();
        let done = window.update(cx, |editor, window, cx| {
            let (caret, anchor) = if let [anchor, caret] = bars[..] { (caret - 1, Some(anchor)) } else { (bars[0], None) };
            editor.type_at(caret, anchor, "", window, cx);
            editor.perform_all(&["EditorToggleInsertState".to_owned()], window, cx);
            for step in steps {
                if step.starts_with("Editor") || step.starts_with('$') {
                    editor.perform_all(&[step.to_string()], window, cx);
                } else {
                    editor.type_keys(step, window, cx);
                }
            }
            let mut text: Vec<char> = editor.text().chars().collect();
            let mut carets: Vec<_> = editor.carets().iter().map(|own| editor.char_index(own.caret)).collect();
            carets.sort_unstable();
            carets.into_iter().rev().for_each(|caret| text.insert(caret, '|'));
            text.into_iter().collect::<String>()
        });
        done.unwrap()
    }

    #[gpui::test]
    fn what_is_typed_goes_over_what_is_there(cx: &mut gpui::TestAppContext) {
        let mut typed = |text: &str, steps: &[&str]| after(text, steps, cx);
        assert_eq!(typed("class A { int |abc; }", &["xyz"]), "class A { int xyz|; }");
        // Nothing goes with a bracket.
        assert_eq!(typed("class A { int |abc; }", &["xyz(\""]), "class A { int xyz(\"|}");
        // Over what is selected, and one more.
        assert_eq!(typed("class A { int |abc|def; }", &["x"]), "class A { int x|ef; }");
        // Not past the line's end.
        assert_eq!(typed("class A {\n  int ab|\n  int c;\n}", &["xy"]), "class A {\n  int abxy|\n  int c;\n}");
        let two = "class A {\n  int| ab;\n  int cd;\n}";
        assert_eq!(typed(two, &["EditorCloneCaretBelow", "xy("]), "class A {\n  intxy(|;\n  intxy(|;\n}");
        assert_eq!(typed("a|bcdef", &["xyz", "$Undo"]), "a|bcdef");
        assert_eq!(typed(two, &["EditorCloneCaretBelow", "xy(", "$Undo"]), "class A {\n  int| ab;\n  int| cd;\n}");
    }

    #[gpui::test]
    fn enter_goes_to_the_next_line(cx: &mut gpui::TestAppContext) {
        let mut done = |text: &str, steps: &[&str]| after(text, steps, cx);
        let text = "class A {\n  int| ab;\n  int c;\n}";
        assert_eq!(done(text, &["\n"]), "class A {\n  int ab;\n|  int c;\n}");
        assert_eq!(done(text, &["\n\n\n\n"]), "class A {\n  int ab;\n  int c;\n}\n\n|");
        // What is selected goes.
        assert_eq!(done("class A {\n  |int| ab;\n}", &["\n"]), "class A {\n   ab;\n|}");
        assert_eq!(done("class A {\n  int ab;\n|}|", &["\n", "$Undo"]), "class A {\n  int ab;\n}|");
        assert_eq!(done("class A {\n  int| ab;\n}", &["EditorStartNewLine"]), "class A {\n  int ab;\n|}");
        assert_eq!(done("class A {\n  int ab;\n|}", &["EditorStartNewLineBefore"]), "class A {\n  int ab;\n}|\n");
        // As End goes: not past blanks at first.
        assert_eq!(done("class A {\n  int| ab;  \n}", &["EditorStartNewLineBefore"]), "class A {\n  int ab;|  \n}");
        assert_eq!(done("class A {\n  int ab;\n}|\n", &["EditorSplitLine"]), "class A {\n  int ab;\n}|\n");
        assert_eq!(done("class A {\n  int ab;\n}|", &["EditorSplitLine"]), "class A {\n  int ab;\n}|\n");
        assert_eq!(done("|", &["\n", "EditorStartNewLineBefore", "x"]), "x|");
    }
}
