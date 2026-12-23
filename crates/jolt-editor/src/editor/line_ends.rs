// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/actions/EditorActionUtil.java (moveCaretToLineStart, moveCaretToLineEnd).

//! Where Home and End go.

use super::*;

/// `findFirstNonSpaceColumnOnTheLine`.
pub(super) fn first_non_space(document: &Document, line: usize) -> Option<usize> {
    document.line(line).chars().position(|ch| !matches!(ch, ' ' | '\t' | '\n' | '\r'))
}

/// `moveCaretToLineStart` with Smart Home, for a caret on its line's first row: the first text,
/// and from there the line's start. From the start, an empty line's text is where the last text
/// above it starts.
fn smart_start(document: &Document, caret: Position) -> Position {
    let column = if caret.column == 0 {
        (0..=caret.line).rev().find_map(|line| first_non_space(document, line)).unwrap_or(0)
    } else {
        first_non_space(document, caret.line).filter(|column| *column < caret.column).unwrap_or(0)
    };
    Position { column: column.min(document.line_len(caret.line)), ..caret }
}

/// `moveCaretToLineEnd`: the end of the text, and from there the end of the white space after it.
fn line_end(document: &Document, caret: Position) -> Position {
    let line = document.line(caret.line);
    let text = line.trim_end_matches(['\n', '\r']).trim_end_matches([' ', '\t']).chars().count();
    Position { column: if text == caret.column { document.line_len(caret.line) } else { text }, ..caret }
}

impl Editor {
    pub(super) fn line_start(&self, caret: Position, cx: &App) -> Position {
        let smart = crate::SmartKeysSettings::get(cx).smart_home;
        // `moveCaretToStartOfSoftWrappedLine`: a wrapped row's start first.
        if self.soft_wraps()
            && let Some(view) = self.projection(cx)
        {
            let row = view.visual(caret).line;
            let start = view.logical(Position { line: row, column: 0 });
            if row > view.visual(Position { column: 0, ..caret }).line && start.line == caret.line {
                if start != caret || !smart {
                    return start;
                }
                return Position { column: first_non_space(&self.document, caret.line).unwrap_or(0), ..caret };
            }
        }
        if smart { smart_start(&self.document, caret) } else { Position { column: 0, ..caret } }
    }

    pub(super) fn line_end(&self, caret: Position) -> Position {
        line_end(&self.document, caret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, column: usize) -> Position {
        Position { line, column }
    }

    #[test]
    fn home_goes_to_the_text_then_to_the_line_start() {
        let document = Document::from_text("    one\n\n  \n");
        assert_eq!(smart_start(&document, at(0, 6)), at(0, 4));
        assert_eq!(smart_start(&document, at(0, 4)), at(0, 0));
        assert_eq!(smart_start(&document, at(0, 2)), at(0, 0));
        assert_eq!(smart_start(&document, at(0, 0)), at(0, 4));
        assert_eq!(smart_start(&document, at(1, 0)), at(1, 0));
        assert_eq!(smart_start(&document, at(2, 0)), at(2, 2));
    }

    #[test]
    fn end_goes_to_the_text_then_past_its_white_space() {
        let document = Document::from_text("one  \n   \n");
        assert_eq!(line_end(&document, at(0, 1)), at(0, 3));
        assert_eq!(line_end(&document, at(0, 3)), at(0, 5));
        assert_eq!(line_end(&document, at(0, 5)), at(0, 3));
        assert_eq!(line_end(&document, at(1, 0)), at(1, 3));
    }
}
