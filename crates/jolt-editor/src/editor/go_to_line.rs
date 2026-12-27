// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/util/EditorGotoLineNumberDialog.java (doOKAction)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/RelativeLineHelper.kt (getLogicalLine)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorCoordinateMapper.java (logicalToVisualPosition)

//! Going to a line and column, a tab counting as the columns it takes (`LogicalPosition`).

use super::*;

impl Editor {
    /// The caret's line and column (`getCaretModel().getLogicalPosition()`).
    pub fn caret_in_columns(&self) -> (usize, usize) {
        (self.caret.line, crate::column::logical(&self.document, self.caret) + self.in_tab())
    }

    /// Goes to a line and column with one caret, nothing selected, and shows it in the middle of the view.
    pub fn go_to_line(&mut self, line: usize, column: usize, cx: &mut Context<Self>) {
        let from = self.saved_place(cx);
        self.start_command();
        self.secondary.clear();
        self.anchor = None;
        self.desired_x = None;
        let line = line.min(self.document.line_count().saturating_sub(1));
        let mut place = crate::column::position(&self.document, line, column);
        let is_in_tab = crate::column::logical(&self.document, place) > column;
        if is_in_tab {
            place.column -= 1;
        }
        self.move_caret(place, cx);
        // `EditorCoordinateMapper.logicalToVisualPosition`: inside the tab, but at the start of one that starts the line.
        if is_in_tab && place.column > 0 {
            self.set_in_tab(column - crate::column::logical(&self.document, place));
        }
        self.scroll_to_center(self.caret, cx);
        self.navigated(from, cx);
        cx.notify();
    }

    /// The line so many lines below the caret's, or above it, folded ones counting as one with the line that they show in.
    pub fn line_from_caret(&self, lines: i32) -> usize {
        let last = self.document.line_count().saturating_sub(1);
        let folds = &self.layout.folds;
        let step = |line: usize| line.saturating_add_signed(lines.signum() as isize).min(last);
        if folds.is_empty() {
            return self.caret.line.saturating_add_signed(lines as isize).min(last);
        }
        let shown_with = |line: usize| folds.joined_lines(&self.document, (line, line));
        let border = |line: usize| if lines < 0 { shown_with(line).0 } else { shown_with(line).1 };
        let mut line = border(self.caret.line);
        for _ in 0..lines.unsigned_abs() {
            let next = border(step(line));
            if next == line {
                break;
            }
            line = next;
        }
        shown_with(line).0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn with_editor(text: &str, cx: &mut gpui::TestAppContext, check: impl FnOnce(&mut Editor, &mut Context<Editor>)) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).unwrap());
        let (editor, mut cx) = cx.add_window_view(|window, cx| Editor::new(Arc::new(Document::from_text(text)), window, cx));
        let cx = &mut cx;
        editor.update(cx, check);
    }

    #[gpui::test]
    fn a_tab_takes_its_columns(cx: &mut gpui::TestAppContext) {
        with_editor("one\n\ta\tb\nlast", cx, |editor, cx| {
            let mut gone = |line, column| {
                editor.go_to_line(line, column, cx);
                (editor.caret, editor.caret_in_columns())
            };
            assert_eq!(gone(1, 4), (Position { line: 1, column: 1 }, (1, 4)));
            assert_eq!(gone(1, 2), (Position { line: 1, column: 0 }, (1, 0)));
            assert_eq!(gone(1, 6), (Position { line: 1, column: 2 }, (1, 6)));
            assert_eq!(gone(1, 8), (Position { line: 1, column: 3 }, (1, 8)));
            // No further than the text.
            assert_eq!(gone(1, 80), (Position { line: 1, column: 4 }, (1, 9)));
            assert_eq!(gone(80, 2), (Position { line: 2, column: 2 }, (2, 2)));
        });
    }

    #[gpui::test]
    fn folded_lines_count_as_one(cx: &mut gpui::TestAppContext) {
        with_editor("0\n1\n2\n3\n4\n5\n6", cx, |editor, cx| {
            editor.go_to_line(1, 0, cx);
            assert_eq!([2, -1, 9, -9].map(|lines| editor.line_from_caret(lines)), [3, 0, 6, 0]);
            // Lines 2 to 4 in one row.
            editor.layout.folds.add_collapsed(4..9, "...".into());
            assert_eq!([1, 2, 3, 9].map(|lines| editor.line_from_caret(lines)), [2, 5, 6, 6]);
            editor.go_to_line(5, 0, cx);
            assert_eq!([-1, -2, -9].map(|lines| editor.line_from_caret(lines)), [2, 1, 0]);
        });
    }
}
