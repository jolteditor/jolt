// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleColumnModeAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/SelectionModelImpl.java
// - platform/platform-api/src/com/intellij/openapi/editor/EditorModificationUtil.java

//! calcBlockSelectionState: the two corners retain direction, and each intervening
//! line gets a caret at the same logical (tab-expanded) column, even past its end.
use crate::line_actions::{Replacement, advance, visual_column};
use crate::{Document, Position};

#[derive(Clone, Copy, Debug)]
pub(super) struct Block {
    pub first: usize,
    pub last: usize,
    pub left: usize,
    pub right: usize,
    pub lead: usize,
    pub primary: usize,
}

pub(super) fn logical(doc: &Document, p: Position) -> usize {
    doc.visual_column(p.line, p.column) + p.column.saturating_sub(doc.line_len(p.line))
}

fn index(text: &str, target: usize, tab: usize) -> usize {
    let mut col = 0;
    for (i, ch) in text.chars().enumerate() {
        if col >= target {
            return i;
        }
        col = advance(col, ch, tab);
    }
    text.chars().count() + target.saturating_sub(col)
}

pub(super) fn position(doc: &Document, line: usize, col: usize) -> Position {
    Position { line, column: index(&doc.line(line), col, doc.tab_size()) }
}

impl Block {
    pub fn new(doc: &Document, a: Position, b: Position) -> Self {
        let x = logical(doc, a);
        let y = logical(doc, b);
        Self { first: a.line.min(b.line), last: a.line.max(b.line), left: x.min(y), right: x.max(y), lead: y, primary: b.line }
    }

    pub fn contains(self, doc: &Document, p: Position) -> bool {
        (self.first..=self.last).contains(&p.line) && (self.left..=self.right).contains(&logical(doc, p))
    }

    /// The characters of each line that `copy` takes, without the spaces it fills short lines with.
    pub fn ranges(self, doc: &Document) -> Vec<std::ops::Range<usize>> {
        let range = |line| {
            let (text, len) = (doc.line(line), doc.line_len(line));
            let at = |column| doc.char_index(line, index(&text, column, doc.tab_size()).min(len));
            at(self.left)..at(self.right)
        };
        (self.first..=self.last).map(range).collect()
    }

    pub fn copy(self, doc: &Document) -> String {
        let mut result = String::new();
        for line in self.first..=self.last {
            if line > self.first {
                result.push('\n');
            }
            let text = doc.line(line);
            let start = index(&text, self.left, doc.tab_size());
            let end = index(&text, self.right, doc.tab_size());
            result.push_str(&doc.line_slice(line, start, end));
            result.extend(std::iter::repeat_n(' ', end.saturating_sub(start.max(doc.line_len(line)))));
        }
        result
    }

    /// Submit one contiguous undo record, preserving every intervening line break.
    /// One pasted line repeats. A rectangular clipboard distributes its lines.
    pub fn replace(self, doc: &Document, insert: &str, backspace: bool, delete: bool) -> Replacement {
        let mut left = self.left;
        let mut right = self.right;
        if left == right {
            if backspace {
                left = left.saturating_sub(1)
            }
            if delete {
                right += 1
            }
        }
        let normalized = insert.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<_> = normalized.split('\n').collect();
        let mut text = String::new();
        let mut caret = Position::default();
        let mut anchor = Position::default();
        for line in self.first..=self.last {
            if line > self.first {
                text.push_str(&doc.text(doc.char_index(line - 1, doc.line_len(line - 1)), doc.char_index(line, 0)));
            }
            let row = doc.line(line);
            let part = parts[(line - self.first) % parts.len()];
            let start = index(&row, left, doc.tab_size());
            let end = index(&row, right, doc.tab_size());
            let len = doc.line_len(line);
            text.push_str(&doc.line_slice(line, 0, start));
            if !part.is_empty() {
                text.extend(std::iter::repeat_n(' ', start.saturating_sub(len)));
                text.push_str(part);
            }
            let at = Position { line, column: start + part.chars().count() };
            if line == self.primary {
                caret = at
            } else if line == self.first || line == self.last {
                anchor = at
            }
            text.push_str(&doc.line_slice(line, end, len));
        }
        // Different paste lengths cannot be represented by a single rectangle.
        // Collapse to the primary caret instead of selecting a new block of text.
        let width = |part: &str| visual_column(part, doc.tab_size());
        let uniform = parts.iter().all(|part| width(part) == width(parts[0]));
        Replacement {
            start: doc.char_index(self.first, 0),
            end: doc.char_index(self.last, doc.line_len(self.last)),
            text,
            caret,
            anchor: (uniform && self.first != self.last).then_some(anchor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(line: usize, column: usize) -> Position {
        Position { line, column }
    }
    #[test]
    fn crossed_corners_and_reverse_direction() {
        let doc = Document::from_text("line1\nline2");
        for (a, b) in [(p(0, 4), p(1, 1)), (p(1, 4), p(0, 1)), (p(1, 1), p(0, 4))] {
            let block = Block::new(&doc, a, b);
            assert_eq!(block.copy(&doc), "ine\nine");
            let edit = block.replace(&doc, "π", false, false);
            assert_eq!(edit.text, "lπ1\nlπ2");
            assert_eq!(edit.caret, p(b.line, 2));
            assert_eq!(edit.anchor, Some(p(a.line, 2)));
        }
    }
    #[test]
    fn paste_distributes_lines_and_materializes_virtual_space_only_when_typing() {
        let doc = Document::from_text("\tab\r\nx\r\n    z");
        let block = Block::new(&doc, p(0, 1), p(2, 5));
        assert_eq!(block.copy(&doc), "a\n \nz");
        assert_eq!(block.replace(&doc, "1\n2\n3", false, false).text, "\t1b\r\nx   2\r\n    3");
        assert_eq!(block.replace(&doc, "", false, true).text, "\tb\r\nx\r\n    ");
    }
    #[test]
    fn vertical_carets_delete_without_joining_lines() {
        let doc = Document::from_text("ab\ncd");
        let block = Block::new(&doc, p(0, 1), p(1, 1));
        assert_eq!(block.replace(&doc, "", true, false).text, "b\nd");
        assert_eq!(block.replace(&doc, "", false, true).text, "a\nc");
    }
}
