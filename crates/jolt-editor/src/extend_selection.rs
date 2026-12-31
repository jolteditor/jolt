// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SelectWordHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/UnSelectWordHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SelectWordUtil.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/ExtendWordSelectionHandlerBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/wordSelection/LineCommentSelectioner.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/wordSelection/BlockCommentSelectioner.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/wordSelection/PlainTextLineSelectioner.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/wordSelection/NaturalLanguageTextSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/StatementGroupSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/CodeBlockOrInitializerSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/ListSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/LiteralSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/MethodOrClassSelectioner.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/wordSelection/DocCommentSelectioner.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/HtmlSelectioner.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/XmlLineSelectioner.java

//! What Extend Selection selects next, in the syntax tree of any language.

use std::ops::Range;

use jolt_syntax::{Element, ElementKind};
use jolt_ui::advanced_settings::EXTEND_SELECTION_TO_BLANKS;
use jolt_ui::words::{CharClass, char_class, hump_at};

use crate::{Document, SmartKeysSettings};

/// `findSentenceRange` looks this far.
const SENTENCE_LIMIT: usize = 1000;

struct Text<'a> {
    doc: &'a Document,
    settings: &'a SmartKeysSettings,
}

/// Smallest first: the ranges of each element around the place, from the innermost.
type Ranges = Vec<Range<usize>>;

fn contains(outer: &Range<usize>, inner: &Range<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// What to select in place of `selection`, for a caret that was at `caret` before the first selection.
pub(crate) fn extended(doc: &Document, caret: usize, selection: Range<usize>, settings: &SmartKeysSettings) -> Range<usize> {
    let mut best = 0..doc.len_chars();
    let offset = Text { doc, settings }.adjusted(caret, &selection);
    for ranges in ranges(doc, offset, &selection, settings) {
        let before = best.clone();
        for range in ranges {
            if contains(&range, &selection) && range != selection && contains(&best, &range) {
                best = range;
            }
        }
        // `processElement` stops at the first element that has one.
        if best != before {
            break;
        }
    }
    best
}

/// The largest that `selection` contains with the caret; none if that is all.
pub(crate) fn shrunk(doc: &Document, caret: usize, selection: Range<usize>, settings: &SmartKeysSettings) -> Option<Range<usize>> {
    let mut best: Option<Range<usize>> = None;
    let empty = caret..caret;
    // `UnSelectWordHandler.doAction` steps back only to a word, and finds nothing at the text's end.
    if caret >= doc.len_chars() {
        return None;
    }
    let text = Text { doc, settings };
    let after_word = caret > 0 && !text.is_word(caret) && text.is_word(caret - 1);
    let caret = caret - usize::from(after_word);
    let after_text = doc.syntax().is_some() && caret > 0 && text.is_space(caret) && !text.is_space(caret - 1);
    for range in ranges(doc, caret - usize::from(after_text), &empty, settings).into_iter().flatten() {
        let has_caret = range.start <= caret && caret <= range.end;
        if contains(&selection, &range) && range != selection && has_caret && best.as_ref().is_none_or(|best| contains(&range, best)) {
            best = Some(range);
        }
    }
    best.filter(|range| !range.is_empty())
}

fn ranges(doc: &Document, offset: usize, selection: &Range<usize>, settings: &SmartKeysSettings) -> Vec<Ranges> {
    let text = Text { doc, settings };
    if doc.len_chars() == 0 {
        return Vec::new();
    }
    let Some(syntax) = doc.syntax() else { return vec![text.plain(offset)] };
    let mut offset = offset.min(doc.len_chars() - 1);
    let mut found = Vec::new();
    let at = |offset: usize, outermost| syntax.elements(doc.rope(), doc.char_to_byte(offset), outermost);
    // White space in a string or a comment is a part of it.
    let literal = |element: &Element| matches!(element.kind, ElementKind::String | ElementKind::Comment);
    let skipped = text.is_space(offset) && !at(offset, false).first().is_some_and(literal);
    if skipped {
        // `canWhiteSpaceBeExpanded`: spaces and tabs around the caret are selected too.
        let blanks = text.blanks(offset);
        if EXTEND_SELECTION_TO_BLANKS.is_on() && !blanks.is_empty() && contains(&blanks, selection) && selection != &blanks {
            found.push(text.whole_lines_or_ends(blanks));
        }
        let Some(next) = (offset..doc.len_chars()).find(|offset| !text.is_space(*offset)) else { return found };
        offset = next;
    }
    let elements = at(offset, skipped);
    for (index, element) in elements.iter().enumerate() {
        let to_chars = |range: &Range<usize>| doc.byte_to_char(range.start)..doc.byte_to_char(range.end);
        let mut ranges = text.of(element, offset, to_chars);
        if index == 0 && element.kind != ElementKind::Comment {
            ranges.extend(text.words(offset));
            // `addClassAttributeRanges`: a class with its hyphens.
            let is_css = syntax.is_css_name(doc.rope(), doc.char_to_byte(offset));
            if let Some(name) = text.word(offset, |c| c == '-').filter(|_| is_css) {
                // `getMinimalTextRangeLength`, which is one less than the name's.
                let least = name.len() - 1;
                ranges.push(name);
                ranges.retain(|range| range.len() >= least || !settings.tags.whole_css_names);
            }
        }
        found.push(ranges);
    }
    found
}

impl Text<'_> {
    fn at(&self, offset: usize) -> Option<char> {
        self.doc.rope().get_char(offset)
    }

    fn is_space(&self, offset: usize) -> bool {
        self.at(offset).is_some_and(char::is_whitespace)
    }

    fn is_blank(&self, offset: usize) -> bool {
        matches!(self.at(offset), Some(' ' | '\t'))
    }

    fn is_break(&self, offset: usize) -> bool {
        matches!(self.at(offset), Some('\n' | '\r'))
    }

    fn is_word(&self, offset: usize) -> bool {
        self.at(offset).is_some_and(|c| char_class(c) == CharClass::Identifier)
    }

    /// `adjustCaretOffset`: the word or the text that ends at the caret.
    fn adjusted(&self, caret: usize, selection: &Range<usize>) -> usize {
        let Some(previous) = caret.checked_sub(1) else { return caret };
        let end = caret >= self.doc.len_chars();
        let at_end = !end && !self.is_word(caret) && self.is_word(previous)
            || (end || self.is_space(caret)) && !self.is_space(previous)
            || selection.end == caret && selection.start < caret;
        if at_end { previous } else { caret }
    }

    /// The spaces and tabs around an offset.
    fn blanks(&self, offset: usize) -> Range<usize> {
        let start = (0..offset).rev().take_while(|at| self.is_blank(*at)).last().unwrap_or(offset);
        let end = (offset..self.doc.len_chars()).find(|at| !self.is_blank(*at)).unwrap_or(self.doc.len_chars());
        start..end
    }

    /// `getExpandedRange`: with the blanks around it and the line break, where it has its lines for itself; and where it
    /// has only one end of them, that end, if not `symmetric`.
    fn expanded(&self, range: &Range<usize>, symmetric: bool) -> Option<Range<usize>> {
        let start = (0..range.start).rev().take_while(|at| self.is_blank(*at)).last().unwrap_or(range.start);
        let at_start = start == 0 || self.is_break(start - 1);
        let end = if range.end > range.start && self.at(range.end - 1) == Some('\n') { range.end - 1 } else { range.end };
        let length = self.doc.len_chars();
        let end = (end..length).find(|at| !self.is_blank(*at)).unwrap_or(length);
        let at_end = end == length || self.is_break(end);
        if !(at_start && at_end) && (symmetric || !at_start && !at_end) {
            return None;
        }
        let after = end + usize::from(self.at(end) == Some('\r'));
        let past = after + usize::from(self.at(after) == Some('\n'));
        Some(if at_start { start } else { range.start }..if at_end { past } else { range.end })
    }

    /// `expandToWholeLine`.
    fn whole_lines(&self, range: Range<usize>, symmetric: bool) -> Ranges {
        let mut ranges = Vec::new();
        if !range.clone().any(|at| self.at(at) == Some('\n')) {
            ranges.push(range.clone());
        }
        ranges.push(self.expanded(&range, symmetric).unwrap_or(range));
        ranges
    }

    /// `ExtendWordSelectionHandlerBase.select`.
    fn whole_lines_or_ends(&self, range: Range<usize>) -> Ranges {
        let ranges = self.whole_lines(range.clone(), true);
        // `ranges.size() == 1`, so only for several lines.
        if ranges == [range.clone()] { self.whole_lines(range, false) } else { ranges }
    }

    /// `expandToWholeLinesWithBlanks`: and with the blank lines after it, or else before it.
    fn with_blank_lines(&self, range: Range<usize>) -> Ranges {
        let mut ranges = self.whole_lines(range.clone(), true);
        let last = ranges.last().cloned().unwrap_or(range);
        let blank = |line: usize| self.doc.line(line).chars().all(|c| matches!(c, ' ' | '\t'));
        let (line, column) = self.doc.position_of(last.end);
        let (first, first_column) = self.doc.position_of(last.start);
        if column != 0 || first_column != 0 {
            return ranges;
        }
        let count = self.doc.line_count();
        let after = (line..count.saturating_sub(1)).take_while(|line| blank(*line)).last().map(|line| self.doc.char_index(line + 1, 0));
        let before = || (0..first).rev().take_while(|line| blank(*line)).last().map(|line| self.doc.char_index(line, 0));
        match after {
            Some(end) => ranges.push(last.start..end),
            None => ranges.extend(before().map(|start| start..last.end)),
        }
        ranges
    }

    /// The hump of a "CamelHumps" word at the offset, and the word.
    fn words(&self, offset: usize) -> Ranges {
        let mut ranges = Vec::new();
        let Some(word) = self.word(offset, |_| false) else { return ranges };
        if self.settings.camel_words {
            let (start, end) = hump_at(|at| self.at(at), word.start, word.end, offset);
            // `getCamelSelectionRange`: not one letter.
            if start + 1 < end {
                ranges.push(start..end);
            }
        }
        ranges.push(word);
        ranges
    }

    fn word(&self, offset: usize, also: impl Fn(char) -> bool) -> Option<Range<usize>> {
        let part = |at: usize| self.is_word(at) || self.at(at).is_some_and(&also);
        let offset = if !part(offset) && offset > 0 && part(offset - 1) { offset - 1 } else { offset };
        if !part(offset) {
            return None;
        }
        let start = (0..offset).rev().take_while(|at| part(*at)).last().unwrap_or(offset);
        Some(start..(offset..self.doc.len_chars()).find(|at| !part(*at)).unwrap_or(self.doc.len_chars()))
    }

    /// What is between white space around the offset.
    fn unspaced(&self, offset: usize, within: &Range<usize>) -> Range<usize> {
        let start = (within.start..offset).rev().take_while(|at| !self.is_space(*at)).last().unwrap_or(offset);
        start..(offset..within.end).find(|at| self.is_space(*at)).unwrap_or(within.end)
    }

    fn of(&self, element: &Element, offset: usize, to_chars: impl Fn(&Range<usize>) -> Range<usize>) -> Ranges {
        let range = to_chars(&element.range);
        let inner = element.inner.as_ref().map(&to_chars);
        let run = element.run.as_ref().map(&to_chars);
        let mut ranges: Ranges = element.parts.iter().map(&to_chars).collect();
        ranges.extend(match element.kind {
            ElementKind::Token => {
                // `JavaTokenSelectioner`.
                let skipped = range.is_empty() || matches!(self.at(range.start), Some(';' | '('));
                if skipped { Vec::new() } else { self.whole_lines_or_ends(range) }
            }
            ElementKind::List => inner.into_iter().collect(),
            ElementKind::Block => {
                let mut ranges = vec![range];
                ranges.extend(inner.into_iter().flat_map(|inner| self.with_blank_lines(inner)));
                ranges
            }
            ElementKind::Declaration => {
                // `WordSelectioner` comes first, with the comments.
                let mut ranges = self.whole_lines_or_ends(run.clone().unwrap_or(range.clone()));
                ranges.push(range.clone());
                ranges.extend(self.with_blank_lines(range));
                if let Some(run) = run {
                    ranges.push(run.clone());
                    ranges.extend(self.with_blank_lines(run));
                }
                ranges
            }
            ElementKind::Field => {
                let mut ranges = self.whole_lines_or_ends(run.unwrap_or(range.clone()));
                ranges.extend(self.whole_lines(range, true));
                ranges
            }
            ElementKind::Comment => {
                // In the order of the selectioners, as for plain text.
                let mut ranges = self.natural(&range, offset);
                ranges.extend(self.whole_lines_or_ends(range.clone()));
                ranges.extend(self.words(offset));
                ranges.extend(run.into_iter().flat_map(|run| self.whole_lines(run, true)));
                ranges.extend(self.block_comment_text(&range));
                ranges.extend(self.doc_comment_text(&range));
                ranges
            }
            ElementKind::String => {
                let mut ranges: Ranges = self.quoted(&range).into_iter().collect();
                ranges.extend(self.whole_lines_or_ends(range));
                ranges
            }
            ElementKind::Text => {
                let token = inner.into_iter().flat_map(|within| self.whole_lines_or_ends(self.unspaced(offset, &within)));
                // `XmlLineSelectioner`: the line, if there is only text on it.
                let line = self.doc.position_of(offset).0;
                let line = self.doc.char_index(line, 0)..self.doc.char_index(line, self.doc.line_len(line));
                token.chain(run.filter(|run| contains(run, &line)).map(|_| line)).collect()
            }
            ElementKind::Other => self.whole_lines_or_ends(range),
        });
        ranges.extend(element.branches.iter().map(&to_chars).flat_map(|branch| self.whole_lines(branch, false)));
        ranges.extend(element.group.as_ref().map(&to_chars).into_iter().flat_map(|group| self.whole_lines(group, true)));
        ranges
    }

    /// `BlockCommentSelectioner`.
    fn block_comment_text(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let (prefix, suffix) = self.doc.syntax()?.language().typing().block_comment?;
        let text = self.doc.text(range.start, range.end);
        let inside = text.strip_prefix(prefix)?.strip_suffix(suffix)?;
        // Not a doc comment, whose own signs would stay in.
        let start = range.start + prefix.chars().count();
        (!inside.starts_with('*')).then(|| start..start + inside.chars().count())
    }

    /// `DocCommentSelectioner`: the lines with text, with the asterisks before it.
    fn doc_comment_text(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let text: Vec<char> = self.doc.text(range.start, range.end).chars().collect();
        let end = text.len().checked_sub(2).filter(|end| *end > 3 && text[..3] == ['/', '*', '*'] && text[*end..] == ['*', '/'])?;
        let filler = |c: &char| matches!(c, ' ' | '*' | '\n' | '\t' | '\r');
        let first = (3..end).find(|at| !filler(&text[*at]))?;
        let last = (3..end).rfind(|at| !filler(&text[*at]))?;
        let start = (0..first).rev().take_while(|at| matches!(text[*at], '*' | ' ' | '\t')).last().unwrap_or(first);
        let end = (last..end).find(|at| matches!(text[*at], '\n' | '\r')).unwrap_or(end);
        Some(range.start + start..range.start + end)
    }

    /// `getContentRange`: a string without its quotes and what comes before them.
    fn quoted(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let text: Vec<char> = self.doc.text(range.start, range.end).chars().collect();
        let open = text.iter().position(|c| matches!(c, '"' | '\'' | '`'))?;
        let quote = text[open];
        let hashes = text[..open].iter().filter(|c| **c == '#').count();
        let count = text[open..].iter().take_while(|c| **c == quote).count();
        // Three quotes, unless they are an empty string's.
        let count = if count >= 3 { 3 } else { 1 };
        let (mut start, mut end) = (open + count, text.len().checked_sub(count + hashes)?);
        if start >= end || text[end] != quote {
            return None;
        }
        if count == 3 {
            // Not the line break after the quotes, nor the last line's indentation.
            let content = (start..end).find(|at| !matches!(text[*at], ' ' | '\t' | '\r')).filter(|at| text[*at] == '\n');
            start = content.map_or(start, |at| at + 1);
            end = (start..end).rfind(|at| text[*at] == '\n' || !text[*at].is_whitespace()).map_or(end, |at| at + 1);
        }
        Some(range.start + start..range.start + end)
    }

    /// Plain text is one element.
    fn plain(&self, offset: usize) -> Ranges {
        let all = 0..self.doc.len_chars();
        // In the order of the selectioners: of ranges of which none is in the other the first is taken.
        let line = self.doc.position_of(offset).0;
        let mut ranges = vec![self.doc.char_index(line, 0)..self.doc.char_index(line, self.doc.line_len(line))];
        ranges.extend(self.natural(&all, offset));
        let blanks = self.blanks(offset);
        if self.is_blank(offset) || offset > 0 && self.is_blank(offset - 1) {
            ranges.extend(self.whole_lines_or_ends(blanks));
        }
        ranges.extend(self.words(offset));
        ranges
    }

    /// `NaturalLanguageTextSelectioner`: words with apostrophes and dashes, what is in brackets, sentences and paragraphs.
    fn natural(&self, element: &Range<usize>, offset: usize) -> Ranges {
        let mut ranges: Ranges = Vec::new();
        ranges.extend(self.word(offset, |c| c == '\''));
        ranges.extend(self.word(offset, |c| matches!(c, '\'' | '-')));
        let mut found: Ranges = Vec::new();
        while let Some(next) = self.next_natural(element, found.last().unwrap_or(&(offset..offset))) {
            // One that was there before would come again and again.
            if found.last().is_some_and(|last| contains(last, &next)) || found.contains(&next) {
                break;
            }
            found.push(next);
        }
        ranges.extend(found);
        ranges
    }

    fn next_natural(&self, element: &Range<usize>, selected: &Range<usize>) -> Option<Range<usize>> {
        if selected.start <= element.start || selected.end >= element.end {
            return None;
        }
        let mut best = self.sentence(element, selected)?;
        for (open, close) in [('"', '"'), ('(', ')'), ('<', '>'), ('[', ']')] {
            if let Some(inside) = self.bracketed(&best, selected, open, close).filter(|inside| contains(&best, inside)) {
                best = inside;
            }
        }
        let natural = |at: &usize| {
            self.at(*at).is_some_and(|c| {
                c.is_whitespace()
                    || c.is_alphanumeric()
                    || matches!(
                        c,
                        '(' | ')' | '.' | ',' | ':' | ';' | '!' | '?' | '$' | '@' | '%' | '"' | '\'' | '<' | '>' | '[' | ']' | '_'
                    )
            })
        };
        if !(best.start..selected.start).chain(selected.end..best.end).all(|at| natural(&at)) {
            return None;
        }
        let paragraph = self.paragraph(element, selected);
        Some(if best == *selected || !contains(&paragraph, &best) { paragraph } else { best })
    }

    fn ends_sentence(&self, element: &Range<usize>, at: usize) -> bool {
        matches!(self.at(at), Some('.' | '!' | '?')) && (at + 1 == element.end || self.is_space(at + 1))
    }

    /// `findSentenceRange`.
    fn sentence(&self, element: &Range<usize>, selected: &Range<usize>) -> Option<Range<usize>> {
        let natural = |c: char| c.is_whitespace() || c.is_alphanumeric() || "().,:;!?$@%\"'<>[]_".contains(c);
        let mut start = selected.start;
        while start > element.start {
            if selected.start - start > SENTENCE_LIMIT {
                return None;
            }
            if self.ends_sentence(element, start - 1) || !self.at(start - 1).is_some_and(natural) {
                break;
            }
            start -= 1;
        }
        let mut end = selected.end.saturating_sub(1).max(element.start);
        while end < element.end {
            end += 1;
            if end > selected.end + SENTENCE_LIMIT {
                return None;
            }
            if self.ends_sentence(element, end - 1) {
                break;
            }
        }
        while start < end && self.is_space(start) {
            start += 1;
        }
        Some(start..end)
    }

    /// `findCustomRange`: what is between two signs around the selection, then with them.
    fn bracketed(&self, within: &Range<usize>, selected: &Range<usize>, open: char, close: char) -> Option<Range<usize>> {
        let before = (within.start..=selected.start).rev().find(|at| self.at(*at) == Some(open))?;
        let after = (selected.end..within.end).find(|at| self.at(*at) == Some(close))?;
        if (before + 1..selected.start).any(|at| self.at(at) == Some(close)) || (selected.end..after).any(|at| self.at(at) == Some(open)) {
            return None;
        }
        Some(if before + 1 < selected.start || after > selected.end { before + 1..after } else { before..after + 1 })
    }

    /// `findParagraphRange`: up to two line breaks one after the other; from the last paragraph, and between more than two, everything.
    fn paragraph(&self, element: &Range<usize>, selected: &Range<usize>) -> Range<usize> {
        // Where a line ends that an empty one with a break of its own follows.
        let two_breaks = |line: usize| {
            let end = self.doc.char_index(line, self.doc.line_len(line));
            let is_there = line + 2 < self.doc.line_count() && self.doc.line_len(line + 1) == 0;
            (is_there && end >= element.start && end + 2 <= element.end).then_some(end)
        };
        let (first, last) = (self.doc.position_of(selected.start).0, self.doc.position_of(selected.end).0);
        let Some(end) = (last..self.doc.line_count()).find_map(two_breaks) else { return element.clone() };
        match (0..=first).rev().find_map(|line| two_breaks(line).filter(|at| *at <= selected.start)) {
            Some(start) if start >= end => element.clone(),
            Some(start) => start + 2..end.max(start + 2),
            None => element.start..end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is selected step by step from the bar on, until it is everything; each has to shrink back.
    fn humps() -> SmartKeysSettings {
        SmartKeysSettings { camel_words: true, ..Default::default() }
    }

    fn steps(name: &str, text: &str) -> Vec<String> {
        let caret = text.find('|').unwrap();
        let mut doc = Document::from_text(&text.replacen('|', "", 1));
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        let mut selection = caret..caret;
        let mut found = Vec::new();
        while selection != (0..doc.len_chars()) {
            let next = extended(&doc, caret, selection.clone(), &humps());
            assert!(contains(&next, &selection) && next != selection);
            selection = next;
            found.push(doc.text(selection.start, selection.end));
        }
        found.pop();
        found
    }

    /// The blanks around a caret, which the reference takes first, or leaves out.
    #[test]
    fn blanks_can_be_left_out() {
        let mut doc = Document::from_text("{\n  \"a\":    1,\n    \"bc\": [2,   3]   \n}\n");
        doc.set_language(jolt_util::machine_path::MachinePath::new("a.json"));
        doc.parse(None);
        for (caret, blanks) in [(2, 2..4), (3, 2..4), (10, 8..12), (11, 8..12), (15, 15..19), (17, 15..19), (29, 28..31), (34, 33..36)] {
            let steps = |is_on| {
                jolt_ui::advanced_settings::load([(EXTEND_SELECTION_TO_BLANKS.id, is_on)]);
                let next = |selection: &Range<usize>| extended(&doc, caret, selection.clone(), &SmartKeysSettings::default());
                let steps = std::iter::successors(Some(next(&(caret..caret))), |last| Some(next(last)).filter(|next| next != last));
                steps.collect::<Vec<_>>()
            };
            let (with, without) = (steps("true"), steps("false"));
            assert_eq!((&with[0], &with[1..]), (&blanks, &without[..]), "at {caret}");
        }
        jolt_ui::advanced_settings::load([]);
    }

    /// The reference's steps for a caret at `caret`, as `START-END`, in texts with empty lines and signs around the caret.
    #[test]
    fn plain_text_grows_as_in_the_reference() {
        let lines = "\n\n\n\n        line 1\nline 2\nline 3\n";
        let sentences = "one two. Three four!\n\nFive (six \"seven\" eight) nine?\nTen\n";
        for (text, caret, steps) in [
            // One that found the empty selection again and again.
            (lines, 1, "0-33"),
            (lines, 4, "4-12 4-18 0-33"),
            (lines, 33, "0-33"),
            (sentences, 32, "32-33 32-39 28-45 27-46 22-52 0-57"),
            (sentences, 57, "0-57"),
            ("a\n\n\nb. c\n\n", 2, "0-6 0-10"),
            ("a\n\n\nb. c\n\n", 3, "0-10"),
            (". ] !?!word", 2, "2-11 0-11"),
        ] {
            let mut doc = Document::from_text(text);
            doc.set_language(jolt_util::machine_path::MachinePath::new("a.txt"));
            let mut selection = caret..caret;
            let mut found = Vec::new();
            while selection != (0..doc.len_chars()) {
                selection = extended(&doc, caret, selection.clone(), &SmartKeysSettings::default());
                found.push(format!("{}-{}", selection.start, selection.end));
            }
            assert_eq!(found.join(" "), steps, "{text:?} at {caret}");
        }
    }

    #[test]
    fn grows_through_the_syntax() {
        assert_eq!(
            steps("a.rs", "fn f() {\n    let a = g(fooB|ar, \"b\");\n    h();\n\n    i();\n}\n\nfn j() {}\n"),
            [
                "Bar",
                "fooBar",
                "fooBar, \"b\"",
                "g(fooBar, \"b\")",
                "let a = g(fooBar, \"b\");",
                "    let a = g(fooBar, \"b\");\n",
                "    let a = g(fooBar, \"b\");\n    h();\n",
                "    let a = g(fooBar, \"b\");\n    h();\n\n    i();\n",
                "{\n    let a = g(fooBar, \"b\");\n    h();\n\n    i();\n}",
                "fn f() {\n    let a = g(fooBar, \"b\");\n    h();\n\n    i();\n}",
                "fn f() {\n    let a = g(fooBar, \"b\");\n    h();\n\n    i();\n}\n",
                "fn f() {\n    let a = g(fooBar, \"b\");\n    h();\n\n    i();\n}\n\n",
            ]
        );
        assert_eq!(steps("a.py", "x = 'a b|c'\ny = 1\n")[..4], ["bc", "a bc", "'a bc'", "x = 'a bc'"]);
        assert_eq!(steps("a.rs", "const A: &str = r#\"a b|\"#;\n")[..3], ["b", "a b", "r#\"a b\"#"]);
    }

    #[test]
    fn grows_through_prose() {
        assert_eq!(
            steps("a.txt", "One. It's (a ne|w) day! Yes.\n\nTwo.\n"),
            ["new", "a new", "(a new)", "It's (a new) day!", "One. It's (a new) day! Yes."]
        );
        assert_eq!(steps("a.java", "class A {\n    // One t|wo. Three.\n    int a;\n}\n")[..2], ["two", "One two."]);
    }

    #[test]
    fn grows_through_other_languages() {
        let first = |name, text, count| steps(name, text).into_iter().take(count).collect::<Vec<_>>();
        assert_eq!(
            first("a.rs", "use std::collections::Has|hMap;\n", 4)[1..],
            ["HashMap", "collections::HashMap", "std::collections::HashMap"]
        );
        assert_eq!(first("a.rs", "fn f() { self.b.c(|1).d() }\n", 4), ["1", "c(1)", "self.b.c(1)", "self.b.c(1).d"]);
        assert_eq!(
            first("a.rs", "fn f() {\n    if a { b| } else if c { d } else { e }\n}\n", 4)[1..],
            ["{ b }", "if a { b }", "if a { b } else if c { d } else { e }"]
        );
        assert_eq!(
            first("a.rs", "struct A {\n    /// One.\n    pub a|b: u8,\n    c: u8,\n}\n", 3)[1..],
            ["pub ab: u8", "    /// One.\n    pub ab: u8"]
        );
        assert_eq!(first("a.ts", "a = `b${c|}d`;\n", 4), ["c", "${c}", "b${c}d", "`b${c}d`"]);
        assert_eq!(first("a.json", "{ \"a\": [1, \"c d|\"] }\n", 5), ["d", "c d", "\"c d\"", "1, \"c d\"", "[1, \"c d\"]"]);
        assert_eq!(first("a.html", "<p class=\"a b|\">Hi</p>\n", 5)[2..], ["\"a b\"", "class=\"a b\"", "<p class=\"a b\">"]);
    }

    #[test]
    fn shrinks_the_same_way() {
        let mut doc = Document::from_text("fn f() { g(ab); }\n");
        doc.set_language(jolt_util::machine_path::MachinePath::new("a.rs"));
        doc.parse(None);
        assert_eq!(shrunk(&doc, 12, 9..15, &humps()), Some(9..14));
        assert_eq!(shrunk(&doc, 12, 9..14, &humps()), Some(11..13));
        assert_eq!(shrunk(&doc, 12, 11..13, &humps()), None);
    }

    /// Checked against the reference, as the rest of this file's HTML and XML.
    #[test]
    fn grows_through_tags() {
        let first = |name: &str, text: &str, count: usize| steps(name, text)[..count].to_vec();
        let text = "<div>\n  a foo.b|ar-baz, qux &amp; more\n\n  other text\n</div>\n";
        let content = "\n  a foo.bar-baz, qux &amp; more\n\n  other text\n";
        let line = "  a foo.bar-baz, qux &amp; more";
        assert_eq!(first("a.html", text, 4), ["bar", "foo.bar-baz,", line, content]);
        assert_eq!(first("a.xml", text, 3), ["bar", line, content]);
        let text = "<div>\n  <a class=\"foo-b|ar b\">x</a>\n</div>\n";
        let tag = "<a class=\"foo-bar b\">";
        let rest = [&format!("{tag}x</a>"), &format!("  {tag}x</a>\n"), &format!("\n  {tag}x</a>\n")].map(|text| text.to_string());
        let start = ["foo-bar", "foo-bar b", "\"foo-bar b\"", "class=\"foo-bar b\"", tag].map(str::to_string);
        assert_eq!(first("a.html", text, 8), [&start[..], &rest[..]].concat());
        assert_eq!(first("a.html", "<div>|</div>\n<p></p>\n", 2), ["<div>", "<div></div>"]);
        assert_eq!(first("a.xml", "<a>\n  <!-- 1 -->\n  <b>c|</b>\n</a>\n", 4)[3], "  <!-- 1 -->\n  <b>c</b>\n");
    }
}
