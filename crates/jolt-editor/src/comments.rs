// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/generation/CommentByLineCommentHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/generation/CommentByBlockCommentHandler.java
// - xml/xml-common/src/com/intellij/lang/xml/XmlCommenter.java

//! Commenting lines and selections, and taking comments away.

use std::ops::Range;

use jolt_syntax::{Literal, Typing};
use jolt_ui::advanced_settings::CARET_DOWN_AFTER_COMMENT;

use crate::Document;
use crate::line_actions::blanks;

/// Replacements of the text, in order, at offsets in the text before them.
type Edits = Vec<(Range<usize>, String)>;

/// Where a caret goes, in the changed text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// The line below the offset, in its column.
    Below(usize),
    /// The selection's start and end, with the caret where the edits leave it, or a caret where they are equal.
    Selection(Range<usize>),
    /// The selection of a new block comment, with the caret this many lines and columns from where it was.
    Wrapped(Range<usize>, (usize, usize)),
}

/// Why a selection isn't commented, or what was done with the comments in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Warning {
    IntersectsComment,
    WrapsSuffix,
    Nested(usize),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Commented {
    pub edits: Edits,
    /// One for each selection, in order.
    pub places: Vec<Place>,
    /// With the offset in the changed text it is about, if not the caret's.
    pub warning: Option<(Warning, Option<usize>)>,
}

/// Where an offset is after the edits; text inserted at the offset comes before it if `past`.
pub(crate) fn follow(edits: &[(Range<usize>, String)], offset: usize, past: bool) -> usize {
    let mut shift = 0_isize;
    for (range, text) in edits {
        let length = text.chars().count();
        if range.end < offset || range.end == offset && (past || range.start < offset) {
            shift += length as isize - range.len() as isize;
        } else if range.start < offset {
            return (range.start + length.min(offset - range.start)).saturating_add_signed(shift);
        }
    }
    offset.saturating_add_signed(shift)
}

/// Lines commented together: those of selections that touch.
struct Block {
    selections: Vec<usize>,
    first: usize,
    last: usize,
}

struct Comments<'a> {
    document: &'a Document,
    typing: Typing,
}

impl Comments<'_> {
    fn at(&self, offset: usize) -> Option<char> {
        self.document.rope().get_char(offset)
    }

    fn matches(&self, offset: usize, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.at(offset + i) == Some(c))
    }

    fn start(&self, line: usize) -> usize {
        self.document.char_index(line, 0)
    }

    fn end(&self, line: usize) -> usize {
        self.document.char_index(line, self.document.line_len(line))
    }

    fn line(&self, offset: usize) -> usize {
        self.document.position_of(offset).0
    }

    fn skip_blanks(&self, mut offset: usize) -> usize {
        while matches!(self.at(offset), Some(' ' | '\t')) {
            offset += 1;
        }
        offset
    }

    fn is_empty(&self, line: usize) -> bool {
        self.skip_blanks(self.start(line)) >= self.end(line)
    }

    /// Where a line's block comment has to end: before the blanks at the text's end.
    fn block_end(&self, line: usize) -> usize {
        let mut end = self.end(line);
        if end == self.document.len_chars() {
            while end > self.start(line) && matches!(self.at(end - 1), Some(' ' | '\t')) {
                end -= 1;
            }
        }
        end
    }

    /// `isLineCommented`.
    fn is_commented(&self, line: usize, single: bool) -> bool {
        let start = self.skip_blanks(self.start(line));
        match (self.typing.line_comment, self.typing.block_comment) {
            (Some(prefix), _) => self.matches(start, prefix.trim_end()),
            (None, Some((prefix, suffix))) => {
                let end = self.block_end(line);
                let length = prefix.chars().count() + suffix.chars().count();
                start >= end && !single
                    || start + length <= end && self.matches(start, prefix) && self.matches(end - suffix.chars().count(), suffix)
            }
            (None, None) => false,
        }
    }

    fn indent_width(&self, line: usize) -> usize {
        let start = self.start(line);
        self.width(start..self.skip_blanks(start))
    }

    fn width(&self, blanks: Range<usize>) -> usize {
        let tab = self.document.tab_size();
        blanks.fold(0, |width, at| if self.at(at) == Some('\t') { tab * (width / tab + 1) } else { width + 1 })
    }

    /// `computeMinIndent`: that of the lines and of a comment just above them.
    fn min_indent(&self, first: usize, last: usize) -> usize {
        let above = first.checked_sub(1).filter(|line| {
            let prefix = self.typing.line_comment.or(self.typing.block_comment.map(|(prefix, _)| prefix));
            prefix.is_some_and(|prefix| self.matches(self.skip_blanks(self.start(*line)), prefix))
        });
        // `getMinLineIndent`: an empty line has the indentation of the text below it.
        let has_text = |line: &usize| !self.is_empty(*line);
        let below = || (first + 1..self.document.line_count()).find(has_text).filter(|_| first == last);
        let own = (first..=last).filter(has_text).map(|line| self.indent_width(line)).min();
        let own = own.or_else(|| below().map(|line| self.indent_width(line)));
        own.into_iter().chain(above.map(|line| self.indent_width(line))).min().unwrap_or(0)
    }

    /// `doIndentCommenting` and `doDefaultCommenting`: comments out a line, at `indent` columns.
    fn comment_line(&self, line: usize, indent: Option<usize>, block: &Block, starts_comment: bool, edits: &mut Edits) {
        let start = self.start(line);
        let mut offset = start;
        if let Some(indent) = indent {
            while self.width(start..offset) < indent {
                if !matches!(self.at(offset), Some(' ' | '\t')) {
                    // `generateNewWhiteSpace`.
                    edits.push((start..offset, blanks(indent, self.document.indent_style().1, self.document.tab_size())));
                    break;
                }
                offset += 1;
            }
        }
        match (self.typing.line_comment, self.typing.block_comment) {
            (Some(prefix), _) => {
                let space = self.typing.comment_indented && (starts_comment || !self.is_empty(line));
                edits.push((offset..offset, format!("{prefix}{}", if space { " " } else { "" })));
            }
            (None, Some((prefix, suffix))) => {
                let end = self.block_end(line);
                if end > offset || end == offset && block.first == block.last {
                    self.wrap(offset..end, prefix, suffix, None, edits);
                }
            }
            (None, None) => {}
        }
    }

    /// `uncommentLine`.
    fn uncomment_line(&self, line: usize, edits: &mut Edits) {
        let start = self.skip_blanks(self.start(line));
        match (self.typing.line_comment, self.typing.block_comment) {
            (Some(prefix), _) => {
                let mut end = start + prefix.trim_end().chars().count();
                if (self.typing.comment_indented || prefix.ends_with(' ')) && self.at(end) == Some(' ') {
                    end += 1;
                }
                // Blanks that are all that is left go too.
                let range = if self.skip_blanks(end) >= self.end(line) { self.start(line)..self.end(line) } else { start..end };
                edits.push((range, String::new()));
            }
            (None, Some((prefix, suffix))) => {
                let end = self.block_end(line);
                for (from, to) in self.pairs(start..end, prefix, suffix) {
                    self.unwrap(from..from + prefix.chars().count(), to - suffix.chars().count()..to, edits);
                }
            }
            (None, None) => {}
        }
    }

    /// The comments in a range, each from its start to its end.
    fn pairs(&self, range: Range<usize>, prefix: &str, suffix: &str) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        let mut at = range.start;
        while at < range.end {
            if !self.matches(at, prefix) {
                at += 1;
                continue;
            }
            let inside = at + prefix.chars().count();
            let length = suffix.chars().count();
            let end = (inside..range.end).find(|end| self.matches(*end, suffix)).map_or(range.end.max(inside + length), |end| end + length);
            found.push((at, end));
            at = end;
        }
        found
    }

    /// `insertNestedComments`: makes a range a comment, with the comments in it written another way or split around.
    /// With the comments that are known, signs elsewhere, as in strings, don't count.
    fn wrap(&self, range: Range<usize>, prefix: &str, suffix: &str, known: Option<&[Range<usize>]>, edits: &mut Edits) {
        let (bare_prefix, bare_suffix) = (prefix.trim(), suffix.trim());
        let length = |text: &str| text.chars().count();
        let written = self.typing.nested_comment;
        let (mut nested, mut first, mut last) = (Vec::new(), None, None);
        let mut at = range.start;
        let known = known.filter(|_| written.is_none());
        while at < range.end {
            let starts = known.is_none_or(|known| known.iter().any(|comment| comment.start == at));
            let ends = known.is_none_or(|known| known.iter().any(|comment| comment.contains(&at)));
            let is_prefix = starts && self.matches(at, bare_prefix) && at + length(bare_prefix) <= range.end;
            if is_prefix || ends && self.matches(at, bare_suffix) && at + length(bare_suffix) <= range.end {
                let end = at + length(if is_prefix { bare_prefix } else { bare_suffix });
                match written {
                    Some((prefix, suffix)) => nested.push((at..end, if is_prefix { prefix } else { suffix }.to_owned())),
                    None if is_prefix => {
                        first = first.or(Some(at));
                        if at != range.start {
                            nested.push((at..at, suffix.to_owned()));
                        }
                    }
                    None => {
                        last = Some(end);
                        if end < range.end {
                            nested.push((end..end, prefix.to_owned()));
                        }
                    }
                }
                at = end;
            } else {
                if written.is_some() && at + 1 < range.end && self.matches(at, "--") {
                    // `XmlCommenter.escape`.
                    nested.push((at..at + 2, "&#45;&#45;".to_owned()));
                    at += 1;
                } else if written.is_some() && at == range.start && self.at(at) == Some('>') {
                    nested.push((at..at + 1, "&gt;".to_owned()));
                }
                at += 1;
            }
        }
        let is_dash = |at: usize| written.is_some() && self.at(at) == Some('-') && !nested.iter().any(|(range, _)| range.contains(&at));
        let before = if is_dash(range.start) { " " } else { "" };
        let after = if range.end > range.start && is_dash(range.end - 1) { " " } else { "" };
        if written.is_some() || first != Some(range.start) {
            edits.push((range.start..range.start, format!("{prefix}{before}")));
        }
        edits.append(&mut nested);
        if written.is_some() || last != Some(range.end) {
            edits.push((range.end..range.end, format!("{after}{suffix}")));
        }
    }

    /// Takes a comment's start and end away and gives the comments in it their own form (`commentNestedComments`).
    fn unwrap(&self, prefix: Range<usize>, suffix: Range<usize>, edits: &mut Edits) {
        let inside = prefix.end..suffix.start;
        edits.push((prefix, String::new()));
        if let (Some((nested_prefix, nested_suffix)), Some((own_prefix, own_suffix))) =
            (self.typing.nested_comment, self.typing.block_comment)
        {
            let mut level = 0;
            let mut last_suffix = None;
            let mut restored: Edits = Vec::new();
            let length = |text: &str| text.chars().count();
            let close = |at: Option<usize>, restored: &mut Edits| {
                restored.extend(at.map(|at: usize| (at..at + length(nested_suffix), own_suffix.to_owned())));
            };
            for at in inside.clone() {
                if self.matches(at, nested_prefix) {
                    if level <= 0 {
                        close(last_suffix.take(), &mut restored);
                        level = 0;
                        restored.push((at..at + length(nested_prefix), own_prefix.to_owned()));
                    }
                    level += 1;
                } else if self.matches(at, nested_suffix) {
                    last_suffix = Some(at);
                    level -= 1;
                } else if self.matches(at, "&#45;&#45;") {
                    restored.push((at..at + 10, "--".to_owned()));
                } else if at == inside.start && self.matches(at, "&gt;") {
                    restored.push((at..at + 4, ">".to_owned()));
                }
            }
            close(last_suffix, &mut restored);
            restored.sort_by_key(|(range, _)| range.start);
            edits.append(&mut restored);
        }
        edits.push((suffix, String::new()));
    }

    /// `expandRange`: the whole line if a comment's start or end is all there is on it.
    fn expand(&self, range: Range<usize>) -> Range<usize> {
        let mut start = range.start;
        while start > 0 && matches!(self.at(start - 1), Some(' ' | '\t')) {
            start -= 1;
        }
        let end = self.skip_blanks(range.end);
        if (start == 0 || self.at(start - 1) == Some('\n')) && self.at(end).is_none_or(|c| c == '\n') {
            start..(end + 1).min(self.document.len_chars())
        } else {
            range
        }
    }

    /// `testSelectionForNonComments`: whether there is nothing but comments in a selection.
    fn is_all_comments(&self, selection: &Range<usize>, comments: &[Range<usize>]) -> bool {
        let inner = selection.start + 1..selection.end.saturating_sub(1);
        inner.clone().all(|at| self.at(at).is_some_and(char::is_whitespace) || comments.iter().any(|comment| comment.contains(&at)))
    }

    /// `findCommentedRange`.
    fn commented_range(&self, selection: &Range<usize>, comments: &[Range<usize>], prefix: &str, suffix: &str) -> Option<Range<usize>> {
        let (before, after) = (prefix.chars().count(), suffix.chars().count());
        let is_comment = |range: &Range<usize>| {
            range.len() >= before + after && self.matches(range.start, prefix) && self.matches(range.end - after, suffix)
        };
        if !selection.is_empty() {
            if !self.is_all_comments(selection, comments) {
                return None;
            }
            let blank = |at: usize| self.at(at).is_some_and(char::is_whitespace);
            let start = selection.clone().find(|at| !blank(*at))?;
            let end = selection.clone().rev().find(|at| !blank(*at))? + 1;
            if is_comment(&(start..end)) {
                return Some(start..end);
            }
        }
        // `findCommentAtCaret`.
        let mut caret = selection.end.saturating_sub(1);
        if caret <= selection.start {
            caret = selection.start;
        }
        let inside = |comment: &&Range<usize>| {
            comment.contains(&caret) && (selection.is_empty() || selection.start <= comment.start && comment.end <= selection.end)
        };
        comments.iter().find(inside).filter(|comment| is_comment(comment)).cloned()
    }
}

/// Whether a text's language has comments for Comment with Line Comment and Comment with Block Comment.
pub(crate) fn available(document: &Document) -> (bool, bool) {
    let typing = document.syntax().map(|syntax| syntax.language().typing());
    let block = typing.as_ref().is_some_and(|typing| typing.block_comment.is_some());
    (block || typing.is_some_and(|typing| typing.line_comment.is_some()), block)
}

/// Comments with Line Comment: comments out the lines of the selections, or takes the comments away if all lines have
/// one. `again` if it is what was done last. None where the language has no comments.
pub(crate) fn toggle_lines(document: &Document, selections: &[Range<usize>], again: bool) -> Option<Commented> {
    let typing = document.syntax()?.language().typing();
    typing.line_comment.or(typing.block_comment.map(|(prefix, _)| prefix))?;
    if document.len_chars() == 0 {
        return None;
    }
    let comments = Comments { document, typing };
    let mut blocks: Vec<Block> = Vec::new();
    for (index, selection) in selections.iter().enumerate() {
        let first = comments.line(selection.start);
        let mut last = comments.line(selection.end);
        if last > first && comments.start(last) == selection.end {
            last -= 1;
        }
        match blocks.last_mut().filter(|block| first <= block.last + 1) {
            Some(block) => {
                block.selections.push(index);
                block.last = last;
            }
            None => blocks.push(Block { selections: vec![index], first, last }),
        }
    }
    let mut commented = true;
    for block in &blocks {
        let single = block.first == block.last;
        let lines = || block.first..=block.last;
        if lines().any(|line| !comments.is_commented(line, single) && (single || !comments.is_empty(line)))
            || !single && !lines().any(|line| !comments.is_empty(line) && comments.is_commented(line, single))
        {
            commented = false;
        }
    }
    let mut result = Commented::default();
    let starts_comment = |selection: &Range<usize>| selection.is_empty() && !again && comments.is_empty(comments.line(selection.start));
    for block in &blocks {
        if commented {
            for line in (block.first..=block.last).filter(|line| comments.is_commented(*line, true)) {
                comments.uncomment_line(line, &mut result.edits);
            }
        } else {
            let starts = block.selections.last().is_some_and(|index| starts_comment(&selections[*index]));
            let indent = typing.comment_indented.then(|| comments.min_indent(block.first, block.last));
            for line in block.first..=block.last {
                comments.comment_line(line, indent, block, starts, &mut result.edits);
            }
        }
    }
    let moves = !blocks.iter().any(|block| block.selections.len() > 1 && block.first != block.last);
    let edits = &result.edits;
    // A range marker doesn't grow by what is put at its ends.
    let tracked = |selection: &Range<usize>| Place::Selection(follow(edits, selection.start, true)..follow(edits, selection.end, false));
    for block in &blocks {
        let last = &selections[*block.selections.last()?];
        for selection in block.selections.iter().map(|index| &selections[*index]) {
            let start = comments.start(comments.line(selection.start));
            result.places.push(if !moves {
                tracked(selection)
            } else if starts_comment(last) {
                // `PUT_AT_COMMENT_START`.
                let (prefix, suffix) = typing.line_comment.map(|prefix| (prefix, "")).or(typing.block_comment)?;
                let caret = if commented {
                    follow(edits, comments.end(block.first), true)
                } else {
                    follow(edits, comments.end(block.first), true) - suffix.chars().count()
                };
                debug_assert!(commented || !prefix.is_empty());
                Place::Selection(caret..caret)
            } else if last.is_empty() {
                let caret = follow(edits, selection.start, false);
                if CARET_DOWN_AFTER_COMMENT.is_on() { Place::Below(caret) } else { Place::Selection(caret..caret) }
            } else {
                // `RESTORE_SELECTION` where whole lines are selected.
                let end = comments.end(comments.line(selection.end.saturating_sub(1))) + 1;
                let whole = selection.start == start && selection.end == end;
                if whole {
                    Place::Selection(follow(edits, selection.start, false)..follow(edits, selection.end, false))
                } else {
                    tracked(selection)
                }
            });
        }
    }
    Some(result)
}

/// Comments with Block Comment, for each selection. None where the language has no such comments.
pub(crate) fn toggle_blocks(document: &Document, selections: &[Range<usize>]) -> Option<Commented> {
    let typing = document.syntax()?.language().typing();
    let (prefix, suffix) = typing.block_comment?;
    let comments = Comments { document, typing };
    let lines = selections.first()?.start..selections.last()?.end;
    let found = document.literals(lines).into_iter().filter(|(_, kind)| *kind == Literal::Comment);
    let found: Vec<_> = found.map(|(range, _)| range).collect();
    let is_line = |comment: &Range<usize>| typing.line_comments.iter().any(|prefix| comments.matches(comment.start, prefix));
    let (mut result, mut kept) = (Commented::default(), Vec::new());
    for selection in selections {
        let from = result.edits.len();
        let mut place = None;
        let mut wrapped = None;
        let range = comments.commented_range(selection, &found, prefix, suffix);
        let around = range.filter(|range| {
            let selection = if selection.is_empty() { range } else { selection };
            selection.contains(&range.start) || selection.start < range.end && range.end <= selection.end
        });
        if let Some(range) = around {
            // `uncommentRange`.
            for (start, end) in comments.pairs(range, prefix, suffix) {
                let opening = comments.expand(start..start + prefix.chars().count());
                let closing = comments.expand(end - suffix.chars().count()..end);
                comments.unwrap(opening.clone(), closing.start.max(opening.end)..closing.end, &mut result.edits);
            }
        } else if selection.is_empty() {
            result.edits.push((selection.clone(), format!("{prefix}{suffix}")));
            place = Some(prefix.chars().count());
        } else if prefix != "<!--"
            && found.iter().any(|comment| {
                // `breaksExistingComment`, not where the language has no `CodeDocumentationAwareCommenter`, as HTML and XML: a line's
                // comment goes on to the line's end.
                comment.start < selection.start && (selection.start < comment.end || selection.start == comment.end && is_line(comment))
                    || comment.start < selection.end && selection.end < comment.end
            })
        {
            result.warning = Some((Warning::IntersectsComment, None));
        } else {
            let inside = selection.start..selection.end.saturating_sub(suffix.chars().count() - 1);
            let is_code = |at: &usize| !found.iter().any(|comment| comment.contains(at));
            if typing.nested_comment.is_none()
                && let Some(at) = inside.clone().find(|at| comments.matches(*at, suffix) && is_code(at))
            {
                result.warning = Some((Warning::WrapsSuffix, Some(at)));
            } else {
                let mut nested = found.iter().filter(|comment| inside.contains(&comment.start) && comments.matches(comment.start, prefix));
                let count = nested.clone().count();
                if typing.nested_comment.is_none()
                    && let Some(first) = nested.next()
                {
                    result.warning = Some((Warning::Nested(count), Some(first.start)));
                }
                let whole = (selection.start == 0 || comments.at(selection.start - 1) == Some('\n'))
                    && (selection.end == document.len_chars() || comments.at(selection.end - 1) == Some('\n'));
                wrapped = Some(if whole { (1, 0) } else { (0, prefix.chars().count()) });
                if whole {
                    comments.wrap(selection.clone(), &format!("{prefix}\n"), &format!("{suffix}\n"), Some(&found), &mut result.edits);
                } else {
                    comments.wrap(selection.clone(), prefix, suffix, Some(&found), &mut result.edits);
                }
            }
        }
        kept.push((selection, place, wrapped.filter(|_| result.edits.len() > from)));
    }
    for (selection, place, wrapped) in kept {
        let start = follow(&result.edits, selection.start, false);
        let end = follow(&result.edits, selection.end, true);
        result.places.push(match (place, wrapped) {
            (Some(length), _) => Place::Selection(start + length..start + length),
            // What was commented stays selected with its comment.
            (None, Some(moved)) => Place::Wrapped(start..end, moved),
            (None, None) => Place::Selection(follow(&result.edits, selection.start, true)..end),
        });
    }
    if let Some((_, Some(offset))) = &mut result.warning {
        *offset = follow(&result.edits, *offset, true);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_util::machine_path::MachinePath;

    /// Applies an action to a text with one `|` for a caret or two around a selection; the same comes back, `v` before
    /// where the caret goes down from.
    fn apply(name: &str, text: &str, lines: bool) -> String {
        let mut bars: Vec<_> = text.chars().enumerate().filter(|(_, c)| *c == '|').map(|(at, _)| at).collect();
        if let [_, end] = &mut bars[..] {
            *end -= 1;
        }
        let selection = bars[0]..*bars.last().unwrap();
        let mut document = Document::from_text(&text.replace('|', ""));
        document.set_language(MachinePath::new(name));
        document.parse(None);
        let selections = [selection];
        let done = if lines { toggle_lines(&document, &selections, false) } else { toggle_blocks(&document, &selections) };
        let Some(mut done) = done else { return "-".into() };
        done.edits.sort_by_key(|(range, _)| range.start);
        for (range, text) in done.edits.iter().rev() {
            document.replace(range.start, range.end, text);
        }
        let mut chars: Vec<char> = document.text(0, document.len_chars()).chars().collect();
        match &done.places[0] {
            Place::Below(offset) => chars.insert(*offset, 'v'),
            Place::Selection(range) | Place::Wrapped(range, _) => {
                chars.insert(range.end, '|');
                if !range.is_empty() {
                    chars.insert(range.start, '|');
                }
            }
        }
        chars.into_iter().collect()
    }

    #[test]
    fn the_caret_can_stay_in_its_line() {
        jolt_ui::advanced_settings::load([(CARET_DOWN_AFTER_COMMENT.id, "false")]);
        assert_eq!(apply("a.rs", "    a|();\n", true), "    // a|();\n");
        jolt_ui::advanced_settings::load([]);
    }

    #[test]
    fn lines_are_commented_and_uncommented() {
        let toggle = |name, text| apply(name, text, true);
        assert_eq!(toggle("a.rs", "fn f() {\n    a|();\n}"), "fn f() {\n    // av();\n}");
        assert_eq!(toggle("a.rs", "fn f() {\n    // a|();\n}"), "fn f() {\n    av();\n}");
        assert_eq!(toggle("a.rs", "    |\n\n    a"), "    // |\n\n    a");
        assert_eq!(toggle("a.rs", "|if a {\n    b\n\n}\n|"), "|// if a {\n//     b\n//\n// }\n|");
        assert_eq!(toggle("a.rs", "    // a\n|        b\n|"), "    // a\n|    //     b\n|");
        assert_eq!(toggle("a.java", "    a|();"), "//    av();");
        assert_eq!(toggle("a.py", "    a|()"), "#     av()");
        assert_eq!(toggle("a.py", "#    a|()"), "   av()");
        assert_eq!(toggle("a.html", "<a>--|</a>"), "<!--<a>&#45;&#45;v</a>-->");
        assert_eq!(toggle("a.html", "<!--<a>&#45;&#45;|</a>-->"), "<a>--v</a>");
        assert_eq!(toggle("a.css", "a: b|;"), "/*a: bv;*/");
        assert_eq!(toggle("a.txt", "a|"), "-");
    }

    #[test]
    fn selections_are_commented_and_uncommented() {
        let toggle = |text| apply("a.rs", text, false);
        assert_eq!(toggle("f(|a|);"), "f(|/*a*/|);");
        assert_eq!(toggle("f(|/*a*/|);"), "f(|a|);");
        assert_eq!(toggle("f(/*a|*/);"), "f(a|);");
        assert_eq!(toggle("f(|);"), "f(/*|*/);");
        assert_eq!(toggle("|a();\n|b();"), "|/*\na();\n*/\n|b();");
        assert_eq!(toggle("/*\na|();\n*/\nb();"), "a|();\nb();");
        assert_eq!(toggle("x|a /*b*/ c|"), "x|/*a *//*b*//* c*/|");
        assert_eq!(toggle("x|\"*/\"|"), "x|\"*/\"|");
        assert_eq!(apply("a.toml", "a| = 1", false), "-");
    }
}
