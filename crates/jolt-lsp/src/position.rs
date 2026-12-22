// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lsp/src/util/Lsp4jUtil.kt in intellij-community.

//! Between LSP's positions (a line and a UTF-16 column) and character offsets.

use std::ops::Range;

use lsp_types::Position;
use ropey::Rope;

/// `getLsp4jPosition`.
pub fn to_position(text: &Rope, offset: usize) -> Position {
    let offset = offset.min(text.len_chars());
    let line = text.char_to_line(offset);
    let start = text.char_to_utf16_cu(text.line_to_char(line));
    Position::new(line as u32, (text.char_to_utf16_cu(offset) - start) as u32)
}

/// `getOffsetInDocument`: a column past the line's end counts as its end, as some servers send
/// such; none for a line that doesn't exist.
pub fn to_offset(text: &Rope, position: Position) -> Option<usize> {
    let (line, column) = (position.line as usize, position.character as usize);
    if line == text.len_lines() && column == 0 {
        return Some(text.len_chars());
    }
    let content = text.get_line(line)?;
    let mut len = content.len_chars();
    while len > 0 && matches!(content.char(len - 1), '\n' | '\r') {
        len -= 1;
    }
    let column = content.utf16_cu_to_char(column.min(content.char_to_utf16_cu(len)));
    Some(text.line_to_char(line) + column)
}

/// `getRangeInDocument`.
pub fn to_range(text: &Rope, range: lsp_types::Range) -> Option<Range<usize>> {
    let (start, end) = (to_offset(text, range.start)?, to_offset(text, range.end)?);
    (start <= end).then_some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_utf16() {
        let text = Rope::from_str("a𝄞b\r\nc\n");
        for (offset, position) in [(0, (0, 0)), (1, (0, 1)), (2, (0, 3)), (3, (0, 4)), (5, (1, 0)), (6, (1, 1)), (7, (2, 0))] {
            let position = Position::new(position.0, position.1);
            assert_eq!(to_position(&text, offset), position);
            assert_eq!(to_offset(&text, position), Some(offset));
        }
    }

    #[test]
    fn positions_outside_the_text() {
        let text = Rope::from_str("ab\r\n\nc");
        assert_eq!(to_offset(&text, Position::new(0, 80)), Some(2));
        assert_eq!(to_offset(&text, Position::new(1, 80)), Some(4));
        assert_eq!(to_offset(&text, Position::new(2, u32::MAX)), Some(6));
        assert_eq!(to_offset(&text, Position::new(3, 0)), Some(6));
        assert_eq!(to_offset(&text, Position::new(3, 1)), None);
        assert_eq!(to_offset(&text, Position::new(4, 0)), None);
        let reversed = lsp_types::Range::new(Position::new(2, 0), Position::new(0, 0));
        assert_eq!(to_range(&text, reversed), None);
    }
}
