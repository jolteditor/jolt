// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CutLineActionHandler.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/CutLineEndAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/TransposeAction.kt
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ForwardParagraphAction.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/BackwardParagraphAction.java
// - platform/analysis-impl/src/com/intellij/openapi/editor/ConvertIndentsUtil.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/fillParagraph/ParagraphFillHandler.java
// - platform/platform-impl/src/com/intellij/formatting/LineWrappingUtil.java
// - platform/code-style-api/src/com/intellij/openapi/editor/GenericLineWrapPositionStrategy.java
// - platform/code-style-api/src/com/intellij/openapi/editor/DefaultLineWrapPositionStrategy.java

//! What the less common text actions change, and where they go.

use std::ops::Range;

use crate::Document;
use crate::line_actions::{advance, blanks};

fn line_start(doc: &Document, line: usize) -> usize {
    doc.char_index(line, 0)
}

fn line_end(doc: &Document, line: usize) -> usize {
    doc.char_index(line, doc.line_len(line))
}

/// The line's text and its break are only white space (`DocumentUtil.isLineEmpty`).
fn is_empty(doc: &Document, line: usize) -> bool {
    doc.line(line).trim().is_empty()
}

/// The character before, a line break being one.
fn previous(doc: &Document, offset: usize) -> Option<usize> {
    let (line, column) = doc.position_of(offset);
    if column > 0 { Some(offset - 1) } else { Some(line_end(doc, line.checked_sub(1)?)) }
}

/// What goes with Delete to Line Start (`back`) or End, or with Cut to Line End, for a caret.
pub(crate) fn to_line_edge(doc: &Document, caret: usize, back: bool) -> Range<usize> {
    let (line, column) = doc.position_of(caret);
    if back {
        return if column == 0 { previous(doc, caret).unwrap_or(0) } else { line_start(doc, line) }..caret;
    }
    let end = line_end(doc, line);
    // The line break goes too when there is only white space before it.
    let blank = doc.text(caret.min(end), end).chars().all(|c| matches!(c, ' ' | '\t'));
    caret..if blank && line + 1 < doc.line_count() { line_start(doc, line + 1) } else { end }
}

/// The characters around the caret swapped, or at a line's end the two before it: what replaces what, and the caret in it.
pub(crate) fn transpose(doc: &Document, caret: usize) -> Option<(Range<usize>, String, usize)> {
    let before = previous(doc, caret)?;
    let (line, column) = doc.position_of(caret);
    let (range, middle) = if column < doc.line_len(line) { (before..caret + 1, caret) } else { (previous(doc, before)?..caret, before) };
    let text = doc.text(middle, range.end) + &doc.text(range.start, middle);
    let length = text.chars().count();
    Some((range, text, length))
}

/// Where the paragraph after the caret's line ends.
pub(crate) fn next_paragraph(doc: &Document, line: usize) -> usize {
    let count = doc.line_count();
    let line = if is_empty(doc, line) { (line + 1..count).find(|line| !is_empty(doc, *line)).unwrap_or(count) } else { line };
    (line + 1..count).find(|line| is_empty(doc, *line)).map_or(doc.len_chars(), |line| line_start(doc, line))
}

/// Where the paragraph before the caret starts, or the blank line above it when that has no white space.
pub(crate) fn previous_paragraph(doc: &Document, line: usize, column: usize) -> usize {
    let line = if is_empty(doc, line) || column == 0 { (0..line).rev().find(|line| !is_empty(doc, *line)).unwrap_or(0) } else { line };
    match (0..line).rev().find(|line| is_empty(doc, *line)) {
        Some(line) if doc.line_len(line) == 0 => line_start(doc, line),
        Some(line) => line_start(doc, line + 1),
        None => 0,
    }
}

/// The indentations of a range's lines that change to tabs or to spaces.
pub(crate) fn convert_indents(doc: &Document, range: Range<usize>, tabs: bool) -> Vec<(Range<usize>, String)> {
    let (first, last) = (doc.position_of(range.start).0, doc.position_of(range.end).0);
    let mut edits = Vec::new();
    for line in first..=last {
        let start = line_start(doc, line);
        let old: String = doc.line(line).chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        // From where the selection starts, as in IntelliJ.
        let width = old.chars().skip(range.start.saturating_sub(start)).fold(0, |width, c| advance(width, c, doc.tab_size()));
        let new = blanks(width, tabs, doc.tab_size());
        if width > 0 && old != new {
            edits.push((start..start + old.chars().count(), new));
        }
    }
    edits
}

/// `FormatConstants.getReservedLineWrapWidthInColumns` is 0 for plain text.
fn preferred_wrap(line: &[char], margin: usize, tab: usize) -> Option<usize> {
    if !line.contains(&'\t') {
        return (line.len() > margin).then_some(margin);
    }
    let mut width = 0;
    for (index, c) in line.iter().enumerate() {
        width = advance(width, *c, tab);
        if width >= margin {
            return index.checked_sub(1);
        }
    }
    None
}

/// `calculateWrapPosition` with the default rules: the place to wrap a line at up to `preferred`.
pub(crate) fn wrap_position(line: &[char], preferred: usize) -> Option<usize> {
    const WEIGHT: usize = 10;
    const NON_ID_WEIGHT: usize = (WEIGHT - 1) / 2;
    let is_id = |c: char| c == '_' || c == '$' || c.is_ascii_alphanumeric();
    // Whether to wrap before the symbol, and after.
    let rule = |c: char| match c {
        ' ' | '\t' => Some((true, true)),
        ',' | ';' | ')' => Some((false, true)),
        '(' | '.' => Some((true, false)),
        _ => None,
    };
    let preferred = preferred.min(line.len().checked_sub(1)?);
    let mut weights = std::collections::BTreeMap::new();
    for index in (1..=preferred).rev() {
        let c = line[index];
        if let Some((before, after)) = rule(c) {
            if after {
                let mut target = index + 1;
                while c != ' ' && target < preferred && line[target] == ' ' {
                    target += 1;
                }
                if target <= preferred {
                    weights.insert(target, WEIGHT);
                }
            }
            if before {
                weights.insert(index, WEIGHT);
            }
        } else if !is_id(c) && index > 1 && is_id(line[index - 1]) {
            weights.insert(index, NON_ID_WEIGHT);
        }
    }
    // `chooseOffset`: an earlier place only if it is that much better.
    weights
        .into_iter()
        .rev()
        .reduce(|best, next| if next.1 > best.1 && next.1 * next.0 > best.1 * best.0 { next } else { best })
        .map(|(at, _)| at)
}

/// `doWrapLongLinesIfNecessary`: wraps a line's text, each new line with its indentation; and where the last one starts.
fn wrap_line(text: &str, margin: usize, tab: usize) -> (String, Option<usize>) {
    let mut rest: Vec<char> = text.chars().collect();
    let indent: Vec<char> = rest.iter().copied().take_while(|c| matches!(c, ' ' | '\t')).collect();
    let (mut out, mut last) = (String::new(), None);
    while let Some(at) = preferred_wrap(&rest, margin, tab).and_then(|preferred| wrap_position(&rest, preferred)) {
        // Not after only white space, nor where the new line would be no shorter.
        if at >= rest.len() || rest[..at].iter().all(|c| matches!(c, ' ' | '\t')) || indent.len() >= at {
            break;
        }
        out.extend(&rest[..at]);
        out.push('\n');
        // Enter goes past the blanks that follow.
        let blanks = rest[at..].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        last = Some(out.chars().count() + indent.len() + blanks);
        rest = indent.iter().chain(&rest[at..]).copied().collect();
    }
    out.extend(rest);
    (out, last)
}

/// Where to break a line that typing made longer than `margin`: a column in it, or none if that isn't of use
/// (`AutoHardWrapHandler.wrapLineIfNecessary`).
pub(crate) fn wrap_typed(doc: &Document, line: usize, margin: usize) -> Option<usize> {
    let text: Vec<char> = doc.line(line).chars().take(doc.line_len(line)).collect();
    let preferred = crate::column::position(doc, line, margin).column;
    // A place past the preferred one is of no use, so none is looked for there.
    let at = wrap_position(&text, preferred)?;
    let is_blank = text[..at.min(text.len())].iter().all(|c| matches!(c, ' ' | '\t'));
    (at > 0 && at <= preferred && !is_blank).then_some(at)
}

/// `lines` broken where they are longer than `margin`: what replaces what, and where the caret is in that.
pub(crate) fn wrap_lines(doc: &Document, lines: Range<usize>, margin: usize) -> Option<(Range<usize>, String, usize)> {
    let lines = lines.start..lines.end.min(doc.line_count());
    let range = line_start(doc, lines.start)..line_end(doc, lines.clone().last()?);
    let (mut text, mut caret) = (String::new(), None);
    for line in lines.clone() {
        if line > lines.start {
            text.push('\n');
        }
        let before = text.chars().count();
        let (wrapped, last) = wrap_line(&doc.text(line_start(doc, line), line_end(doc, line)), margin, doc.tab_size());
        caret = last.map(|at| before + at).or(caret);
        text.push_str(&wrapped);
    }
    Some((range, text, caret?))
}

/// Fill Paragraph in plain text: the lines around the caret up to blank ones become one, wrapped at the right margin.
/// What replaces what, and where in it the last wrapped line starts.
pub(crate) fn fill_paragraph(doc: &Document, caret: usize, margin: usize) -> Option<(Range<usize>, String, Option<usize>)> {
    let last = doc.line_count() - 1;
    let own = doc.position_of(caret).0;
    let mut first_line = own;
    while first_line != 0 {
        if is_empty(doc, first_line) {
            first_line += 1;
            break;
        }
        first_line -= 1;
    }
    let mut last_line = own;
    while last_line != last {
        if is_empty(doc, last_line) {
            last_line = last_line.checked_sub(1)?;
            break;
        }
        last_line += 1;
    }
    if first_line > last_line {
        return None;
    }
    let start = line_start(doc, first_line) + doc.line(first_line).chars().position(|c| !c.is_whitespace())?;
    let end = line_end(doc, last_line);
    let lines: Vec<_> = (first_line..=last_line).map(|line| doc.line(line).trim().to_owned()).filter(|line| !line.is_empty()).collect();
    // The line's indentation, which stays, counts for the margin.
    let indent = doc.text(line_start(doc, first_line), start);
    let (text, wrapped) = wrap_line(&(indent.clone() + &lines.join(" ")), margin, doc.tab_size());
    let skipped = indent.chars().count();
    Some((start..end, text.chars().skip(skipped).collect(), wrapped.map(|at| at - skipped)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_to_the_edges_of_a_line() {
        let doc = Document::from_text("ab c\r\n  \r\nd");
        assert_eq!(to_line_edge(&doc, 2, false), 2..4);
        assert_eq!(to_line_edge(&doc, 4, false), 4..6);
        assert_eq!(to_line_edge(&doc, 6, false), 6..10);
        assert_eq!(to_line_edge(&doc, 11, false), 11..11);
        assert_eq!(to_line_edge(&doc, 2, true), 0..2);
        assert_eq!(to_line_edge(&doc, 6, true), 4..6);
        assert_eq!(to_line_edge(&doc, 0, true), 0..0);
    }

    #[test]
    fn transposes_around_the_caret_and_before_a_line_end() {
        let doc = Document::from_text("abc\r\nd");
        assert_eq!(transpose(&doc, 1), Some((0..2, "ba".into(), 2)));
        assert_eq!(transpose(&doc, 3), Some((1..3, "cb".into(), 2)));
        assert_eq!(transpose(&doc, 0), None);
        assert_eq!(transpose(&doc, 5), Some((3..6, "d\r\n".into(), 3)));
    }

    #[test]
    fn paragraphs_end_at_blank_lines() {
        let doc = Document::from_text("a\nb\n\nc\n  \nd\n");
        assert_eq!(next_paragraph(&doc, 0), 4);
        assert_eq!(next_paragraph(&doc, 2), 7);
        assert_eq!(next_paragraph(&doc, 5), 12);
        assert_eq!(previous_paragraph(&doc, 1, 1), 0);
        assert_eq!(previous_paragraph(&doc, 3, 1), 4);
        assert_eq!(previous_paragraph(&doc, 5, 1), 10);
    }

    #[test]
    fn converts_indentation_only() {
        let doc = Document::from_text("\ta\tb\n    c\n  \td\ne");
        let to = |tabs| convert_indents(&doc, 0..doc.len_chars(), tabs);
        assert_eq!(to(false), [(0..1, "    ".into()), (11..14, "    ".into())]);
        assert_eq!(to(true), [(5..9, "\t".into()), (11..14, "\t".into())]);
    }

    #[test]
    fn fills_a_paragraph() {
        let fill = |text: &str, caret| fill_paragraph(&Document::from_text(text), caret, 10);
        assert_eq!(fill("aaa\n bbb \nccc\n\nddd", 5), Some((0..13, "aaa bbb \nccc".into(), Some(9))));
        assert_eq!(fill("x\n\n  aaa\nbbb ccc\n", 5), Some((5..17, "aaa bbb \n  ccc".into(), Some(11))));
        assert_eq!(fill("a\n\nb", 2), None);
        assert_eq!(fill("aaaaaaaaaaaaaaaa", 2), Some((0..16, "aaaaaaaaaaaaaaaa".into(), None)));
    }
}
