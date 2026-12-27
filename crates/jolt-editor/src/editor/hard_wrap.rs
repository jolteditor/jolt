// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/AutoHardWrapHandler.java
// - platform/platform-impl/src/com/intellij/formatting/LineWrappingUtil.java

//! A field's right margin, and line breaks where its lines go past it.

use std::ops::Range;
use std::sync::Arc;

use super::*;
use crate::text_actions;

/// The right margin of a field, which has none unless it is given one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldMargin {
    pub column: usize,
    /// `EditorSettings.isRightMarginShown`.
    pub shown: bool,
    /// `EditorSettings.isWrapWhenTypingReachesRightMargin`.
    pub wraps_typing: bool,
}

/// The line break that typing brought last, for as long as the user types before it in the same row (`AutoWrapChange`).
pub(super) struct AutoWrap {
    /// The text after it (`modificationStamp`).
    document: Arc<Document>,
    inserted: Range<usize>,
    line: usize,
    row: usize,
}

impl Editor {
    pub fn set_field_margin(&mut self, margin: FieldMargin, cx: &mut Context<Self>) {
        if self.field_margin != Some(margin) {
            self.field_margin = Some(margin);
            cx.notify();
        }
    }

    /// The text before something is typed, if that may break lines.
    pub(super) fn before_hard_wrap(&self) -> Option<Arc<Document>> {
        (!self.overwriting && self.field_margin.is_some_and(|margin| margin.wraps_typing)).then(|| self.document.clone())
    }

    /// `wrapLineIfNecessary`: breaks the caret's line if what was typed made it longer than the margin. `before` is the text
    /// before that. The last break goes first if the caret is still before it, so that what it moved down stays together.
    pub(super) fn wrap_typed_line(&mut self, before: &Arc<Document>, cx: &mut Context<Self>) {
        let last = self.auto_wrap.take();
        let Some(margin) = self.field_margin.filter(|margin| margin.wraps_typing && margin.column > 0) else { return };
        if Arc::ptr_eq(before, &self.document) || !self.secondary.is_empty() || self.selection().is_some() {
            return;
        }
        let caret = self.caret_offset();
        let typed = self.document.len_chars().saturating_sub(before.len_chars());
        let row = |this: &Self, cx: &App| this.shown_caret(this.projection(cx).as_deref()).line;
        // `charTyped`.
        let last = last.filter(|last| {
            Arc::ptr_eq(&last.document, before)
                && caret <= last.inserted.start
                && (last.line, last.row) == (self.document.position_of(caret).0, row(self, cx))
        });
        let mut last = last.map(|last| AutoWrap { inserted: last.inserted.start + typed..last.inserted.end + typed, ..last });
        let line = self.document.position_of(caret).0;
        let end = Position { line, column: self.document.line_len(line) };
        if crate::column::logical(&self.document, end) <= margin.column {
            if let Some(last) = &mut last {
                last.document = self.document.clone();
            }
            self.auto_wrap = last;
            return;
        }
        if let Some(last) = last {
            self.edit_with_typing(last.inserted, "", caret, cx);
        }
        let row = row(self, cx);
        let start = self.document.char_index(line, 0);
        let Some(at) = text_actions::wrap_typed(&self.document, line, margin.column).map(|column| start + column) else { return };
        let indent: String = self.document.line(line).chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        let text = format!("\n{indent}");
        let length = text.chars().count();
        self.edit_with_typing(at..at, &text, if at < caret { caret + length } else { caret }, cx);
        self.auto_wrap = Some(AutoWrap { document: self.document.clone(), inserted: at..at + length, line, row });
    }

    /// A change that belongs to the typing before it and after it. The caret is at `caret` then.
    fn edit_with_typing(&mut self, range: Range<usize>, text: &str, caret: usize, cx: &mut Context<Self>) {
        let mut after = (*self.document).clone();
        after.replace(range.start, range.end, text);
        let (line, column) = after.position_of(caret);
        self.join_next_step();
        self.edit_with_caret(range.start, range.end, text.to_owned(), false, Some(CaretState::at(Position { line, column })), cx);
        if let Some(step) = self.undo.last_mut() {
            step.typing = true;
        }
    }

    /// `doWrapLongLinesIfNecessary`: breaks `lines` where they are longer than `margin`. The caret goes to the last line that
    /// this makes.
    pub fn wrap_long_lines(&mut self, lines: Range<usize>, margin: usize, cx: &mut Context<Self>) {
        if let Some((range, text, caret)) = text_actions::wrap_lines(&self.document, lines, margin) {
            self.secondary.clear();
            self.edit(range.start, range.end, &text, false, cx);
            self.anchor = None;
            self.move_caret(self.position_of(range.start + caret), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What typing makes of a text with a margin at 10 columns, `|` being the caret, and what one undo makes of that.
    fn typed(text: &str, keys: &str, cx: &mut gpui::TestAppContext) -> (String, String) {
        cx.update(|cx| {
            if !cx.has_global::<crate::GeneralSettings>() {
                jolt_ui::init("Islands Dark", cx).unwrap();
            }
        });
        let caret = text.chars().position(|c| c == '|').unwrap();
        let document = Arc::new(Document::from_text(&text.replace('|', "")));
        let (editor, mut cx) = cx.add_window_view(|window, cx| {
            let mut editor = Editor::new(document, window, cx);
            editor.set_embedded("", cx);
            editor.set_field_margin(FieldMargin { column: 10, shown: true, wraps_typing: true }, cx);
            editor
        });
        let cx = &mut cx;
        let shown = |editor: &Editor| {
            let mut text: Vec<char> = editor.text().chars().collect();
            text.insert(editor.caret_offset(), '|');
            text.into_iter().collect()
        };
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.type_at(caret, None, keys, window, cx);
                let after = shown(editor);
                editor.undo(cx);
                (after, shown(editor))
            })
        })
    }

    #[gpui::test]
    fn typing_breaks_a_line_past_the_margin(cx: &mut gpui::TestAppContext) {
        assert_eq!(typed("aaa bbb cc|", "c", cx).0, "aaa bbb ccc|".replace("aaa bbb ccc", "aaa bbb \nccc"));
        assert_eq!(typed("aaa bbb |", "cccc dddd", cx), ("aaa bbb \ncccc dddd|".into(), "aaa bbb |".into()));
        assert_eq!(typed("  aa bbb |", "ccc", cx).0, "  aa bbb \n  ccc|");
        // No place to break at.
        assert_eq!(typed("aaaaaaaaaa|", "aa", cx).0, "aaaaaaaaaaaa|");
    }

    #[gpui::test]
    fn what_typing_moves_down_stays_in_one_line(cx: &mut gpui::TestAppContext) {
        let (after, undone) = typed("a |bb cc dd", "xy z", cx);
        assert_eq!((after.as_str(), undone.as_str()), ("a xy z|bb \ncc dd", "a |bb cc dd"));
    }

    #[gpui::test]
    fn wraps_long_lines(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).unwrap());
        let document = Arc::new(Document::from_text("aaa bbb ccc ddd eee\nx\naaa bbb ccc ddd"));
        let (editor, mut cx) = cx.add_window_view(|window, cx| Editor::new(document, window, cx));
        let cx = &mut cx;
        editor.update(cx, |editor, cx| {
            editor.wrap_long_lines(1..3, 10, cx);
            assert_eq!(editor.text(), "aaa bbb ccc ddd eee\nx\naaa bbb \nccc ddd");
            assert_eq!(editor.caret_offset(), editor.document().char_index(3, 0));
            let same = editor.document().clone();
            editor.wrap_long_lines(1..4, 10, cx);
            assert!(Arc::ptr_eq(&same, editor.document()));
        });
    }
}
