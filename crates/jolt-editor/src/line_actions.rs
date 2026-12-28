// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DuplicateAction.java
// - platform/lang-impl/src/com/intellij/openapi/editor/actions/NamedElementDuplicateHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AbstractPermuteLinesHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SortLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ReverseLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/UniqueLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleCaseAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/MoveLineHandler.java
// - platform/lang-api/src/com/intellij/codeInsight/editorActions/moveUpDown/LineMover.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/IndentSelectionAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/UnindentSelectionAction.java

//! Single-caret editing commands. Each returns one replacement and the selection after it,
//! so undo and redo can use the same history as typing.

use std::ops::Range;

use crate::editor::caret_state::CaretState;
use crate::{Document, Position};

pub(crate) struct Replacement {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub after: CaretState,
}

type Selection = Option<(Position, Position)>;

fn offset(doc: &Document, p: Position) -> usize {
    doc.char_index(p.line, p.column)
}

pub(crate) fn line_end(doc: &Document, line: usize) -> usize {
    doc.char_index(line, doc.line_len(line))
}

// Jolt keeps the file's actual line breaks in the rope. IntelliJ has already normalized
// them to LF by the time the handlers run.
pub(crate) fn separator(doc: &Document, line: usize) -> String {
    doc.text(line_end(doc, line), doc.char_index(line + 1, 0))
}

/// What is selected, or the caret's line with those that show with it, from the first to the last of `lines`.
pub(crate) fn duplicate(doc: &Document, caret: Position, selection: Selection, lines: (usize, usize)) -> Replacement {
    if let Some((a, b)) = selection {
        let end = offset(doc, b);
        let column = if a.line == b.line { b.column + (b.column - a.column) } else { b.column };
        let after = (b, Position { line: b.line + (b.line - a.line), column }).into();
        return Replacement { start: end, end, text: doc.text(offset(doc, a), end), after };
    }
    let (first, last) = lines;
    let start = doc.char_index(first, 0);
    let (end, text) = if last + 1 < doc.line_count() {
        let end = doc.char_index(last + 1, 0);
        (end, doc.text(start, end))
    } else {
        let mut text = if last == 0 { "\n".to_owned() } else { separator(doc, last - 1) };
        text.push_str(&doc.text(start, doc.len_chars()));
        (doc.len_chars(), text)
    };
    Replacement { start: end, end, text, after: CaretState::at(Position { line: caret.line + last + 1 - first, ..caret }) }
}

/// The caret to duplicate lines with: at the name of what they declare, if it is elsewhere (`NamedElementDuplicateHandler`).
pub(crate) fn at_declared_name(doc: &Document, caret: Position, (first, last): (usize, usize)) -> Position {
    doc.parse(None);
    let end = if last + 1 < doc.line_count() { doc.char_index(last + 1, 0) } else { doc.len_chars() };
    let Some(name) = doc.declared_name(doc.char_index(first, 0)..end) else { return caret };
    if (name.start..=name.end).contains(&doc.char_index(caret.line, caret.column)) {
        return caret;
    }
    let (line, column) = doc.position_of(name.start);
    Position { line, column }
}

/// Replacements in order as a single one.
pub(crate) fn merged(doc: &Document, edits: &[(Range<usize>, String)]) -> Option<(Range<usize>, String)> {
    let ((first, _), (last, _)) = (edits.first()?, edits.last()?);
    let (mut text, mut at) = (String::new(), first.start);
    for (range, inserted) in edits {
        text.push_str(&doc.text(at, range.start));
        text.push_str(inserted);
        at = range.end;
    }
    Some((first.start..last.end, text))
}

/// An indentation of `width` columns, with tabs of `tab` columns or without.
pub(crate) fn blanks(width: usize, tabs: bool, tab: usize) -> String {
    if tabs { "\t".repeat(width / tab) + &" ".repeat(width % tab) } else { " ".repeat(width) }
}

/// Moves the lines of the carets and selections by a level (`IndentSelectionAction.doIndent`,
/// `UnindentSelectionAction`): what replaces what, and the selections after it.
pub(crate) fn indent(doc: &Document, carets: &[CaretState], back: bool) -> (Range<usize>, String, Vec<CaretState>) {
    let (level, tabs) = doc.indent_style();
    let own: Vec<_> = carets.iter().map(|caret| lines(caret.selection())).collect();
    let mut after = carets.to_vec();
    let mut edits = Vec::new();
    let mut done = std::collections::BTreeSet::new();
    for line in own.iter().flat_map(|&(first, last)| first..=last) {
        if !done.insert(line) {
            continue;
        }
        let text = doc.line(line);
        let mut end = text.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let caret = carets.iter().map(|caret| caret.caret).find(|caret| caret.line == line);
        // On a blank line only what is before the caret counts.
        if let Some(caret) = caret.filter(|caret| end == doc.line_len(line) && caret.column < end) {
            end = caret.column;
        }
        let width = doc.visual_column(line, end);
        let new = blanks(if back { width.saturating_sub(level) } else { width + level }, tabs, doc.tab_size());
        let length = new.chars().count();
        for (index, state) in after.iter_mut().enumerate() {
            let (start, stop) = state.selection();
            // Whole lines stay selected from the first one's start.
            let whole = start != stop && start.column == 0 && (stop.column == 0 || offset(doc, stop) == doc.len_chars());
            let first = own[index].0 == line;
            let place = |at: Position| match at {
                at if at.line != line => at,
                at if at.column >= end => Position { column: at.column - end + length, ..at },
                at => Position { column: at.column.min(length), ..at },
            };
            *state = if whole && first { CaretState::selecting((start, place(stop)), place(state.caret)) } else { state.moved(place) };
        }
        let start = doc.char_index(line, 0);
        edits.push((start..start + end, new));
    }
    edits.sort_by_key(|(range, _)| range.start);
    let (range, text) = merged(doc, &edits).unwrap_or_default();
    (range, text, after)
}

/// The line starting exactly at the end of a selection is outside it.
pub(crate) fn lines((a, b): (Position, Position)) -> (usize, usize) {
    (a.line, b.line - usize::from(b.column == 0 && b.line > a.line))
}

/// The lines from `first` to `last`, for a caret that shows in the column `visual`.
pub(crate) fn delete(doc: &Document, (first, last): (usize, usize), visual: usize) -> Replacement {
    let (start, end, target) = if last + 1 < doc.line_count() {
        (doc.char_index(first, 0), doc.char_index(last + 1, 0), last + 1)
    } else {
        let previous = first.saturating_sub(1);
        (if first == 0 { 0 } else { line_end(doc, previous) }, doc.len_chars(), previous)
    };
    let line = first.min(target);
    let column = if start == 0 && end == doc.len_chars() {
        0
    } else {
        let mut x = 0;
        doc.line_slice(target, 0, visual)
            .chars()
            .take_while(|&ch| {
                x = advance(x, ch, doc.tab_size());
                x <= visual
            })
            .count()
    };
    Replacement { start, end, text: String::new(), after: CaretState::at(Position { line, column }) }
}

/// The column after a character at `column`, with tabs of `tab` columns.
pub(crate) fn advance(column: usize, ch: char, tab: usize) -> usize {
    column + if ch == '\t' { tab - column % tab } else { 1 }
}

pub(crate) fn visual_column(text: &str, tab: usize) -> usize {
    text.chars().fold(0, |column, ch| advance(column, ch, tab))
}

pub(crate) fn permutation_range(doc: &Document, selection: Selection) -> Option<(usize, usize)> {
    let (start, end) = lines(selection.unwrap_or_else(|| {
        let line = doc.line_count() - 1;
        (Position::default(), Position { line, column: doc.line_len(line) })
    }));
    (start < end).then_some((start, end))
}

pub(crate) fn permute(doc: &Document, caret: Position, selection: Selection, id: &str) -> Option<Replacement> {
    let (first, last) = permutation_range(doc, selection)?;
    // Retain line identity, even among equal strings (AbstractPermuteLinesHandler).
    let mut rows: Vec<_> = (first..=last).map(|i| (i, doc.line(i))).collect();
    if id == "EditorUniqueLines" {
        let mut seen = std::collections::HashSet::new();
        rows.retain(|(_, row)| seen.insert(row.clone()));
    } else if id == "EditorSortLines" {
        // Java's String.compareTo orders UTF-16 code units.
        rows.sort_by(|a, b| a.1.encode_utf16().cmp(b.1.encode_utf16()));
    } else {
        rows.reverse();
    }
    let mut text = String::new();
    let mut target = caret;
    if (first..=last).contains(&caret.line) && !rows.iter().any(|(line, _)| *line == caret.line) {
        // The caret's line is gone: the start of the next that stays.
        target = Position { line: first + rows.iter().take_while(|(line, _)| *line < caret.line).count(), column: 0 };
    }
    for (i, (original, row)) in rows.iter().enumerate() {
        if i > 0 {
            text.push_str(&separator(doc, first + i - 1));
        }
        if *original == caret.line {
            target.line = first + i;
        }
        text.push_str(row);
    }
    let after = selection.map_or(CaretState::at(target), |_| {
        // Not further by the lines that Unique Lines removed.
        let past = first + rows.len();
        let end = if last + 1 < doc.line_count() {
            Position { line: past, column: 0 }
        } else {
            Position { line: past - 1, column: rows.last().map_or(0, |(_, row)| row.chars().count()) }
        };
        (Position { line: first, column: 0 }, end).into()
    });
    Some(Replacement { start: doc.char_index(first, 0), end: line_end(doc, last), text, after })
}

/// `ToggleCaseAction.toCase`: not the escapes in strings.
pub(crate) fn in_case(doc: &Document, range: &std::ops::Range<usize>, lower: bool) -> String {
    let changed = |text: String| if lower { text.to_lowercase() } else { text.to_uppercase() };
    let mut escapes = doc.escapes(range.clone());
    escapes.sort_by_key(|escape| escape.start);
    let mut text = String::new();
    let mut at = range.start;
    for escape in escapes {
        let (start, end) = (escape.start.clamp(at, range.end), escape.end.clamp(at, range.end));
        text += &changed(doc.text(at, start));
        text += &doc.text(start, end);
        at = end;
    }
    text + &changed(doc.text(at, range.end))
}

pub(crate) fn transform(doc: &Document, caret: Position, selection: Selection, id: &str) -> Option<Replacement> {
    let (mut first, mut last) = lines(selection.unwrap_or((caret, caret)));
    let moving = matches!(id, "MoveLineUp" | "MoveLineDown");
    let down = id == "MoveLineDown";
    if moving {
        if down {
            // `checkLineMoverAvailable`: not past the text's last line break.
            let count = doc.line_count();
            if last + 1 >= count - usize::from(doc.line_len(count - 1) == 0) {
                return None;
            }
            last += 1;
        } else {
            first = first.checked_sub(1)?;
        }
    }
    if !moving {
        return None;
    }
    let place = |at: Position| match at.line + 1 {
        below if down => Position { line: below, ..at },
        _ => Position { line: at.line.saturating_sub(1), ..at },
    };
    let after = selection.map_or(CaretState::at(caret), |selection| CaretState::selecting(selection, caret)).moved(place);
    let mut rows: Vec<_> = (first..=last).map(|i| doc.line(i)).collect();
    if down {
        rows.rotate_right(1)
    } else {
        rows.rotate_left(1)
    }
    let mut text = String::new();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            text.push_str(&separator(doc, first + i - 1));
        }
        text.push_str(row);
    }
    // `insertLineBreakInTheEndIfMissing`.
    if last + 1 == doc.line_count() {
        text.push_str(&separator(doc, first));
    }
    Some(Replacement { start: doc.char_index(first, 0), end: line_end(doc, last), text, after })
}

#[test]
fn transformations_keep_boundaries() {
    let doc = Document::from_text("a\r\n  b\r\nc");
    let p = Position { line: 1, column: 2 };
    for (id, expected) in [("MoveLineUp", "  b\r\na\r\nc"), ("MoveLineDown", "a\r\nc\r\n  b\r\n")] {
        let mut out = doc.clone();
        let change = transform(&doc, p, None, id).unwrap();
        out.replace(change.start, change.end, &change.text);
        assert_eq!(out.contents(), expected);
    }
    assert!(transform(&doc, Position::default(), None, "MoveLineUp").is_none());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(line: usize, column: usize) -> Position {
        Position { line, column }
    }

    fn result(mut doc: Document, change: Replacement) -> (String, Position, Option<Position>) {
        doc.replace(change.start, change.end, &change.text);
        (doc.contents(), change.after.caret, change.after.selects().then_some(change.after.lead))
    }

    #[test]
    fn lines_are_indented_in_the_texts_own_style() {
        let indented = |text: &str, spans: &[(Position, Position)], back| {
            let mut doc = Document::from_text(text);
            let carets: Vec<_> = spans.iter().map(|span| (*span).into()).collect();
            let (range, new, after) = indent(&doc, &carets, back);
            doc.replace(range.start, range.end, &new);
            (doc.contents(), after.into_iter().map(CaretState::pair).collect::<Vec<_>>())
        };
        let spaces = "a\n  b\n    c\n  d\n";
        let (text, after) = indented(spaces, &[(pos(1, 0), pos(3, 0))], false);
        assert_eq!((text.as_str(), &after[..]), ("a\n    b\n      c\n  d\n", &[(pos(1, 0), pos(3, 0))][..]));
        let (text, after) = indented(spaces, &[(pos(1, 1), pos(1, 1)), (pos(3, 3), pos(3, 3))], true);
        assert_eq!((text.as_str(), &after[..]), ("a\nb\n    c\nd\n", &[(pos(1, 0), pos(1, 0)), (pos(3, 1), pos(3, 1))][..]));
        let (text, after) = indented("a\n\tb\n\t\tc\n", &[(pos(1, 1), pos(1, 2))], false);
        assert_eq!((text.as_str(), &after[..]), ("a\n\t\tb\n\t\tc\n", &[(pos(1, 2), pos(1, 3))][..]));
        // What is behind the caret on a blank line stays.
        assert_eq!(indented("    \n", &[(pos(0, 2), pos(0, 2))], false).0, "        \n");
    }

    #[test]
    fn duplicate_selection_and_final_line() {
        let doc = Document::from_text("αbc\r\ndef");
        let copy = duplicate(&doc, pos(0, 1), Some((pos(0, 1), pos(1, 2))), (0, 1));
        assert_eq!(result(doc.clone(), copy), ("αbc\r\ndebc\r\ndef".into(), pos(2, 2), Some(pos(1, 2))));
        let copy = duplicate(&doc, pos(1, 2), None, (1, 1));
        assert_eq!(result(doc, copy), ("αbc\r\ndef\r\ndef".into(), pos(2, 2), None));
        let doc = Document::from_text("");
        let copy = duplicate(&doc, pos(0, 0), None, (0, 0));
        assert_eq!(result(doc, copy), ("\n".into(), pos(1, 0), None));
    }

    #[test]
    fn duplicate_goes_to_the_name_of_a_declaration() {
        let mut doc = Document::from_text("class A {\n  int abc = 1;\n  { g(); }\n}");
        doc.set_language(std::path::Path::new("A.java"));
        let from = |line, column| at_declared_name(&doc, pos(line, column), (line, line));
        assert_eq!([0, 5, 14].map(|column| from(1, column)), [pos(1, 6); 3]);
        // In the name, and at its end.
        assert_eq!([7, 9].map(|column| from(1, column)), [7, 9].map(|column| pos(1, column)));
        assert_eq!([from(2, 3), from(3, 1), from(0, 9)], [pos(2, 3), pos(3, 1), pos(0, 9)]);
    }

    #[test]
    fn delete_keeps_visual_column_and_excludes_next_line() {
        let doc = Document::from_text("\tx\r\nxyz\r\nabcdef");
        let cut = delete(&doc, lines((pos(0, 1), pos(2, 0))), doc.visual_column(0, 1));
        assert_eq!(result(doc.clone(), cut), ("abcdef".into(), pos(0, 4), None));
        let cut = delete(&doc, (2, 2), 5);
        assert_eq!(result(doc, cut), ("\tx\r\nxyz".into(), pos(1, 3), None));
    }

    #[test]
    fn sort_follows_duplicate_lines_and_keeps_final_break() {
        let doc = Document::from_text("b\na\nb\na\n");
        let sort = permute(&doc, pos(3, 1), None, "EditorSortLines").unwrap();
        assert_eq!(result(doc, sort), ("a\na\nb\nb\n".into(), pos(1, 1), None));
    }

    #[test]
    fn sort_uses_java_string_order() {
        let doc = Document::from_text("Ａ\n😀");
        let sort = permute(&doc, pos(0, 0), None, "EditorSortLines").unwrap();
        assert_eq!(result(doc, sort), ("😀\nＡ".into(), pos(1, 0), None));
    }

    #[test]
    fn reverse_reselects_whole_lines_only() {
        let doc = Document::from_text("abc\r\nb\r\nc");
        assert!(permutation_range(&doc, Some((pos(0, 0), pos(1, 0)))).is_none());
        let reverse = permute(&doc, pos(2, 0), Some((pos(0, 2), pos(2, 0))), "EditorReverseLines").unwrap();
        assert_eq!(result(doc, reverse), ("b\r\nabc\r\nc".into(), pos(2, 0), Some(pos(0, 0))));
    }

    #[test]
    fn escapes_keep_their_case() {
        let mut doc = Document::from_text("let a = \"b\\nc\";");
        assert_eq!(in_case(&doc, &(8..14), false), "\"B\\NC\"");
        doc.set_language(std::path::Path::new("a.rs"));
        doc.parse(None);
        assert_eq!(in_case(&doc, &(8..14), false), "\"B\\nC\"");
    }
}
