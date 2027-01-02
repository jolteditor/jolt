// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/MarkdownEnterHandler.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/ListItemIndentInfo.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/ListItemIndentUnindentHandlerBase.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/ListRenumberUtils.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/ListUtils.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListEnterHandlerDelegate.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListIndentBackspaceHandlerDelegate.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListItemTabHandler.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListItemUnindentHandler.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListMarkerBackspaceHandlerDelegate.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/editor/lists/MarkdownListShiftEnterHandler.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/braces/MarkdownBraceMatcher.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/braces/MarkdownQuoteHandler.java

//! Lists, quotes and code spans while typing Markdown.

use std::collections::BTreeMap;
use std::ops::Range;

use super::{Changed, Code, Edit, closer, is_blank, is_quote};
use crate::Document;
use crate::markdown_blocks::{Blocks, Container, Item, Leaf};
use crate::settings::ListNumbers;

/// The number and offset of an offset's line, and its characters.
pub(super) struct Row {
    pub number: usize,
    pub start: usize,
    pub text: Vec<char>,
}

impl Row {
    pub fn of(document: &Document, number: usize) -> Self {
        let text = document.line(number).chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        Self { number, start: document.char_index(number, 0), text }
    }

    pub fn at(document: &Document, offset: usize) -> Self {
        Self::of(document, document.position_of(offset).0)
    }

    pub fn end(&self) -> usize {
        self.start + self.text.len()
    }

    /// `getLineIndentRange`: how many blanks and signs of quotes it starts with.
    fn indent_length(&self) -> usize {
        self.text.iter().take_while(|c| matches!(c, ' ' | '\t' | '>')).count()
    }

    /// `getLineIndentSpaces`
    fn indent(&self) -> String {
        self.text[..self.indent_length()].iter().map(|c| if *c == '\t' { "    ".to_owned() } else { c.to_string() }).collect()
    }

    /// `getLineIndentInnerSpacesLength`
    fn inner_blanks(&self) -> usize {
        self.indent().chars().rev().take_while(|c| *c == ' ').count()
    }

    fn is_blank(&self) -> bool {
        self.indent_length() == self.text.len()
    }

    /// `changeLineIndent`
    fn changed(&self, from: usize, to: usize) -> Option<(Range<usize>, String)> {
        if self.is_blank() || self.inner_blanks() < from {
            return None;
        }
        let mut indent = self.indent();
        if to > from {
            indent.extend(std::iter::repeat_n(' ', to - from));
        } else {
            indent.truncate(indent.len() - (from - to));
        }
        Some((self.start..self.start + self.indent_length(), indent))
    }
}

/// What the signs of containers look like on the lines below: a quote's again, blanks for an item's.
pub(super) fn prefix(containers: &[Container]) -> String {
    let of = |container: &Container| match container {
        Container::Quote => "> ".to_owned(),
        Container::Item(width) => " ".repeat(*width),
    };
    containers.iter().map(of).collect()
}

fn is_fence(text: &[char]) -> bool {
    text.iter().collect::<String>().trim_start().starts_with("```")
}

/// `getRangeOfThisType`: the same characters around one.
fn run(text: &[char], at: usize) -> Range<usize> {
    let same = |c: &&char| **c == text[at];
    at - text[..at].iter().rev().take_while(same).count()..at + text[at..].iter().take_while(same).count()
}

/// `findUnclosedBacktickLength`
fn open_backticks(text: &[char]) -> Option<usize> {
    let mut open = None;
    let mut at = 0;
    while at < text.len() {
        if text[at] != '`' {
            at += 1;
            continue;
        }
        let length = run(text, at).len();
        open = match open {
            None => Some(length),
            Some(open) if length >= open => None,
            open => open,
        };
        at += length;
    }
    open
}

/// `isClosingQuote`
fn closes(text: &[char], at: usize) -> bool {
    let own = run(text, at);
    let is_backtick = text[at] == '`';
    if is_backtick {
        if let Some(open) = open_backticks(&text[..own.start]) {
            return open <= own.len();
        }
    } else if text[..own.start].last().is_some_and(|c| !c.is_whitespace())
        && let Some(before) = text[..own.start].iter().rposition(|c| *c == text[at])
    {
        return run(text, before).len() <= own.len();
    }
    own.len().is_multiple_of(2) && (!is_backtick || at > (own.start + own.end) / 2)
}

/// `isOpeningQuote`
fn opens(text: &[char], at: usize) -> bool {
    let is_backtick = text[at] == '`';
    if is_backtick && closes(text, at) {
        return false;
    }
    let own = run(text, at);
    let place = at - own.start;
    let can_open = if is_backtick { !own.len().is_multiple_of(2) && place == own.len() / 2 } else { place.is_multiple_of(2) };
    let is_word = |at: Option<usize>| at.and_then(|at| text.get(at)).is_some_and(|c| is_word_part(*c));
    can_open && (own.len() != 1 || !is_word(at.checked_sub(1)) && !is_word(Some(at + 1)))
}

/// `hasNonClosedLiteral`
fn is_unclosed(text: &[char], at: usize) -> bool {
    let own = run(text, at);
    text[own.end..].iter().position(|c| *c == text[at]).is_none_or(|next| run(text, own.end + next).len() < own.len())
}

fn is_word_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `subItemIndent`: where Tab puts an item below another.
fn sub_item_indent(document: &Document, item: &Item) -> usize {
    let (level, _) = document.indent_style();
    Row::of(document, item.first).inner_blanks() + item.marker_width().max(level)
}

/// The lines of the items at a selection with the indentation that Tab or ⇧Tab gives them; none if that isn't for the items.
pub(crate) fn indented_items(document: &Document, selections: &[Range<usize>], back: bool) -> Option<Vec<(Range<usize>, String)>> {
    let mut changes = BTreeMap::new();
    for selection in selections {
        let first = document.position_of(selection.start).0;
        let last = if selection.is_empty() { first } else { document.position_of(selection.end - 1).0 };
        let blocks = Blocks::with_items(document.rope(), first..last + 1);
        // `getFirstLinesOfSelectedItems`
        let mut items = Vec::new();
        let mut line = first;
        while line <= last {
            match blocks.item(line).map(|item| &blocks.items[item]) {
                Some(item) if selection.is_empty() || item.first >= line => {
                    items.push(item);
                    line = item.last + 1;
                }
                _ => line += 1,
            }
        }
        if items.is_empty() && !selection.is_empty() {
            changes.extend(below_item(document, &blocks, first..last + 1, back)?);
            continue;
        }
        // `isCaretInsideNestedContentOfListItem`
        let own = blocks.line(first)?;
        let is_nested = matches!(own.leaf, Leaf::Fence | Leaf::Other) || own.containers.last() == Some(&Container::Quote);
        if items.is_empty() || selection.is_empty() && (is_nested || super::markdown_tables::is_in_cell(document, &blocks, selection.start))
        {
            return None;
        }
        let mut is_done = false;
        for item in items {
            let row = Row::of(document, item.first);
            let indent = row.inner_blanks();
            let (new, lines) = if back {
                let new = match item.parent.map(|parent| &blocks.items[parent]) {
                    None if row.indent_length() == 0 => continue,
                    None => 0,
                    Some(outer) => {
                        let below = sub_item_indent(document, outer);
                        let outer = Row::of(document, outer.first).inner_blanks();
                        if selection.is_empty() && indent > below { below } else { outer.min(indent) }
                    }
                };
                (new, item.first..item.last + 1)
            } else {
                // From before the marker only the item's own line.
                let is_before = selection.is_empty() && selection.start <= row.start + item.sign && item.first == first;
                let last = if is_before {
                    item.first
                } else if selection.is_empty() {
                    item.last
                } else {
                    item.last.min(last)
                };
                (sub_item_indent(document, item), item.first..last + 1)
            };
            is_done = true;
            for line in lines {
                if let Some((range, text)) = Row::of(document, line).changed(indent, new) {
                    changes.entry(range.start).or_insert((range, text));
                }
            }
        }
        if !is_done {
            return None;
        }
    }
    let changes = changes.into_values().filter(|(range, text)| document.text(range.start, range.end) != *text);
    Some(changes.collect())
}

/// `handleLinesBelowListItem`: Tab moves lines below an item to where its text starts, or that of an item around it.
fn below_item(
    document: &Document,
    blocks: &Blocks,
    lines: Range<usize>,
    back: bool,
) -> Option<impl Iterator<Item = (usize, (Range<usize>, String))> + use<>> {
    let above = (0..lines.start).rev().map(|line| Row::of(document, line)).find(|row| !row.is_blank()).filter(|_| !back)?;
    let item = blocks.item(above.number)?;
    let rows: Vec<_> = lines.map(|line| Row::of(document, line)).filter(|row| !row.is_blank()).collect();
    if rows.iter().any(|row| row.indent().trim_end() != above.indent().trim_end()) {
        return None;
    }
    let indent = rows.iter().map(Row::inner_blanks).min()?;
    let column = |item: &Item| Row::of(document, item.first).inner_blanks() + item.marker_width();
    let new = blocks.around_item(item).map(column).filter(|column| *column > indent).min()?;
    let changes: Vec<_> = rows.iter().filter_map(|row| row.changed(indent, new)).collect();
    Some(changes.into_iter().map(|change| (change.0.start, change)))
}

/// `renumberInBulk`: the markers of the lists at a line with the numbers they should have. `moved`: the item there has just gone in
/// or out, so that the lists around and in it need new ones too. `ones`: every number is 1.
pub(crate) fn renumbered(document: &Document, line: usize, moved: Option<bool>, ones: bool) -> Vec<(Range<usize>, String)> {
    let blocks = Blocks::with_lists(document.rope(), line..line + 1);
    let own = blocks.item(line).map(|item| &blocks.items[item]).filter(|item| moved.is_some() || item.first == line);
    let Some(item) = own else { return Vec::new() };
    let back = moved == Some(true);
    let mut lists = vec![(item.list, moved == Some(false) && item.previous.is_none())];
    if moved == Some(false) {
        lists.extend(item.parent.map(|parent| (blocks.items[parent].list, false)));
    }
    if back {
        let is_inside = |other: &&Item| other.parent.is_some_and(|parent| std::ptr::eq(&blocks.items[parent], item));
        lists.extend(blocks.items.iter().find(is_inside).map(|inner| (inner.list, true)));
    }
    let mut changes = BTreeMap::new();
    for (list, restarts) in lists {
        let first = blocks.list(list).next().and_then(Item::number);
        let Some(first) = first.map(|first| if restarts { 1 } else { first }) else { continue };
        for (index, item) in blocks.list(list).enumerate() {
            let number = if ones { 1 } else { first + index as u64 };
            let marker = format!("{number}{}", &item.marker[item.marker.len() - 1..]);
            if marker == item.marker {
                continue;
            }
            let start = document.char_index(item.first, item.sign);
            changes.insert(start, (start..start + item.marker.len(), marker.clone()));
            // What is in it moves along with its text.
            let indent = Row::of(document, item.first).inner_blanks();
            let (from, to) = (indent + item.marker_width(), indent + marker.len() + 1);
            for line in item.first + 1..=item.last {
                if let Some((range, text)) = Row::of(document, line).changed(from, to) {
                    changes.entry(range.start).or_insert((range, text));
                }
            }
        }
    }
    changes.into_values().collect()
}

impl Code<'_> {
    pub(crate) fn is_markdown(&self) -> bool {
        self.language() == "markdown"
    }

    /// What Enter does, the text around it first and then the lists.
    pub(super) fn enter_in_markdown(&self, selection: Range<usize>) -> Edit {
        let caret = selection.start;
        if !selection.is_empty() {
            let mut changed = Changed::new(self.document);
            changed.replace(selection, "");
            let code = Code::new(&changed.document, caret..caret, self.settings).styled_as(self.style_of);
            let edit = code.enter_in_markdown(caret..caret);
            changed.replace(edit.range.clone(), &edit.text);
            return Edit { breaks: edit.breaks, ..changed.edit(self.document, edit.range.start + edit.caret) };
        }
        let row = Row::at(self.document, caret);
        let column = caret - row.start;
        let before = &row.text[..column];
        let rest = self.skip_blanks(caret);
        let below = |end: usize, prefix: &str| {
            let caret = 1 + prefix.chars().count();
            Edit::new(row.start + column..end, format!("\n{prefix}"), caret)
        };
        let own: String = before.iter().take_while(|c| is_blank(**c)).collect();
        // What starts its line keeps its place.
        if own.chars().count() == column && rest < row.end() {
            return below(caret, &own);
        }
        let blocks = Blocks::around(self.document.rope(), row.number..row.number + 1);
        let Some(line) = blocks.line(row.number) else { return below(rest, &own) };
        let content = line.content.min(column);
        let inside = prefix(&line.containers);
        let blanks: String = before[content..].iter().take_while(|c| is_blank(**c)).collect();
        // `isInlineCodeFence`
        if is_fence(&before[content..]) && is_fence(&row.text[column..]) {
            let prefix = inside + &blanks;
            let place = 1 + prefix.chars().count();
            return Edit::new(caret..caret, format!("\n{prefix}\n{prefix}"), place);
        }
        let settings = self.settings.markdown;
        match line.leaf {
            Leaf::Fence => return below(rest, &(inside + &blanks)),
            Leaf::Other => return below(rest, &own),
            _ => {}
        }
        if settings.breaks_in_cells && super::markdown_tables::is_in_cell(self.document, &blocks, caret) {
            return Edit { breaks: true, ..Edit::new(caret..caret, "<br/>".into(), 5) };
        }
        if line.containers.last() == Some(&Container::Quote) && column >= line.content {
            return below(rest, &inside);
        }
        if settings.smart_enter
            && let Some(edit) = self.enter_in_item(&blocks, &row, column)
        {
            return edit;
        }
        let is_plain = line.item.is_some() || before.iter().all(|c| is_blank(*c));
        below(rest, if is_plain { "" } else { &own })
    }

    /// Enter right after the one that broke the line in a cell breaks the table instead.
    pub(crate) fn enter_again(&self, caret: usize) -> Edit {
        match caret.checked_sub(5).filter(|start| self.document.text(*start, caret) == "<br/>") {
            Some(start) => Edit::new(start..self.skip_blanks(caret), "\n".into(), 1),
            None => self.enter(caret..caret),
        }
    }

    /// `MarkdownListEnterHandlerDelegate`
    fn enter_in_item(&self, blocks: &Blocks, row: &Row, column: usize) -> Option<Edit> {
        let index = blocks.item(row.number)?;
        let item = &blocks.items[index];
        let starts = item.first == row.number;
        if item.is_empty {
            let Some(outer) = item.parent else {
                return Some(Edit::new(row.start + item.start..row.end(), String::new(), 0));
            };
            // `removeEmptyNestedItemLine`
            let is_first = item.previous.is_none() && blocks.item(row.number.wrapping_sub(1)) == Some(outer);
            if is_first
                && item.number().is_some()
                && blocks.items.iter().any(|next| next.previous == Some(index) && next.first == row.number + 1)
            {
                return Some(Edit::new(row.start - 1..row.end(), String::new(), 0));
            }
            let caret = row.start + column;
            return Some(self.moved(&indented_items(self.document, &[caret..caret], true)?, caret));
        }
        // `isAtMarkdownHardLineBreak`
        if column == row.text.len() && row.text.ends_with(&[' ', ' ']) {
            return None;
        }
        let mut caret = row.start + column;
        if starts {
            if column <= item.sign {
                let own: String = row.text[..column].iter().collect();
                return Some(Edit::new(caret..caret, format!("\n{own}"), column + 1));
            }
            // From in the marker it is the text after it that goes on.
            caret = caret.max(row.start + item.check_box.as_ref().map_or(item.end, |check_box| check_box.end));
        }
        let rest = self.skip_blanks(caret);
        // `findNestedItemBelowLine`: keeps the list below in its item.
        let nested = blocks.items.iter().find(|below| rest == row.end() && below.first == row.number + 1 && below.parent == Some(index));
        let next = nested.unwrap_or(item);
        let marker = match item.number().filter(|_| nested.is_none()) {
            None => next.marker.clone(),
            Some(number) => {
                let number = match self.settings.markdown.numbers {
                    ListNumbers::Sequential => number + 1,
                    ListNumbers::Ones => 1,
                    ListNumbers::Previous => number,
                };
                format!("{number}{}", &item.marker[item.marker.len() - 1..])
            }
        };
        let check_box = if next.check_box.is_some() { "[ ] " } else { "" };
        let text = format!("\n{}{marker} {check_box}", Row::of(self.document, next.first).indent());
        let place = text.chars().count();
        Some(Edit::new(caret..rest, text, place))
    }

    /// Changes of lines as one, with the caret where its text goes.
    fn moved(&self, changes: &[(Range<usize>, String)], caret: usize) -> Edit {
        let mut changed = Changed::new(self.document);
        let mut place = caret;
        for (range, text) in changes.iter().rev() {
            if range.end <= caret {
                place = place + text.chars().count() - range.len();
            } else if range.start < caret {
                place = place.min(range.start + text.chars().count());
            }
            changed.replace(range.clone(), text);
        }
        if changes.is_empty() { Edit::new(caret..caret, String::new(), 0) } else { changed.edit(self.document, place) }
    }

    /// `MarkdownListShiftEnterHandler`, and `MarkdownTableShiftEnterHandler`: a line below that goes on with the item, or a row.
    pub(crate) fn start_new_line(&self, end: usize) -> Edit {
        if !self.is_markdown() {
            return self.enter(end..end);
        }
        let row = Row::at(self.document, end);
        let blocks = Blocks::around(self.document.rope(), row.number..row.number + 1);
        if self.settings.markdown.rows_below
            && let Some(edit) = super::markdown_tables::row_below(self.document, &blocks, row.number)
        {
            return edit;
        }
        let item = blocks.item(row.number).map(|item| &blocks.items[item]);
        let is_text =
            blocks.line(row.number).is_some_and(|line| line.leaf == Leaf::Text && line.containers.last() != Some(&Container::Quote));
        match item.filter(|item| self.settings.markdown.smart_enter && is_text && !item.is_empty) {
            Some(item) => {
                let blanks = if item.first == row.number { item.end - row.indent_length() } else { 0 };
                let indent = row.indent() + &" ".repeat(blanks);
                let place = 1 + indent.chars().count();
                Edit::new(end..end, format!("\n{indent}"), place)
            }
            None => self.enter_in_markdown(end..end),
        }
    }

    /// Backspace after a marker takes all of it away, and in the indentation goes to that of the item around.
    pub(super) fn backspace_in_markdown(&self, caret: usize) -> Option<Edit> {
        let before = self.before(caret)?;
        let row = Row::at(self.document, caret);
        let column = caret - row.start;
        if self.settings.pair_quotes && is_quote(before) && column > 0 && self.at(caret) == Some(before) {
            return Some(Edit::new(caret - 1..caret + 1, String::new(), 0));
        }
        // Typing one doesn't bring the other here.
        if before == '{' && self.at(caret) == Some('}') {
            return Some(Edit::new(caret - 1..caret, String::new(), 0));
        }
        let settings = self.settings.markdown;
        let blocks = Blocks::around(self.document.rope(), row.number..row.number + 1);
        let own = || blocks.items.iter().filter(|item| item.first == row.number);
        if settings.smart_enter
            && let Some(item) = own().find(|item| (item.sign + 1..=item.end).contains(&column))
        {
            return Some(Edit::new(row.start + item.start..row.start + item.end, String::new(), 0));
        }
        if !settings.indents_items || !is_blank(before) || column > row.indent_length() {
            return None;
        }
        if own().next().is_some() {
            return Some(self.moved(&indented_items(self.document, &[caret..caret], true).unwrap_or_default(), caret));
        }
        let above = [1, 2].into_iter().filter_map(|up| row.number.checked_sub(up)).find_map(|line| blocks.item(line))?;
        // `indentLevels`
        let indent = Row { text: row.text[..column].to_vec(), ..row }.indent();
        let levels = blocks.around_item(above).map(|item| Row::of(self.document, item.first).indent().len());
        let wanted = levels.into_iter().find(|level| *level < indent.len())?;
        Some(Edit::new(row.start..caret, indent[..wanted].to_owned(), wanted))
    }

    /// Brackets and quotes come in pairs in the text, by `MarkdownBraceMatcher` and `MarkdownQuoteHandler`.
    pub(super) fn typed_in_markdown(&self, selection: Range<usize>, forward: bool, character: char) -> Option<Edit> {
        if !selection.is_empty() {
            return self.surround(&selection, forward, character);
        }
        let caret = selection.start;
        let row = Row::at(self.document, caret);
        let column = caret - row.start;
        let blocks = Blocks::around(self.document.rope(), row.number..row.number + 1);
        if blocks.line(row.number).is_some_and(|line| line.leaf == Leaf::Fence && !is_fence(&row.text)) {
            return None;
        }
        let next = self.at(caret);
        match character {
            '(' | '[' => {
                // `isPairedBracesAllowedBeforeType`
                let may_pair = next.is_none_or(|next| next.is_whitespace() || matches!(next, ')' | ']' | '>'));
                self.opened(selection, character).filter(|_| may_pair && closer(character).is_some())
            }
            ')' | ']' => self.close(&selection, character),
            _ if is_quote(character) && self.settings.pair_quotes => {
                let slashes = row.text[..column].iter().rev().take_while(|c| **c == '\\').count();
                if !slashes.is_multiple_of(2) {
                    return None;
                }
                if next == Some(character) && closes(&row.text, column) {
                    return Some(Edit::new(caret..caret, String::new(), 1));
                }
                let mut text = row.text;
                text.insert(column, character);
                let goes_on = text.get(column + 1).is_some_and(|c| is_word_part(*c));
                (opens(&text, column) && is_unclosed(&text, column) && !goes_on)
                    .then(|| Edit { closes: true, ..Edit::new(selection, format!("{character}{character}"), 1) })
            }
            _ => None,
        }
    }
}

/// Whether a blank at a caret has just made its line an item, which gives its list new numbers
/// (`MarkdownListItemCreatingTypedHandlerDelegate`).
pub(crate) fn starts_item(document: &Document, caret: usize) -> bool {
    let row = Row::at(document, caret);
    let blocks = Blocks::around(document.rope(), row.number..row.number + 1);
    blocks.items.iter().any(|item| item.first == row.number && row.start + item.sign + item.marker_width() == caret)
}

/// The line of the item after the one that loses its marker at a caret, by Backspace or by Enter in an empty item: its list then
/// gets new numbers. None if blank lines make a list of its own of what follows (`listWillBeSplitToTwoLists`).
pub(crate) fn line_after_removed(document: &Document, caret: usize, by_enter: bool) -> Option<usize> {
    let row = Row::at(document, caret);
    let column = caret - row.start;
    let blocks = Blocks::with_lists(document.rope(), row.number..row.number + 1);
    let is_removed = |item: &Item| {
        let goes = if by_enter { item.is_empty && item.parent.is_none() } else { (item.sign + 1..=item.end).contains(&column) };
        item.first == row.number && goes
    };
    let index = blocks.items.iter().position(is_removed)?;
    let item = &blocks.items[index];
    let is_blank =
        |line: Option<usize>| line.filter(|line| *line < document.line_count()).is_some_and(|line| Row::of(document, line).text.is_empty());
    let is_first = item.previous.is_none() && item.parent.is_none();
    if item.is_empty && !is_first && (is_blank(row.number.checked_sub(1)) || is_blank(Some(row.number + 1))) {
        return None;
    }
    let is_inside = |next: usize| blocks.around_item(next).any(|outer| outer.list == item.list);
    (index + 1..blocks.items.len()).find(|next| is_inside(*next)).map(|next| blocks.items[next].first)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{after, backspace, enter, typed};
    use super::*;

    /// The reference's own results.
    #[test]
    fn enter_goes_on_with_lists() {
        let cases = [
            ("- one|", "- one\n- |"),
            ("- one|\n- two", "- one\n- |\n- two"),
            ("- o|ne", "- o\n- |ne"),
            ("-| one", "- \n- |one"),
            ("|- one", "\n|- one"),
            ("- |", "|"),
            ("- one\n- |\n- two", "- one\n|\n- two"),
            ("1. one\n2. two|\n3. three", "1. one\n2. two\n3. |\n3. three"),
            ("3) x|", "3) x\n4) |"),
            ("9. a|", "9. a\n10. |"),
            ("+ a|", "+ a\n+ |"),
            ("- [x] a|", "- [x] a\n- [ ] |"),
            ("- [ ] a\n- [ ] |", "- [ ] a\n|"),
            ("- [ ] |a", "- [ ] \n- [ ] |a"),
            ("- a\n  - |", "- a\n- |"),
            ("- a|\n  - b", "- a\n  - |\n  - b"),
            ("- a\n  - |\n  - b", "- a\n- |\n  - b"),
            ("1. a|\n   1. b", "1. a\n   1. |\n   1. b"),
            ("1. a\n   1. |\n   1. b", "1. a|\n   1. b"),
            ("- a\n  mo|re", "- a\n  mo\n- |re"),
            ("- a\nlazy|", "- a\nlazy\n- |"),
            ("- a\n\n  para|", "- a\n\n  para\n- |"),
            ("- a\n|", "- a\n\n|"),
            ("- a  |", "- a  \n|"),
            ("1. a\n   - b|", "1. a\n   - b\n   - |"),
            ("    - code|", "    - code\n    |"),
            ("text\n5. a|", "text\n5. a\n|"),
            ("- a\n\t- b|", "- a\n\t- b\n    - |"),
            ("-   |a", "-   \n- |a"),
            ("* * a|", "* * a\n* |"),
            ("- - -|", "- - -\n|"),
            ("- a\n   - |", "- a\n- |"),
            ("> - a|", "> - a\n> - |"),
            ("> - |", "> |"),
        ];
        for (text, expected) in cases {
            assert_eq!(enter("a.md", text), expected, "{text}");
        }
        assert_eq!(enter("a.md", "- a<<bc>>d"), "- a\n- |d");
    }

    #[test]
    fn enter_goes_on_with_quotes_and_code() {
        let cases = [
            ("> quo|te", "> quo\n> |te"),
            ("> |", "> \n> |"),
            ("> > a|", "> > a\n> > |"),
            ("- > a|", "- > a\n  > |"),
            (">a|", ">a\n> |"),
            ("> a\nlazy|", "> a\nlazy\n|"),
            ("- a\n  > q|", "- a\n  > q\n  > |"),
            ("```|```", "```\n|\n```"),
            ("- ```|```", "- ```\n  |\n  ```"),
            ("```\n  code|\n```", "```\n  code\n  |\n```"),
            ("- ```js|\n  ```", "- ```js\n  |\n  ```"),
            ("> ```\n> code|\n> ```", "> ```\n> code\n> |\n> ```"),
            ("---\na:\n  - b|\n---\n", "---\na:\n  - b\n  |\n---\n"),
            ("- a\n  <div>\n  te|xt\n  </div>", "- a\n  <div>\n  te\n  |xt\n  </div>"),
            ("- <!-- a\n\n  b| -->\n- c", "- <!-- a\n\n  b\n  |-->\n- c"),
            ("- a\n  <div>\n\n  te|xt", "- a\n  <div>\n\n  te\n- |xt"),
            ("text|", "text\n|"),
            ("  text|", "  text\n  |"),
        ];
        for (text, expected) in cases {
            assert_eq!(enter("a.md", text), expected, "{text}");
        }
    }

    #[test]
    fn a_line_below_goes_on_with_the_item() {
        let below = |text: &str| after("a.md", text, |code, caret| Some(code.start_new_line(code.line_end_offset(caret.end))));
        assert_eq!(below("- o|ne\n- two"), "- one\n  |\n- two");
        assert_eq!(below("- a\n  - b|\n"), "- a\n  - b\n    |\n");
        assert_eq!(below("- a\n  more|"), "- a\n  more\n  |");
        assert_eq!(below("- |"), "|");
        assert_eq!(below("- [ ] a|b"), "- [ ] ab\n  |");
        assert_eq!(below("> - a|b"), "> - ab\n>   |");
        assert_eq!(below("> a|"), "> a\n> |");
        assert_eq!(below("text|"), "text\n|");
        assert_eq!(below("- ```\n  co|de\n  ```"), "- ```\n  code\n  |\n  ```");
    }

    #[test]
    fn backspace_takes_markers_away() {
        let cases = [
            ("- |one", "|one"),
            ("-| one", "|one"),
            ("10|. a", "|a"),
            ("- a\n  - |b", "- a\n  |b"),
            ("- a\n  |- b", "- a\n|- b"),
            ("  |- a", "|- a"),
            ("- a\n\n    |para", "- a\n\n|para"),
            ("- a\n  - b\n    |x", "- a\n  - b\n  |x"),
            ("- a\n  - b\n\n    |", "- a\n  - b\n\n  |"),
            ("- a\n  - b\n  |", "- a\n  - b\n|"),
            (">   - |a", "> |a"),
            ("- a\n\t|- b", "- a\n|- b"),
            ("`|`", "|"),
            ("(|)", "|"),
            ("{|}", "|}"),
            ("- [ ] |a", "-"),
            ("> |a", "-"),
            ("- a|", "-"),
        ];
        for (text, expected) in cases {
            assert_eq!(backspace("a.md", text), expected, "{text}");
        }
    }

    #[test]
    fn quotes_and_brackets_in_text_come_in_pairs() {
        let cases = [
            ("a |", '(', "a (|)"),
            ("a |b", '(', "-"),
            ("- |", '[', "- [|]"),
            ("- [ |]", ']', "- [ ]|"),
            ("a |", '{', "-"),
            ("a |", '*', "-"),
            ("a |", '`', "a `|`"),
            ("`|`", '`', "``|``"),
            ("``|``", '`', "```|```"),
            ("`a|`", '`', "`a`|"),
            ("a |", '"', "a \"|\""),
            ("\"a|\"", '"', "\"a\"|"),
            ("it|", '\'', "-"),
            ("[a]|", '(', "[a](|)"),
            ("```\n|\n```", '(', "-"),
            ("```\n|\n```", '`', "-"),
        ];
        for (text, character, expected) in cases {
            assert_eq!(typed("a.md", text, character), expected, "{text} {character}");
        }
        assert_eq!(typed("a.md", "a <<b>> c", '`'), "a `b|` c");
    }

    fn indented(text: &str, back: bool) -> String {
        let marks: Vec<_> = text.char_indices().filter(|(_, c)| *c == '|').map(|(at, _)| at).collect();
        let selection = marks[0]..marks[marks.len() - 1] - (marks.len() - 1);
        let document = Document::from_text(&text.replace('|', ""));
        let Some(changes) = indented_items(&document, &[selection], back) else { return "-".into() };
        let mut changed = document.clone();
        changes.iter().rev().for_each(|(range, text)| changed.replace(range.start, range.end, text));
        changed.text(0, changed.len_chars())
    }

    #[test]
    fn tab_moves_items() {
        let cases = [
            ("- one|", "    - one"),
            ("- a\n- b|\n  - c\n- d", "- a\n  - b\n    - c\n- d"),
            ("- a\n|- b\n  - c\n- d", "- a\n  - b\n  - c\n- d"),
            ("1. a\n2. b|\n3. c", "1. a\n    2. b\n3. c"),
            ("- a\n\n  pa|ra", "  - a\n\n    para"),
            ("> - a\n> - b|", "> - a\n>     - b"),
            ("- a\n|- b\n- c|", "- a\n    - b\n    - c"),
            ("- a\n|x\ny|", "- a\n  x\n  y"),
            ("text|", "-"),
            ("- a\n|", "-"),
            ("```\n- c|\n```", "-"),
            ("- > a|", "-"),
            ("- a\n  <div>\n  te|xt", "-"),
            ("- <b>|x</b>", "    - <b>x</b>"),
        ];
        for (text, expected) in cases {
            assert_eq!(indented(text, false), expected, "{text}");
        }
    }

    #[test]
    fn shift_tab_moves_items_back() {
        let cases = [
            ("- one|", "-"),
            ("  - a|", "- a"),
            ("- a\n  - b|\n    - c\n- d", "- a\n- b\n  - c\n- d"),
            ("- a\n     - b|", "- a\n    - b"),
            ("- a\n  - b\n    - c|", "- a\n  - b\n  - c"),
            ("> - a\n>   - b|", "> - a\n> - b"),
            ("- a\n|  - b\n  - c|", "- a\n- b\n- c"),
            ("te|xt", "-"),
        ];
        for (text, expected) in cases {
            assert_eq!(indented(text, true), expected, "{text}");
        }
    }

    #[test]
    fn the_list_after_a_removed_marker() {
        let after = |text: &str, by_enter| {
            let caret = text.chars().position(|c| c == '|').unwrap();
            line_after_removed(&Document::from_text(&text.replace('|', "")), caret, by_enter)
        };
        assert_eq!(after("1. a\n2. |b\n3. c", false), Some(2));
        assert_eq!(after("1. a\n2. |\n3. c", true), Some(2));
        assert_eq!(after("1. a\n2. b|\n3. c", false), None);
        assert_eq!(after("1. a\n\n2. |\n\n3. c", true), None);
        assert_eq!(after("1. a\n   1. x\n   2. |\n   3. y\n2. b", false), Some(3));
        assert_eq!(after("1. a\n   1. x\n   2. |y\n2. b", false), None);
        assert_eq!(after("1. a\n2. |b\n   1. x\n3. c", false), Some(2));
    }

    #[test]
    fn lists_get_new_numbers() {
        let numbered = |text: &str, line, moved, ones| {
            let mut document = Document::from_text(text);
            renumbered(&document.clone(), line, moved, ones).iter().rev().for_each(|(range, text)| {
                document.replace(range.start, range.end, text);
            });
            document.text(0, document.len_chars())
        };
        assert_eq!(numbered("1. a\n2. b\n2. c", 1, None, false), "1. a\n2. b\n3. c");
        assert_eq!(numbered("4. a\n4. b\n   x\n- c", 0, None, false), "4. a\n5. b\n   x\n- c");
        assert_eq!(numbered("9. a\n9. b\n   x", 0, None, false), "9. a\n10. b\n    x");
        assert_eq!(numbered("1. a\n2. b\n3. c", 1, None, true), "1. a\n1. b\n1. c");
        assert_eq!(numbered("1. a\n   1. b\n   3. c\n3. d", 2, Some(false), false), "1. a\n   1. b\n   2. c\n2. d");
        assert_eq!(numbered("1. a\n1. b\n   1. c\n   3. x\n2. d", 1, Some(true), false), "1. a\n2. b\n   1. c\n   2. x\n3. d");
    }
}
