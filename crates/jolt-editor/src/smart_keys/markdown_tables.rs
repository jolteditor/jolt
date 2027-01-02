// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/tables/TableBuildingUtils.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/tables/TableUtils.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/tables/handlers/MarkdownTableShiftEnterHandler.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/tables/handlers/MarkdownTableTabHandler.kt

//! Going through and adding to Markdown's tables with keys.

use std::ops::Range;

use super::Edit;
use super::markdown::{Row, prefix};
use crate::Document;
use crate::markdown_blocks::{Blocks, Leaf};

/// How far a table's lines are looked for.
const REACH: usize = 5_000;

struct Table {
    header: usize,
    /// The last row's line.
    last: usize,
}

/// The cells of a row, from bar to bar, in characters from the line's start.
fn cells(text: &[char], content: usize) -> Vec<Range<usize>> {
    let content = content + text[content..].iter().take_while(|c| c.is_whitespace()).count();
    let is_bar = |at: &usize| text[*at] == '|' && (*at == 0 || text[*at - 1] != '\\');
    let mut cells = Vec::new();
    let mut start = if text.get(content) == Some(&'|') { content + 1 } else { content };
    for bar in (start..text.len()).filter(is_bar) {
        cells.push(start..bar);
        start = bar + 1;
    }
    if text[start.min(text.len())..].iter().any(|c| !c.is_whitespace()) {
        cells.push(start..text.len());
    }
    cells
}

/// `|---|:-:|`
fn is_separator(text: &[char], content: usize) -> bool {
    let cells = cells(text, content);
    let is_line = |cell: &Range<usize>| {
        let cell: String = text[cell.clone()].iter().collect();
        let line = cell.trim();
        let line = line.strip_prefix(':').unwrap_or(line);
        let line = line.strip_suffix(':').unwrap_or(line);
        !line.is_empty() && line.chars().all(|c| c == '-')
    };
    text.contains(&'|') && !cells.is_empty() && cells.iter().all(is_line)
}

fn cells_of(document: &Document, blocks: &Blocks, line: usize) -> Vec<Range<usize>> {
    let text = Row::of(document, line).text;
    let content = blocks.line(line).map_or(0, |line| line.content);
    cells(&text, content.min(text.len()))
}

/// The table that a line is in.
fn table_at(document: &Document, blocks: &Blocks, line: usize) -> Option<Table> {
    let own = blocks.line(line)?;
    let is_row = |number: &usize| blocks.line(*number).is_some_and(|line| line.leaf == Leaf::Text && line.item == own.item);
    let first = (line.saturating_sub(REACH)..=line).rev().take_while(is_row).last()?;
    let last = (line..document.line_count().min(line + REACH)).take_while(is_row).last()?;
    let is_line = |number: &usize| {
        let text = Row::of(document, *number).text;
        is_separator(&text, blocks.line(*number).map_or(0, |line| line.content).min(text.len()))
    };
    let separator = (first + 1..=last).find(is_line)?;
    let header = separator - 1;
    let fits = cells_of(document, blocks, header).len() == cells_of(document, blocks, separator).len();
    (fits && line >= header).then_some(Table { header, last })
}

/// The row and number of the cell at an offset, between two bars (`isProbablyInsideTableCell`, `findCell`).
fn cell_at(document: &Document, blocks: &Blocks, offset: usize) -> Option<(Table, usize, usize)> {
    let row = Row::at(document, offset);
    let column = offset - row.start;
    if !row.text[..column].contains(&'|') || !row.text[column..].contains(&'|') {
        return None;
    }
    let table = table_at(document, blocks, row.number).filter(|table| row.number != table.header + 1)?;
    let cell = cells_of(document, blocks, row.number).iter().position(|cell| cell.start <= column && column <= cell.end)?;
    Some((table, row.number, cell))
}

pub(super) fn is_in_cell(document: &Document, blocks: &Blocks, offset: usize) -> bool {
    cell_at(document, blocks, offset).is_some()
}

/// Where Tab or ⇧Tab goes from a cell: the text of the next one, or the table's end.
pub(crate) fn next_cell(document: &Document, offset: usize, back: bool) -> Option<usize> {
    let line = document.position_of(offset).0;
    let blocks = Blocks::around(document.rope(), line..line + 1);
    let (table, line, cell) = cell_at(document, &blocks, offset)?;
    let of = |line: usize| {
        let row = Row::of(document, line);
        (cells_of(document, &blocks, line), row)
    };
    let (cells, row) = of(line);
    let text_of = |row: &Row, cell: &Range<usize>| {
        let is_text = |c: &char| *c != ' ';
        let text = &row.text[cell.clone()];
        // `firstNonWhitespaceOffset` and `lastNonWhitespaceOffset`
        let at = if back { text.iter().rposition(is_text).unwrap_or(0) + 1 } else { text.iter().position(is_text).unwrap_or(0) };
        row.start + cell.start + at.min(text.len())
    };
    let next = if back { cell.checked_sub(1) } else { Some(cell + 1) };
    if let Some(next) = next.and_then(|next| cells.get(next)) {
        return Some(text_of(&row, next));
    }
    let next = if back { line.checked_sub(1).filter(|_| line > table.header) } else { Some(line + 1).filter(|_| line < table.last) };
    // Past the line below the titles.
    let next = next.map(|next| if next == table.header + 1 { if back { next - 1 } else { next + 1 } } else { next });
    match next.filter(|next| *next <= table.last) {
        Some(next) => {
            let (cells, row) = of(next);
            let cell = if back { cells.last() } else { cells.first() };
            Some(text_of(&row, cell?))
        }
        None if back => None,
        None => Some(row.start + row.text.iter().rposition(|c| !c.is_whitespace())? + 1),
    }
}

/// `MarkdownTableShiftEnterHandler`: an empty row with the titles' widths.
pub(super) fn row_below(document: &Document, blocks: &Blocks, line: usize) -> Option<Edit> {
    let table = table_at(document, blocks, line).filter(|table| line > table.header)?;
    let cells = cells_of(document, blocks, table.header);
    let own = Row::of(document, line);
    let line = blocks.line(line)?;
    let blanks: String = own.text[line.content.min(own.text.len())..].iter().take_while(|c| matches!(c, ' ' | '\t')).collect();
    let indent = prefix(&line.containers) + &blanks;
    let row: String = cells.iter().map(|cell| format!("|{}", " ".repeat(cell.len()))).collect();
    let is_wide = cells.first().is_some_and(|cell| !cell.is_empty());
    let place = 1 + indent.chars().count() + 1 + usize::from(is_wide);
    Some(Edit::new(own.end()..own.end(), format!("\n{indent}{row}|"), place))
}

#[cfg(test)]
mod tests {
    use super::super::Code;
    use super::*;
    use crate::SmartKeysSettings;

    /// `¦` is the caret.
    fn after(text: &str, key: impl Fn(&Document, usize) -> Option<Edit>) -> String {
        let caret = text.chars().position(|c| c == '¦').unwrap();
        let mut document = Document::from_text(&text.replace('¦', ""));
        document.set_language(jolt_util::machine_path::MachinePath::new("a.md"));
        document.parse(None);
        let Some(edit) = key(&document, caret) else { return "-".into() };
        document.replace(edit.range.start, edit.range.end, &edit.text);
        let at = edit.range.start + edit.caret;
        document.replace(at, at, "¦");
        document.text(0, document.len_chars())
    }

    const HEAD: &str = "| a | b |\n|---|---|\n";

    #[test]
    fn enter_breaks_the_line_in_a_cell() {
        let enter = |text: &str| {
            after(text, |document, caret| Some(Code::new(document, caret..caret, SmartKeysSettings::default()).enter(caret..caret)))
        };
        assert_eq!(enter(&format!("{HEAD}| c¦ | d |\n")), format!("{HEAD}| c<br/>¦ | d |\n"));
        assert_eq!(enter(&format!("{HEAD}| c | d |¦\n")), format!("{HEAD}| c | d |\n¦\n"));
        assert_eq!(enter("| a | b |\n|--¦-|---|\n"), "| a | b |\n|--\n¦-|---|\n");
        assert_eq!(enter("text | b¦ | c\n"), "text | b\n¦| c\n");
        assert_eq!(enter("- x\n  | a¦ | b |\n  |---|---|\n"), "- x\n  | a<br/>¦ | b |\n  |---|---|\n");
    }

    #[test]
    fn a_row_goes_below() {
        let below = |text: &str| {
            after(text, |document, caret| {
                let end = Row::at(document, caret).end();
                Some(Code::new(document, end..end, SmartKeysSettings::default()).start_new_line(end))
            })
        };
        assert_eq!(below(&format!("{HEAD}| c¦ | d |\n| e | f |\n")), format!("{HEAD}| c | d |\n| ¦  |   |\n| e | f |\n"));
        assert_eq!(below("  | aaaa | b |\n  |---|:-:|¦\n"), "  | aaaa | b |\n  |---|:-:|\n  | ¦     |   |\n");
        assert_eq!(
            below("- x\n\n  | a | b |\n  |---|---|\n  | c¦ | d |\n"),
            "- x\n\n  | a | b |\n  |---|---|\n  | c | d |\n  | ¦  |   |\n"
        );
        assert_eq!(below("| a¦ | b |\n|---|---|\n"), "| a | b |\n¦\n|---|---|\n");
    }

    #[test]
    fn tab_goes_through_the_cells() {
        let tab = |text: &str, back| {
            after(text, |document, caret| next_cell(document, caret, back).map(|at| Edit::new(at..at, String::new(), 0)))
        };
        assert_eq!(tab(&format!("{HEAD}| c¦ | d |\n"), false), format!("{HEAD}| c | ¦d |\n"));
        assert_eq!(tab("| a | b¦ |\n|---|---|\n| c | d |\n", false), format!("{HEAD}| ¦c | d |\n"));
        assert_eq!(tab(&format!("{HEAD}| c | d¦ |\n"), false), format!("{HEAD}| c | d |¦\n"));
        assert_eq!(tab(&format!("{HEAD}|¦ c |  |\n"), false), format!("{HEAD}| c |¦  |\n"));
        assert_eq!(tab(&format!("{HEAD}| c | d¦ |\n"), true), format!("{HEAD}| c¦ | d |\n"));
        assert_eq!(tab(&format!("{HEAD}| ¦c | d |\n"), true), "| a | b¦ |\n|---|---|\n| c | d |\n");
        assert_eq!(tab(&format!("{HEAD}|  | d¦ |\n"), true), format!("{HEAD}| ¦ | d |\n"));
        assert_eq!(tab("| a¦ | b |\n|---|---|\n", true), "-");
        assert_eq!(tab("| a | b |\n|--¦-|---|\n", false), "-");
        assert_eq!(tab("text | b¦ | c\n", false), "-");
    }
}
