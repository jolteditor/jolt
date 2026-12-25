// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (getSelectedLines, isSomeRangeSelected, moveCaretToLineRangeIfNeeded)
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerBlockOperations.kt (getRangesForLines)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/LineStatusActionBase.java

//! The changes since the last commit that the carets and selections are at.

use super::*;
use crate::line_status::{LineStatusRange, is_selected_by_line, ranges_for_lines};

impl Editor {
    /// The lines of the selections, and those shown in the carets' rows; past the last line at the end of the text.
    fn selected_lines(&self, cx: &App) -> Vec<std::ops::Range<usize>> {
        let (lines, end) = (self.document.line_count(), self.document.len_chars());
        let projection = self.projection(cx);
        // `EditorUtil.calcSurroundingRange`.
        let shown_with = |caret: Position| match projection.as_deref() {
            Some(view) => {
                let row = view.visual(caret).line;
                let line_of = |row: usize| {
                    if row < view.doc.line_count() { view.logical(Position { line: row, column: 0 }).line } else { lines - 1 }
                };
                let first = line_of(row);
                first..line_of(row + 1).max(first + 1)
            }
            None => caret.line..caret.line + 1,
        };
        let mut selected = Vec::new();
        for (anchor, caret) in self.carets() {
            let last = if anchor == caret {
                selected.push(shown_with(caret));
                caret
            } else {
                let (from, to) = (anchor.min(caret), anchor.max(caret));
                selected.push(from.line..to.line + 1);
                to
            };
            if self.char_index(last) == end {
                selected.push(lines..lines + 1);
            }
        }
        selected
    }

    /// The changes in the lines of the carets and selections (`LineStatusTrackerI.getRangesForLines`).
    pub fn selected_changes(&self, cx: &App) -> Vec<LineStatusRange> {
        ranges_for_lines(&self.line_status(), &self.selected_lines(cx))
    }

    /// `LineStatusActionBase.isSomeChangeSelected`: a selection or several carets count without a look at their lines.
    pub fn is_some_change_selected(&self, cx: &App) -> bool {
        self.line_status.is_some() && (!self.secondary.is_empty() || self.selection().is_some() || !self.selected_changes(cx).is_empty())
    }

    /// `DiffUtil.moveCaretToLineRangeIfNeeded`.
    pub fn move_caret_to_change(&mut self, range: LineStatusRange, cx: &mut Context<Self>) {
        if !is_selected_by_line(&range, self.caret.line) {
            self.secondary.clear();
            self.move_caret_to_line(range.line1, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn finds_the_changes_at_carets_and_selections(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text("0\n1\n2\n3\n4"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        let range = |line1, line2| LineStatusRange { line1, line2, vcs_line1: line1, vcs_line2: line1 + 1 };
        let found = |editor: &mut Editor, from: usize, to: usize, cx: &mut Context<Editor>| {
            editor.select_range(from, to, cx);
            let lines: Vec<_> = editor.selected_changes(cx).iter().map(|range| range.line1).collect();
            (lines, editor.is_some_change_selected(cx))
        };
        window
            .update(cx, |editor, _, cx| {
                assert_eq!(found(editor, 2, 2, cx), (vec![], false));
                editor.set_line_status(Some(vec![range(1, 2).into(), range(3, 3).into(), range(5, 5).into()]), cx);
                assert_eq!(found(editor, 0, 0, cx), (vec![], false));
                assert_eq!(found(editor, 2, 2, cx), (vec![1], true));
                assert_eq!(found(editor, 6, 6, cx), (vec![3], true));
                assert_eq!(found(editor, 3, 7, cx), (vec![1, 3], true));
                assert_eq!(found(editor, 0, 1, cx), (vec![], true));
                // Lines deleted after the last one are at the text's end.
                assert_eq!(found(editor, 9, 9, cx), (vec![5], true));
            })
            .unwrap();
    }
}
