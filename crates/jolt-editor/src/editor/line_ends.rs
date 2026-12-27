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
/// above it starts. A caret inside a tab isn't at the start.
fn smart_start(document: &Document, caret: Position, in_tab: bool) -> Position {
    let column = if caret.column == 0 && !in_tab {
        (0..=caret.line).rev().find_map(|line| first_non_space(document, line)).unwrap_or(0)
    } else {
        first_non_space(document, caret.line).filter(|column| *column < caret.column).unwrap_or(0)
    };
    Position { column: column.min(document.line_len(caret.line)), ..caret }
}

/// `moveCaretToLineEnd` in the rows shown: the row's end, from there the line's end, and before white space there first, unless it
/// goes on to a wrap. `shown` is where the caret is in the rows. With a wrapped row's end, where that is shown.
fn line_end(document: &Document, view: Option<&projection::Projection>, caret: Position, shown: Position) -> (Position, Option<Position>) {
    let whole = |line| (Position { line, column: document.line_len(line) }, None);
    let row = view.map(|view| view.row_end(shown.line));
    let (end, beside) = match (view, row) {
        (Some(view), Some((end, _))) if end == shown => whole(view.logical(end).line),
        (Some(view), Some((end, wrapped))) => (view.logical(end), wrapped.then_some(end)),
        _ => whole(caret.line),
    };
    let line = document.line(end.line);
    let before: Vec<_> = line.chars().take(end.column).collect();
    let blank = before.iter().rev().take_while(|ch| matches!(ch, ' ' | '\t')).count();
    let text = Position { column: end.column - blank, ..end };
    let wraps = |column: usize| view.is_some_and(|view| view.wraps_at(Position { column, ..end }));
    if text == end || text == caret || (text.column..end.column).any(wraps) { (end, beside) } else { (text, None) }
}

impl Editor {
    /// `moveCaretToLineStart`.
    pub(super) fn move_to_line_start(&mut self, extend: bool, cx: &mut Context<Self>) {
        let smart = crate::SmartKeysSettings::get(cx).smart_home;
        let caret = self.caret;
        if let Some(view) = self.projection(cx) {
            let shown = self.shown_caret(Some(&view));
            let first = view.visual(Position { column: 0, ..caret }).line;
            let start = view.logical(Position { column: 0, ..shown });
            if shown.line > first && start.line == caret.line && view.wraps_at(start) {
                // `moveCaretToStartOfSoftWrappedLine`: the row's text, its indentation's start, then the line's text.
                if !smart || (1..=view.visual(start).column).contains(&shown.column) {
                    return self.set_shown_caret(&view, Position { column: 0, ..shown }, extend, cx);
                }
                let text = Position { column: first_non_space(&self.document, caret.line).unwrap_or(0), ..caret };
                return match shown.column {
                    0 => self.set_caret(text, extend, cx),
                    _ => self.set_caret(start, extend, cx),
                };
            }
        }
        // In a row after something folded that starts in a line before: the row's start (`getNotFoldedLineStartOffset`).
        let mut first = caret.line;
        while let Some(folded) = self.document.char_index(first, 0).checked_sub(1).and_then(|end| self.layout.folds.collapsed_at(end)) {
            first = self.position_of(folded.start).line;
        }
        if first < caret.line && !self.column_mode {
            let shown = self.shown_caret(self.projection(cx).as_deref()).column;
            let text = first_non_space(&self.document, first).filter(|column| smart && *column < shown);
            return self.set_caret(Position { line: first, column: text.unwrap_or(0) }, extend, cx);
        }
        let start = if smart { smart_start(&self.document, caret, self.in_tab() > 0) } else { Position { column: 0, ..caret } };
        self.set_caret(start, extend, cx);
    }

    /// `moveCaretToLineEnd`.
    pub(super) fn line_end(&self, cx: &App) -> (Position, Option<Position>) {
        let view = self.projection(cx);
        line_end(&self.document, view.as_deref(), self.caret, self.shown_caret(view.as_deref()))
    }

    /// `moveCaretRelatively` at a wrap: Right to a wrapped row's end stays there, and from there and from the space beside the wrap
    /// it goes to the next row's text. Left goes back to the row's end. Whether the caret moved so.
    pub(super) fn cross_wrap(&mut self, right: bool, extend: bool, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.projection(cx) else { return false };
        let caret = self.caret;
        let shown = self.shown_caret(Some(&view));
        let before = || view.row_end(view.visual(caret).line.saturating_sub(1)).0;
        let next = Position { column: caret.column + 1, ..caret };
        let to = if view.wraps_at(caret) {
            match (right, shown == view.visual(caret)) {
                // From the row's text, or its end, on in the text.
                (true, true) => return false,
                (false, false) if shown == before() => return false,
                (true, false) => None,
                (false, _) => Some(before()),
            }
        } else if right && caret.column < self.document.line_len(caret.line) && view.wraps_at(next) {
            Some(view.row_end(shown.line).0)
        } else {
            return false;
        };
        self.desired_x = None;
        match to {
            Some(end) => self.set_shown_caret(&view, end, extend, cx),
            None => self.set_caret(caret, extend, cx),
        }
        true
    }

    /// The end of the wrapped row that `point` is past (`getTargetPosition`).
    pub(super) fn wrapped_end_at(&self, point: Point<Pixels>, cx: &App) -> Option<Position> {
        let view = self.projection(cx)?;
        let metrics = self.metrics(cx);
        let bounds = self.painted.get();
        let row = ((point.y - bounds.origin.y + self.scroll.y) / metrics.line_height_px()).floor().max(0.) as usize;
        if row >= view.doc.line_count() {
            return None;
        }
        let (end, wrapped) = view.row_end(row);
        let x = point.x - self.text_left(bounds, &self.gutter(cx), cx) + self.scroll.x;
        if !wrapped {
            return None;
        }
        let end_x = self.x_of_shown(end, cx);
        let last = Position { column: end.column.saturating_sub(1), ..end };
        let half = if self.has_block_caret(cx) { 0. } else { (end_x - self.x_of_shown(last, cx)) / 2. };
        (f32::from(x) >= end_x - half).then_some(end)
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
        assert_eq!(smart_start(&document, at(0, 6), false), at(0, 4));
        assert_eq!(smart_start(&document, at(0, 4), false), at(0, 0));
        assert_eq!(smart_start(&document, at(0, 2), false), at(0, 0));
        assert_eq!(smart_start(&document, at(0, 0), false), at(0, 4));
        assert_eq!(smart_start(&document, at(1, 0), false), at(1, 0));
        assert_eq!(smart_start(&document, at(2, 0), false), at(2, 2));
        assert_eq!(smart_start(&Document::from_text("\tone"), at(0, 0), true), at(0, 0));
    }

    #[test]
    fn end_goes_to_the_text_then_past_its_white_space() {
        let document = Document::from_text("one  \n   \n");
        assert_eq!(line_end(&document, None, at(0, 1), at(0, 1)), (at(0, 3), None));
        assert_eq!(line_end(&document, None, at(0, 3), at(0, 3)), (at(0, 5), None));
        assert_eq!(line_end(&document, None, at(0, 5), at(0, 5)), (at(0, 3), None));
        assert_eq!(line_end(&document, None, at(1, 0), at(1, 0)), (at(1, 3), None));
    }
}
