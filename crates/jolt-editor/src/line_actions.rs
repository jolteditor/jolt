// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DuplicateAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/DeleteLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/AbstractPermuteLinesHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SortLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ReverseLinesAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ToggleCaseAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/MoveLineHandler.java
// - platform/lang-api/src/com/intellij/codeInsight/editorActions/moveUpDown/LineMover.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/IndentSelectionAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/UnindentSelectionAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/SplitLineAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/JoinLinesAction.java

//! Single-caret editing commands. Each returns one replacement and the selection after it,
//! so undo and redo can use the same history as typing.

use std::ops::Range;

use crate::{Document, Position};

pub(crate) struct Replacement {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub caret: Position,
    pub anchor: Option<Position>,
}

type Selection = Option<(Position, Position)>;

fn offset(doc: &Document, p: Position) -> usize {
    doc.char_index(p.line, p.column)
}

fn line_end(doc: &Document, line: usize) -> usize {
    doc.char_index(line, doc.line_len(line))
}

// Jolt keeps the file's actual line breaks in the rope. IntelliJ has already normalized
// them to LF by the time the handlers run.
fn separator(doc: &Document, line: usize) -> String {
    doc.text(line_end(doc, line), doc.char_index(line + 1, 0))
}

pub(crate) fn duplicate(doc: &Document, caret: Position, selection: Selection) -> Replacement {
    if let Some((a, b)) = selection {
        let end = offset(doc, b);
        let column = if a.line == b.line { b.column + (b.column - a.column) } else { b.column };
        return Replacement {
            start: end,
            end,
            text: doc.text(offset(doc, a), end),
            caret: Position { line: b.line + (b.line - a.line), column },
            anchor: Some(b),
        };
    }
    let line = caret.line;
    let (end, text) = if line + 1 < doc.line_count() {
        let end = doc.char_index(line + 1, 0);
        (end, doc.text(doc.char_index(line, 0), end))
    } else {
        let mut text = if line == 0 { "\n".to_owned() } else { separator(doc, line - 1) };
        text.push_str(&doc.line(line));
        (doc.len_chars(), text)
    };
    Replacement { start: end, end, text, caret: Position { line: line + 1, ..caret }, anchor: None }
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

/// An indentation of `width` columns.
pub(crate) fn blanks(width: usize, tabs: bool) -> String {
    let tab = crate::editor::TAB_SIZE;
    if tabs { "\t".repeat(width / tab) + &" ".repeat(width % tab) } else { " ".repeat(width) }
}

/// Moves the lines of the carets and selections by a level (`IndentSelectionAction.doIndent`,
/// `UnindentSelectionAction`): what replaces what, and the selections after it.
#[allow(clippy::type_complexity)]
pub(crate) fn indent(doc: &Document, spans: &[(Position, Position)], back: bool) -> (Range<usize>, String, Vec<(Position, Position)>) {
    let (level, tabs) = doc.indent_style();
    let own: Vec<_> = spans.iter().map(|&(a, b)| lines((a.min(b), a.max(b)))).collect();
    let mut after = spans.to_vec();
    let mut edits = Vec::new();
    let mut done = std::collections::BTreeSet::new();
    for line in own.iter().flat_map(|&(first, last)| first..=last) {
        if !done.insert(line) {
            continue;
        }
        let text = doc.line(line);
        let mut end = text.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
        let caret = spans.iter().map(|span| span.1).find(|caret| caret.line == line);
        // On a blank line only what is before the caret counts.
        if let Some(caret) = caret.filter(|caret| end == doc.line_len(line) && caret.column < end) {
            end = caret.column;
        }
        let width = visual_column(&doc.line_slice(line, 0, end));
        let new = blanks(if back { width.saturating_sub(level) } else { width + level }, tabs);
        let length = new.chars().count();
        for (index, span) in after.iter_mut().enumerate() {
            let (start, stop) = (span.0.min(span.1), span.0.max(span.1));
            // Whole lines stay selected from the first one's start.
            let whole = start != stop && start.column == 0 && (stop.column == 0 || offset(doc, stop) == doc.len_chars());
            let first = own[index].0 == line;
            for at in [&mut span.0, &mut span.1].into_iter().filter(|at| at.line == line) {
                if !(whole && first && at.column == 0) {
                    at.column = if at.column >= end { at.column - end + length } else { at.column.min(length) };
                }
            }
        }
        let start = doc.char_index(line, 0);
        edits.push((start..start + end, new));
    }
    edits.sort_by_key(|(range, _)| range.start);
    let (range, text) = merged(doc, &edits).unwrap_or_default();
    (range, text, after)
}

/// The line starting exactly at the end of a selection is outside it.
fn lines((a, b): (Position, Position)) -> (usize, usize) {
    (a.line, b.line - usize::from(b.column == 0 && b.line > a.line))
}

pub(crate) fn delete(doc: &Document, caret: Position, selection: Selection) -> Replacement {
    let (first, last) = lines(selection.unwrap_or((caret, caret)));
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
        let visual = visual_column(&doc.line_slice(caret.line, 0, caret.column));
        let mut x = 0;
        doc.line_slice(target, 0, visual)
            .chars()
            .take_while(|&ch| {
                x = advance(x, ch);
                x <= visual
            })
            .count()
    };
    Replacement { start, end, text: String::new(), caret: Position { line, column }, anchor: None }
}

pub(crate) fn advance(column: usize, ch: char) -> usize {
    let tab = crate::editor::TAB_SIZE;
    column + if ch == '\t' { tab - column % tab } else { 1 }
}

pub(crate) fn visual_column(text: &str) -> usize {
    text.chars().fold(0, advance)
}

pub(crate) fn permutation_range(doc: &Document, selection: Selection) -> Option<(usize, usize)> {
    let (start, end) = lines(selection.unwrap_or_else(|| {
        let line = doc.line_count() - 1;
        (Position::default(), Position { line, column: doc.line_len(line) })
    }));
    (start < end).then_some((start, end))
}

pub(crate) fn permute(doc: &Document, caret: Position, selection: Selection, sort: bool) -> Option<Replacement> {
    let (first, last) = permutation_range(doc, selection)?;
    // Retain line identity, even among equal strings (AbstractPermuteLinesHandler).
    let mut rows: Vec<_> = (first..=last).map(|i| (i, doc.line(i))).collect();
    if sort {
        // Java's String.compareTo orders UTF-16 code units.
        rows.sort_by(|a, b| a.1.encode_utf16().cmp(b.1.encode_utf16()));
    } else {
        rows.reverse();
    }
    let mut text = String::new();
    let mut target = caret;
    for (i, (original, row)) in rows.iter().enumerate() {
        if i > 0 {
            text.push_str(&separator(doc, first + i - 1));
        }
        if *original == caret.line {
            target.line = first + i;
        }
        text.push_str(row);
    }
    let anchor = selection.map(|_| {
        target = if last + 1 < doc.line_count() {
            Position { line: last + 1, column: 0 }
        } else {
            Position { line: last, column: rows[last - first].1.chars().count() }
        };
        Position { line: first, column: 0 }
    });
    Some(Replacement { start: doc.char_index(first, 0), end: line_end(doc, last), text, caret: target, anchor })
}

pub(crate) fn toggle_case(doc: &Document, caret: Position, (a, b): (Position, Position)) -> Replacement {
    let (start, end) = (offset(doc, a), offset(doc, b));
    let original = doc.text(start, end);
    let lower = original.to_lowercase();
    let text = if lower == original { original.to_uppercase() } else { lower };
    let last = text.rsplit(['\n', '\r']).next().unwrap_or_default();
    let b = Position { line: b.line, column: last.chars().count() + if a.line == b.line { a.column } else { 0 } };
    let (anchor, caret) = if caret == a { (b, a) } else { (a, b) };
    Replacement { start, end, text, caret, anchor: Some(anchor) }
}

pub(crate) fn transform(doc: &Document, caret: Position, selection: Selection, id: &str) -> Option<Replacement> {
    let (mut first, mut last) = lines(selection.unwrap_or((caret, caret)));
    let mut after = caret;
    let mut anchor = selection.map(|(a, b)| if caret == a { b } else { a });
    if id == "EditorSplitLine" {
        let before = doc.line_slice(caret.line, 0, caret.column);
        let white = before.trim().is_empty();
        let start = if white { doc.char_index(caret.line, 0) } else { offset(doc, caret) };
        let indent: String = before.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        let sep = if doc.line_count() > 1 { separator(doc, caret.line.min(doc.line_count() - 2)) } else { "\n".into() };
        let text = if white { format!("{indent}{sep}") } else { format!("{sep}{indent}") };
        return Some(Replacement { start, end: start, text, caret, anchor: None });
    }
    if id == "EditorJoinLines" {
        if selection.is_none() {
            last = (first + 1).min(doc.line_count() - 1)
        }
        if last == first {
            return None;
        }
        let mut text = doc.line(first);
        let join = text.trim_end_matches([' ', '\t']).chars().count() + 1;
        for i in first + 1..=last {
            text.truncate(text.trim_end_matches([' ', '\t']).len());
            text.push(' ');
            text.push_str(doc.line(i).trim_start_matches([' ', '\t']));
        }
        let column = if selection.is_some() { text.chars().count() } else { join };
        return Some(Replacement {
            start: doc.char_index(first, 0),
            end: line_end(doc, last),
            text,
            caret: Position { line: first, column },
            anchor: None,
        });
    }
    let moving = matches!(id, "MoveLineUp" | "MoveLineDown");
    let down = id == "MoveLineDown";
    if moving {
        if down {
            if last + 1 >= doc.line_count() {
                return None;
            }
            last += 1;
        } else {
            first = first.checked_sub(1)?;
        }
        for p in std::iter::once(&mut after).chain(anchor.iter_mut()) {
            if down && p.line + 1 == doc.line_count() {
                p.column = doc.line(last - 1).chars().count();
            } else {
                p.line = if down { p.line + 1 } else { p.line - 1 };
            }
        }
    }
    if !moving {
        return None;
    }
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
    Some(Replacement { start: doc.char_index(first, 0), end: line_end(doc, last), text, caret: after, anchor })
}

#[test]
fn transformations_keep_boundaries() {
    let doc = Document::from_text("a\r\n  b\r\nc");
    let p = Position { line: 1, column: 2 };
    for (id, expected) in [
        ("MoveLineUp", "  b\r\na\r\nc"),
        ("MoveLineDown", "a\r\nc\r\n  b"),
        ("EditorSplitLine", "a\r\n  \r\n  b\r\nc"),
        ("EditorJoinLines", "a\r\n  b c"),
    ] {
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
        (doc.contents(), change.caret, change.anchor)
    }

    #[test]
    fn lines_are_indented_in_the_texts_own_style() {
        let indented = |text: &str, spans: &[(Position, Position)], back| {
            let mut doc = Document::from_text(text);
            let (range, new, after) = indent(&doc, spans, back);
            doc.replace(range.start, range.end, &new);
            (doc.contents(), after)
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
        let copy = duplicate(&doc, pos(0, 1), Some((pos(0, 1), pos(1, 2))));
        assert_eq!(result(doc.clone(), copy), ("αbc\r\ndebc\r\ndef".into(), pos(2, 2), Some(pos(1, 2))));
        let copy = duplicate(&doc, pos(1, 2), None);
        assert_eq!(result(doc, copy), ("αbc\r\ndef\r\ndef".into(), pos(2, 2), None));
        let doc = Document::from_text("");
        let copy = duplicate(&doc, pos(0, 0), None);
        assert_eq!(result(doc, copy), ("\n".into(), pos(1, 0), None));
    }

    #[test]
    fn delete_keeps_visual_column_and_excludes_next_line() {
        let doc = Document::from_text("\tx\r\nxyz\r\nabcdef");
        let cut = delete(&doc, pos(0, 1), Some((pos(0, 1), pos(2, 0))));
        assert_eq!(result(doc.clone(), cut), ("abcdef".into(), pos(0, 4), None));
        let cut = delete(&doc, pos(2, 5), None);
        assert_eq!(result(doc, cut), ("\tx\r\nxyz".into(), pos(1, 3), None));
    }

    #[test]
    fn sort_follows_duplicate_lines_and_keeps_final_break() {
        let doc = Document::from_text("b\na\nb\na\n");
        let sort = permute(&doc, pos(3, 1), None, true).unwrap();
        assert_eq!(result(doc, sort), ("a\na\nb\nb\n".into(), pos(1, 1), None));
    }

    #[test]
    fn sort_uses_java_string_order() {
        let doc = Document::from_text("Ａ\n😀");
        let sort = permute(&doc, pos(0, 0), None, true).unwrap();
        assert_eq!(result(doc, sort), ("😀\nＡ".into(), pos(1, 0), None));
    }

    #[test]
    fn reverse_reselects_whole_lines_only() {
        let doc = Document::from_text("abc\r\nb\r\nc");
        assert!(permutation_range(&doc, Some((pos(0, 0), pos(1, 0)))).is_none());
        let reverse = permute(&doc, pos(2, 0), Some((pos(0, 2), pos(2, 0))), false).unwrap();
        assert_eq!(result(doc, reverse), ("b\r\nabc\r\nc".into(), pos(2, 0), Some(pos(0, 0))));
    }

    #[test]
    fn toggle_case_keeps_a_reversed_selection_as_it_expands() {
        let doc = Document::from_text("aß");
        let change = toggle_case(&doc, pos(0, 1), (pos(0, 1), pos(0, 2)));
        assert_eq!(result(doc, change), ("aSS".into(), pos(0, 1), Some(pos(0, 3))));
    }
}
