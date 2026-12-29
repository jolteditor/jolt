// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedParenImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/TypedQuoteImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SimpleTokenSetQuoteHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SelectionQuotingTypedHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/BackspaceHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/SmartIndentingBackspaceHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/EnterHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/enter/EnterAfterUnmatchedBraceHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/enter/EnterBetweenBracesFinalHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/enter/EnterInBlockCommentHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/enter/EnterInLineCommentHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BraceMatchingUtil.java
// - platform/lang-impl/src/com/intellij/psi/impl/source/codeStyle/lineIndent/JavaLikeLangLineIndentProvider.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/JavaTypedHandlerBase.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/highlighting/JavaBraceMatcher.java
// - xml/xml-common/src/com/intellij/codeInsight/editorActions/EnterBetweenXmlTagsHandler.java

//! What typing, Enter and Backspace do beyond their own character: brackets and quotes in pairs, indentation, comments.
//!
//! IntelliJ asks each language's lexer and formatter. Here one set of rules, `JavaLikeLangLineIndentProvider`'s, works for all
//! of them on the brackets outside strings and comments, which the syntax tree tells.

mod changed;
mod going_on;
mod json;
mod markdown;
pub(crate) mod markdown_pasting;
mod markdown_tables;
mod plain_text;
mod tags;
mod words;
mod yaml;
mod yaml_pasting;

pub(crate) use json::with_commas;
pub(crate) use markdown::{indented_items, line_after_removed, renumbered, starts_item};
pub(crate) use markdown_pasting::text_indents;
pub(crate) use markdown_tables::next_cell;

use changed::Changed;

use std::ops::Range;

use jolt_syntax::{Literal, Typing};

use crate::Document;
use crate::line_actions::{blanks, visual_column};
use crate::settings::{SmartBackspace, SmartKeysSettings};

/// Brackets are matched this many characters before and after the caret.
const REACH: usize = 128 * 1024;
/// Lines looked at to find the indentation in use.
const SAMPLED_LINES: usize = 1000;

/// A replacement, and what the caret does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
    /// The caret and the selection's other end, in characters from the range's start.
    pub caret: usize,
    pub anchor: Option<usize>,
    /// It ended with a bracket or quote of its own accord, which Tab goes past (`TabOutScopesTracker`).
    pub closes: bool,
    /// How many characters follow the bracket or quote that closes.
    pub after: usize,
    /// It brought quotes that the user may type too (`QUOTE_INSERTED_AT`).
    pub quotes: bool,
    /// It ended with a blank that the user may type too (`myWhitespaceAdded`).
    pub spaced: bool,
    /// It broke the line in a table's cell, which a second Enter takes back (`firstEnterPosition`).
    pub breaks: bool,
}

impl Edit {
    pub(crate) fn new(range: Range<usize>, text: String, caret: usize) -> Self {
        Self { range, text, caret, anchor: None, closes: false, after: 0, quotes: false, spaced: false, breaks: false }
    }
}

/// A text around a caret as the rules see it.
pub(crate) struct Code<'a> {
    document: &'a Document,
    /// The text whose indentation tells the style.
    style_of: &'a Document,
    typing: Option<Typing>,
    settings: SmartKeysSettings,
    literals: Vec<(Range<usize>, Literal)>,
    /// The brackets outside strings and comments, in order.
    brackets: Vec<(usize, char)>,
}

fn closer(opener: char) -> Option<char> {
    Some(match opener {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => return None,
    })
}

fn opener(closer: char) -> Option<char> {
    Some(match closer {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return None,
    })
}

/// Whether the closing bracket at `caret` goes with the opening one before it: not if another one would then open it.
fn is_pair_to_delete(mut brackets: Vec<(usize, char)>, caret: usize, closing: char) -> bool {
    let Ok(index) = brackets.binary_search_by_key(&(caret - 1), |(at, _)| *at) else { return false };
    if brackets.get(index + 1) != Some(&(caret, closing)) {
        return false;
    }
    brackets.remove(index);
    rightmost_closing(&brackets, index, closing).is_some_and(|last| opening_index(&brackets, last).is_none())
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'' | '`')
}

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// `matchBrace` forward, for strict languages: whether the bracket at `index` has its closing one.
fn is_matched(brackets: &[(usize, char)], index: usize) -> bool {
    closing_index(brackets, index).is_some()
}

fn closing_index(brackets: &[(usize, char)], index: usize) -> Option<usize> {
    let mut expected = Vec::new();
    for (at, (_, bracket)) in brackets.iter().enumerate().skip(index) {
        if let Some(closer) = closer(*bracket) {
            expected.push(closer);
        } else if expected.pop() != Some(*bracket) {
            return None;
        } else if expected.is_empty() {
            return Some(at);
        }
    }
    None
}

fn opening_index(brackets: &[(usize, char)], index: usize) -> Option<usize> {
    let mut expected = Vec::new();
    for (at, (_, bracket)) in brackets.iter().enumerate().take(index + 1).rev() {
        if let Some(opener) = opener(*bracket) {
            expected.push(opener);
        } else if expected.pop() != Some(*bracket) {
            return None;
        } else if expected.is_empty() {
            return Some(at);
        }
    }
    None
}

/// `findLeftmostLParen` from the bracket before `end`: the outermost of the open `target`s right around.
fn leftmost_open(brackets: &[(usize, char)], end: usize, target: char) -> Option<usize> {
    let (mut last, mut expected) = (None, Vec::new());
    for (at, (_, bracket)) in brackets.iter().enumerate().take(end).rev() {
        match opener(*bracket) {
            Some(opener) => expected.push(opener),
            None => match expected.pop() {
                Some(expected) if expected == *bracket => {}
                None if *bracket == target => last = Some(at),
                _ => break,
            },
        }
    }
    last
}

/// `findRightmostRParen` from the bracket at `start`.
fn rightmost_closing(brackets: &[(usize, char)], start: usize, target: char) -> Option<usize> {
    let (mut last, mut expected) = (None, Vec::new());
    for (at, (_, bracket)) in brackets.iter().enumerate().skip(start) {
        match closer(*bracket) {
            Some(closer) => expected.push(closer),
            None => match expected.pop() {
                Some(expected) if expected == *bracket => {}
                None if *bracket == target => last = Some(at),
                _ => break,
            },
        }
    }
    last
}

/// The columns of a level and whether it is a tab: as asked for the file, else as most of the text has it, else the
/// language's (`CodeStyleSettings.getIndentOptionsByFile`).
pub(crate) fn indent_style(document: &Document, typing: Option<Typing>) -> (usize, bool) {
    let asked = document.code_style();
    let own = (typing.map_or(crate::editor::TAB_SIZE, |typing| typing.indent), typing.is_some_and(|typing| typing.tabs));
    let known = asked.tabs.is_some() && (asked.indent_size.is_some() || asked.tabs == Some(true));
    let (size, tabs) = if known || !asked.detects_indents { own } else { found_indents(document, own) };
    let tabs = asked.tabs.unwrap_or(tabs);
    (asked.indent_size.unwrap_or(if tabs { document.tab_size() } else { size }), tabs)
}

/// How the lines of a text are indented, in columns.
pub(crate) struct IndentStyle {
    pub level: usize,
    pub tabs: bool,
    /// How wide a tab is.
    pub tab: usize,
    pub continuation: usize,
}

impl IndentStyle {
    pub fn of(document: &Document, typing: Option<Typing>) -> Self {
        let (level, tabs) = indent_style(document, typing);
        let continuation = document.code_style().continuation;
        // `IndentOptionsAdjusterImpl`: with other spaces than usual it stays; with tabs it goes along.
        let continuation = continuation.unwrap_or_else(|| match typing {
            Some(typing) if typing.continuation > 1 && !tabs => typing.indent * typing.continuation,
            _ => level * typing.map_or(1, |typing| typing.continuation),
        });
        Self { level, tabs, tab: document.tab_size(), continuation }
    }

    /// Blanks for so many columns more.
    pub fn deeper(&self, indent: &str, columns: usize) -> String {
        blanks(visual_column(indent, self.tab) + columns, self.tabs, self.tab)
    }
}

/// What most of the text has (in place of `DetectableIndentOptionsProvider`), else what is given.
pub(crate) fn found_indents(document: &Document, (default, default_tabs): (usize, bool)) -> (usize, bool) {
    let (mut tabs, mut spaces, mut steps) = (0, 0, [0; 9]);
    let mut before = 0;
    for line in document.rope().lines().take(SAMPLED_LINES) {
        let width = line.chars().take_while(|c| *c == ' ').count();
        match line.get_char(width) {
            None | Some('\n' | '\r') => continue,
            Some('\t') if width == 0 => tabs += 1,
            // A comment's asterisks stand one column in.
            Some('*') => continue,
            _ if width > 0 => {
                spaces += 1;
                if width > before && width - before < steps.len() {
                    steps[width - before] += 1;
                }
            }
            _ => {}
        }
        before = width;
    }
    // One long step is a continuation rather than a level.
    let most =
        (2..steps.len()).max_by_key(|step| (steps[*step], *step == default)).filter(|step| steps[*step] > usize::from(*step > default));
    let uses_tabs = if tabs == spaces { default_tabs } else { tabs > spaces };
    (most.unwrap_or(default), uses_tabs)
}

impl<'a> Code<'a> {
    pub fn new(document: &'a Document, carets: Range<usize>, settings: SmartKeysSettings) -> Self {
        let typing = document.syntax().map(|syntax| syntax.language().typing());
        let reach = carets.start.saturating_sub(REACH)..(carets.end + REACH).min(document.len_chars());
        let literals = document.literals(reach.clone());
        let mut brackets = Vec::new();
        if typing.is_some() {
            let is_yaml = document.syntax().is_some_and(|syntax| syntax.language().name == "yaml");
            // Brackets in a page's text are only signs.
            let scripts = document.syntax().filter(|syntax| syntax.language().is_markup()).map(|syntax| syntax.scripts());
            let is_code = |at: usize| {
                let byte = || document.rope().char_to_byte(at);
                scripts.as_ref().is_none_or(|scripts| scripts.iter().any(|script| script.contains(&byte())))
            };
            let mut literals = literals.iter().peekable();
            for (index, character) in document.rope().chars_at(reach.start).take(reach.len()).enumerate() {
                if !matches!(character, '(' | ')' | '[' | ']' | '{' | '}') || is_yaml && matches!(character, '(' | ')') {
                    continue;
                }
                let at = reach.start + index;
                while literals.next_if(|(literal, _)| literal.end <= at).is_some() {}
                if literals.peek().is_none_or(|(literal, _)| at < literal.start) && is_code(at) {
                    brackets.push((at, character));
                }
            }
        }
        Self { document, style_of: document, typing, settings, literals, brackets }
    }

    /// Indents in the style of another text: the one before a change.
    pub fn styled_as(self, style_of: &'a Document) -> Self {
        Self { style_of, ..self }
    }

    fn at(&self, offset: usize) -> Option<char> {
        self.document.rope().get_char(offset)
    }

    fn before(&self, offset: usize) -> Option<char> {
        self.at(offset.checked_sub(1)?)
    }

    fn line_start(&self, offset: usize) -> usize {
        let rope = self.document.rope();
        rope.line_to_char(rope.char_to_line(offset))
    }

    fn line_end_offset(&self, offset: usize) -> usize {
        let (line, _) = self.document.position_of(offset);
        self.document.char_index(line, self.document.line_len(line))
    }

    fn skip_blanks(&self, mut offset: usize) -> usize {
        while self.at(offset).is_some_and(is_blank) {
            offset += 1;
        }
        offset
    }

    fn skip_blanks_back(&self, mut offset: usize) -> usize {
        while self.before(offset).is_some_and(is_blank) {
            offset -= 1;
        }
        offset
    }

    /// The start of the line `offset` is on. What a string over several lines ends in counts to the line it starts in.
    fn whole_line_start(&self, offset: usize) -> usize {
        let mut start = self.line_start(offset);
        while let Some((literal, _)) =
            self.literals.iter().find(|(literal, kind)| *kind == Literal::String && literal.start < start && start < literal.end)
            && literal.end <= offset
        {
            start = self.line_start(literal.start);
        }
        start
    }

    /// The blanks the line of `offset` starts with.
    fn line_indent(&self, offset: usize) -> String {
        let start = self.whole_line_start(offset);
        self.document.text(start, self.skip_blanks(start))
    }

    /// The string or comment around a place between two characters.
    fn literal_around(&self, offset: usize) -> Option<&(Range<usize>, Literal)> {
        let inside = |(literal, kind): &&(Range<usize>, Literal)| {
            literal.start < offset
                && (offset < literal.end || offset == literal.end && *kind == Literal::Comment && self.is_line_comment(literal))
        };
        self.literals.iter().find(inside)
    }

    pub fn is_in_literal(&self, offset: usize) -> bool {
        self.literal_around(offset).is_some()
    }

    /// The quote of a string on one line that can be broken in two, and what comes between the end of the one half and
    /// the start of the other's text.
    fn string_breaker(&self, literal: &Range<usize>) -> Option<(char, String)> {
        let start = self.line_start(literal.start);
        let quote = self.at(literal.start).filter(|quote| matches!(quote, '"' | '\''))?;
        let joined = self.typing?.string_break?;
        if literal.len() < 2 || self.line_start(literal.end) != start || self.at(literal.end - 1) != Some(quote) {
            return None;
        }
        let goes_on = self.skip_blanks(start) == literal.start;
        let indent = if goes_on { self.line_indent(start) } else { self.continued(&self.statement_indent(literal.start)) };
        Some((quote, format!("{joined}\n{indent}{quote}")))
    }

    /// [`Self::string_breaker`] of the string whose text a range is in.
    pub fn string_text(&self, range: &Range<usize>) -> Option<(char, String)> {
        let inside = |(literal, _): &&(Range<usize>, Literal)| literal.start < range.start && range.end < literal.end;
        let (literal, kind) = self.literals.iter().find(inside)?;
        (*kind == Literal::String).then(|| self.string_breaker(literal))?
    }

    /// Whether `offset` is in a string or a block comment, whose lines are as they are.
    pub fn is_in_fixed_text(&self, offset: usize) -> bool {
        self.literal_around(offset).is_some_and(|(literal, kind)| *kind == Literal::String || !self.is_line_comment(literal))
    }

    /// `LineCommentCopyPastePreProcessor`: text pasted on a line that is a comment goes on as one.
    pub fn pasted_in_comment(&self, offset: usize, text: &str) -> Option<String> {
        if self.line_end_offset(offset) == offset && text.starts_with('\n') {
            return None;
        }
        let typing = self.typing?;
        let start = self.skip_blanks(self.line_start(offset));
        let comment = self.document.text(start, self.line_end_offset(offset));
        let prefix = typing.line_comments.iter().find(|prefix| comment.starts_with(**prefix))?;
        if offset < start + prefix.chars().count() || self.literals.iter().any(|(literal, _)| literal.start < start && start < literal.end)
        {
            return None;
        }
        let space = if typing.comment_indented { " " } else { "" };
        Some(text.trim_end_matches('\n').replace('\n', &format!("\n{}{prefix}{space}", self.line_indent(start))))
    }

    /// The indentation of pasted text that starts a line at `offset`, which has `own` before it.
    pub fn indent_of_pasted(&self, offset: usize, own: &str) -> String {
        // Where the indentation tells the blocks, the caret tells the block.
        if self.typing.is_some_and(|typing| typing.colon_blocks) && !own.is_empty() {
            return own.to_owned();
        }
        let start = self.skip_blanks(offset);
        let previous = self.last_code_before(self.line_start(offset));
        self.indent_by_signs(previous, self.at(start), start).unwrap_or_else(|| match previous {
            Some(previous) if own.is_empty() => self.line_indent(previous),
            _ => own.to_owned(),
        })
    }

    fn is_line_comment(&self, literal: &Range<usize>) -> bool {
        let Some(typing) = self.typing else { return false };
        let start = self.document.text(literal.start, (literal.start + 4).min(literal.end));
        !typing.block_comment.is_some_and(|(prefix, _)| start.starts_with(prefix))
            && typing.line_comments.iter().any(|prefix| start.starts_with(prefix))
    }

    fn bracket_at(&self, offset: usize) -> Option<usize> {
        self.brackets.binary_search_by_key(&offset, |(at, _)| *at).ok()
    }

    /// The index of the first bracket at `offset` or after it.
    fn brackets_before(&self, offset: usize) -> usize {
        self.brackets.partition_point(|(at, _)| *at < offset)
    }

    /// What typing a character over `selection` does, if not only that. `forward`: the caret is at the selection's end.
    pub fn typed(&self, selection: Range<usize>, forward: bool, character: char) -> Option<Edit> {
        if self.is_json() {
            return self.typed_in_json(&selection, forward, character).or_else(|| self.typed_here(selection, forward, character));
        }
        if self.is_markdown() {
            return self.typed_in_markdown(selection, forward, character);
        }
        self.typed_here(selection, forward, character)
    }

    fn typed_here(&self, selection: Range<usize>, forward: bool, character: char) -> Option<Edit> {
        if selection.len() == 1
            && let Some(edit) = self.replace_quotes(&selection, character)
        {
            return Some(edit);
        }
        if !selection.is_empty()
            && let Some(edit) = self.surround(&selection, forward, character)
        {
            return Some(edit);
        }
        let caret = selection.start;
        if self.document.syntax().is_none() {
            return self.quote_in_plain_text(selection, character);
        }
        self.typing?;
        if selection.is_empty()
            && let Some(edit) = self.typed_in_tags(caret, character)
        {
            return Some(edit);
        }
        if self.is_in_markup(caret) {
            return None;
        }
        if self.is_yaml() {
            let goes_past = || self.at(caret) == Some(character) || self.literal_around(caret).is_some();
            match character {
                ' ' if selection.is_empty() => return self.space_after_hyphen(caret),
                '(' | ')' => return None,
                '[' | '{' if !self.starts_in_yaml(caret) => return None,
                _ if is_quote(character) && !goes_past() && !self.starts_in_yaml(caret) => return None,
                _ => {}
            }
        }
        if selection.is_empty()
            && let Some(line) = self.closed_by_word(caret, character)
        {
            let place = line.chars().count();
            return Some(Edit::new(self.line_start(caret)..caret, line, place));
        }
        match character {
            '(' | '[' | '{' => self.opened(selection, character),
            ')' | ']' | '}' => self.close(&selection, character),
            _ if is_quote(character) => self.quote(selection, character),
            _ => None,
        }
        .filter(|_| self.document.len_chars() >= caret)
    }

    /// `replaceQuotesBySelected`: another quote over one of a string's changes both.
    fn replace_quotes(&self, selection: &Range<usize>, character: char) -> Option<Edit> {
        let selected = self.at(selection.start).filter(|selected| is_quote(*selected) && *selected != character)?;
        if !self.settings.pair_quotes || !is_quote(character) {
            return None;
        }
        let starts = |literal: &Range<usize>| literal.start == selection.start;
        let is_around = |literal: &Range<usize>| literal.len() >= 2 && (starts(literal) || literal.end == selection.end);
        let (literal, _) = self.literals.iter().find(|(literal, kind)| *kind == Literal::String && is_around(literal))?;
        if self.at(literal.start) != Some(selected) || self.at(literal.end - 1) != Some(selected) {
            return None;
        }
        let body = self.document.text(literal.start + 1, literal.end - 1);
        // Where a string is made of parts, only one without quotes changes.
        if matches!(self.language(), "bash" | "html" | "xml") && body.contains([selected, character]) {
            return None;
        }
        let mut text = String::from(character);
        let mut escaped = false;
        for c in body.chars() {
            if escaped && c == selected {
                text.pop();
            } else if !escaped && c == character {
                text.push('\\');
            }
            escaped = !escaped && c == '\\';
            text.push(c);
        }
        text.push(character);
        let caret = if starts(literal) { 1 } else { text.chars().count() };
        Some(Edit::new(literal.clone(), text, caret))
    }

    /// `SelectionQuotingTypedHandler`.
    fn surround(&self, selection: &Range<usize>, forward: bool, character: char) -> Option<Edit> {
        let bracket = |c: char| matches!(c, '(' | '[' | '{' | '<');
        let matching = |c: char| if c == '<' { '>' } else { closer(c).unwrap_or(c) };
        if !self.settings.surround_selection || !(bracket(character) || is_quote(character)) {
            return None;
        }
        let selected = self.document.text(selection.start, selection.end);
        // `isReplaceInComparisonOperation`.
        if character == '<' && selected.len() <= 3 && selected.chars().all(|c| matches!(c, '<' | '>' | '=' | '!')) {
            return None;
        }
        let mut inner = selected.as_str();
        if let (Some(first), Some(last)) = (selected.chars().next(), selected.chars().next_back())
            && selected.chars().count() > 1
            && (bracket(first) && bracket(character) && first != character || is_quote(first) && is_quote(character))
            && last == matching(first)
            && selected[first.len_utf8()..].find(last) == Some(selected.len() - first.len_utf8() - last.len_utf8())
        {
            inner = &selected[first.len_utf8()..selected.len() - last.len_utf8()];
        }
        let (start, end) = (1, 1 + inner.chars().count());
        let mut edit =
            Edit::new(selection.clone(), format!("{character}{inner}{}", matching(character)), if forward { end } else { start });
        edit.anchor = Some(if forward { start } else { end });
        Some(edit)
    }

    /// `indentBrace`: a bracket that starts its line goes to its place, with what comes with it.
    fn opened(&self, selection: Range<usize>, character: char) -> Option<Edit> {
        let caret = selection.start;
        let edit = if character == '{' && self.wraps_statements(caret) { None } else { self.open(selection.clone(), character) };
        let start = self.line_start(caret);
        let is_placed = character != '[' && !self.is_yaml() && self.skip_blanks_back(caret) == start && !self.is_in_literal(caret);
        let indent = if is_placed { self.indent_of_opening(start, character) } else { None };
        let Some(indent) = indent.filter(|indent| *indent != self.document.text(start, caret)) else { return edit };
        let text = edit.as_ref().map_or_else(|| character.to_string(), |edit| edit.text.clone());
        let place = indent.chars().count() + 1;
        Some(Edit { closes: edit.is_some_and(|edit| edit.closes), ..Edit::new(start..selection.end, indent + &text, place) })
    }

    /// `afterLParenTyped`: closes the bracket unless a closing one waits for it.
    fn open(&self, selection: Range<usize>, character: char) -> Option<Edit> {
        if !self.settings.pair_brackets || self.literal_around(selection.start).is_some() {
            return None;
        }
        // `isPairedBracesAllowedBeforeTypeInJava`.
        let next = self.at(selection.end);
        let starts_comment = || self.literals.iter().any(|(literal, kind)| *kind == Literal::Comment && literal.start == selection.end);
        if !next.is_none_or(|next| next.is_whitespace() || matches!(next, ';' | ',' | ')' | ']' | '}' | '{' | '.'))
            && !starts_comment()
            && !self.is_yaml()
            && !self.is_json()
        {
            return None;
        }
        let mut brackets: Vec<_> = self.brackets.iter().copied().filter(|(at, _)| !selection.contains(at)).collect();
        let index = brackets.partition_point(|(at, _)| *at < selection.start);
        brackets.insert(index, (selection.start, character));
        if is_matched(&brackets, leftmost_open(&brackets, index + 1, character)?) {
            return None;
        }
        let mut edit = Edit::new(selection, format!("{character}{}", closer(character)?), 1);
        edit.closes = true;
        Some(edit)
    }

    /// `beforeRParenTyped` goes over the bracket that is there; `indentBrace` places one that starts its line.
    fn close(&self, selection: &Range<usize>, character: char) -> Option<Edit> {
        let caret = selection.start;
        let index = self.brackets_before(caret);
        if self.settings.pair_brackets
            && selection.is_empty()
            && self.brackets.get(index) == Some(&(caret, character))
            && leftmost_open(&self.brackets, index, opener(character)?).is_some_and(|open| is_matched(&self.brackets, open))
        {
            return Some(Edit::new(caret..caret, String::new(), 1));
        }
        let start = self.line_start(caret);
        if character == ']' || self.skip_blanks_back(caret) != start || self.literal_around(caret).is_some() {
            return None;
        }
        let indent = self.indent_of_open(caret, character)?;
        let caret = indent.chars().count() + 1;
        Some(Edit::new(start..selection.end, format!("{indent}{character}"), caret))
    }

    /// The indentation of the bracket that a closing one at `offset` ends.
    fn indent_of_open(&self, offset: usize, closing: char) -> Option<String> {
        let mut depth = 0;
        for (at, bracket) in self.brackets[..self.brackets_before(offset)].iter().rev() {
            if closer(*bracket).is_none() {
                depth += 1;
            } else if depth > 0 {
                depth -= 1;
            } else {
                return (closer(*bracket) == Some(closing)).then(|| self.outside_of(*at));
            }
        }
        None
    }

    /// `handleQuote`.
    fn quote(&self, selection: Range<usize>, character: char) -> Option<Edit> {
        let caret = selection.start;
        if !self.settings.pair_quotes || !self.typing?.quotes.contains(character) {
            return None;
        }
        let around = self.literal_around(caret);
        if let Some((literal, kind)) = around {
            let escaped = (literal.start..caret).rev().take_while(|at| self.at(*at) == Some('\\')).count() % 2 != 0;
            let closes = *kind == Literal::String && caret + 1 == literal.end && self.at(caret) == Some(character) && !escaped;
            if !closes || !selection.is_empty() {
                return None;
            }
            // Three quotes in Python: the third opens what the first two did.
            return Some(Edit::new(caret..caret, String::new(), 1));
        }
        let next = self.at(selection.end);
        if next.is_some_and(|next| next.is_alphanumeric() || next == '_') {
            return None;
        }
        // `MultiCharQuoteHandler`: a third quote.
        let two = caret >= 2 && self.at(caret - 1) == Some(character) && self.at(caret - 2) == Some(character);
        if two && caret.checked_sub(3).and_then(|at| self.at(at)) != Some(character) && self.typing?.colon_blocks {
            let mut edit = Edit::new(selection, character.to_string().repeat(4), 1);
            edit.closes = true;
            return Some(edit);
        }
        // `JavaQuoteHandler`: the third quote of a text block, unless what follows is one's end. The closing ones go below.
        if two && caret.checked_sub(3).and_then(|at| self.at(at)) != Some(character) && character == '"' && self.language() == "java" {
            let after = self.document.text(selection.end, self.document.len_chars());
            if after.matches("\"\"\"").count() % 2 == 0 {
                let indent = self.continued(&self.statement_indent(caret - 2));
                let place = 2 + indent.chars().count();
                return Some(Edit::new(selection, format!("\"\n{indent}\"\"\""), place));
            }
        }
        // `isAppropriateElementTypeForLiteral`.
        let starts_literal = self.literals.iter().any(|(literal, _)| literal.start == selection.end);
        if !next.is_none_or(|next| next.is_whitespace() || matches!(next, ';' | ',' | ')' | ']' | '}' | ':' | '>')) && !starts_literal {
            return None;
        }
        // `hasNonClosedLiteral`: the line's quotes with this one more.
        let (mut open, mut skip) = (Some(character), false);
        for c in self.document.text(selection.end, self.line_end_offset(selection.end)).chars() {
            if std::mem::take(&mut skip) {
                continue;
            }
            match open {
                Some(quote) if c == '\\' => skip = quote != '`',
                Some(quote) if c == quote => open = None,
                None if self.typing.is_some_and(|typing| typing.quotes.contains(c)) => open = Some(c),
                _ => {}
            }
        }
        open?;
        let mut edit = Edit::new(selection, format!("{character}{character}"), 1);
        edit.closes = true;
        Some(edit)
    }

    /// What Backspace at a caret does, if not only delete the character before it.
    pub fn backspace(&self, caret: usize) -> Option<Edit> {
        if self.document.syntax().is_none() {
            return self.backspace_in_plain_text(caret);
        }
        let typing = self.typing?;
        let before = self.before(caret)?;
        if self.is_yaml()
            && let Some(edit) = self.backspace_in_yaml(caret)
        {
            return Some(edit);
        }
        if self.is_markdown()
            && let Some(edit) = self.backspace_in_markdown(caret)
        {
            return Some(edit);
        }
        if let Some(edit) = self.unindent(caret, typing) {
            return Some(edit);
        }
        let both = || Edit::new(caret - 1..caret + 1, String::new(), 0);
        if let Some(closing) = closer(before).filter(|_| self.settings.pair_brackets) {
            return is_pair_to_delete(self.brackets.clone(), caret, closing).then(both);
        }
        let is_empty = |(literal, kind): &(Range<usize>, Literal)| *kind == Literal::String && *literal == (caret - 1..caret + 1);
        (self.settings.pair_quotes && is_quote(before) && self.at(caret) == Some(before) && self.literals.iter().any(is_empty)).then(both)
    }

    /// `SmartIndentingBackspaceHandler`, and `IndentingBackspaceHandler` where blocks end by the indentation.
    fn unindent(&self, caret: usize, typing: Typing) -> Option<Edit> {
        let start = self.line_start(caret);
        if self.settings.backspace == SmartBackspace::Off
            || self.skip_blanks_back(caret) != start
            || self.literal_around(start).is_some_and(|(_, kind)| *kind == Literal::String) && !self.is_yaml()
        {
            return None;
        }
        let end = self.skip_blanks(caret);
        if start == 0 && caret > 0 && !typing.colon_blocks && self.settings.backspace == SmartBackspace::AutoIndent {
            return Some(Edit::new(0..end, String::new(), 0));
        }
        let (level, _) = indent_style(self.style_of, self.typing);
        if self.settings.backspace == SmartBackspace::Indent || typing.colon_blocks {
            // `getBackspaceUnindentPosition`.
            let blanks = self.document.text(start, caret);
            if caret == start || blanks.contains('\t') {
                return None;
            }
            let column = (blanks.len() - 1) / level * level;
            return Some(Edit::new(start + column..caret, String::new(), 0));
        }
        let width = |blanks: &str| visual_column(blanks, self.style_of.tab_size());
        let (previous, next) = (self.last_code_before(start), self.at(end));
        let gap = start.checked_sub(1)?..end;
        let next_on_line = next.filter(|next| !matches!(next, '\n' | '\r'));
        let target = self.indent_after(previous, next_on_line, gap).or_else(|| Some(self.line_indent(previous?)))?;
        if width(&self.document.text(start, end)) > width(&target) {
            let caret = target.chars().count();
            return Some(Edit::new(start..end, target, caret));
        }
        let line_before = start.checked_sub(1)?;
        let (before_start, before_end) = (self.line_start(line_before), self.skip_blanks_back(self.line_end_offset(line_before)));
        if before_start == before_end && before_start > 0 {
            // The blank line goes, and this one has its place.
            let caret = target.chars().count();
            return Some(Edit::new(before_start..end, target, caret));
        }
        // `getJoinedLinesSpacing`.
        let apart = |c: char| !matches!(c, '\n' | '\r' | '(' | '[' | '{' | '.' | ')' | ']' | '}' | ';' | ',');
        let space =
            before_start != before_end && next.is_some_and(apart) && self.before(before_end).is_some_and(|c| !matches!(c, '(' | '[' | '.'));
        let text = if space { " " } else { "" };
        Some(Edit::new(before_end..end, text.to_owned(), text.len()))
    }

    /// The last character before `offset` that is neither blank nor in a comment.
    fn last_code_before(&self, mut offset: usize) -> Option<usize> {
        loop {
            while self.before(offset).is_some_and(char::is_whitespace) {
                offset -= 1;
            }
            let last = offset.checked_sub(1)?;
            match self.literals.iter().find(|(literal, kind)| *kind == Literal::Comment && literal.contains(&last)) {
                Some((comment, _)) => offset = comment.start,
                None => return Some(last),
            }
        }
    }

    fn deeper(&self, indent: &str) -> String {
        let style = IndentStyle::of(self.style_of, self.typing);
        style.deeper(indent, style.level)
    }

    /// `Type.CONTINUATION`.
    fn continued(&self, indent: &str) -> String {
        let style = IndentStyle::of(self.style_of, self.typing);
        style.deeper(indent, style.continuation)
    }

    /// The first offset from `offset` on in its line that isn't blank, or the line's end.
    fn skip_to_text(&self, offset: usize) -> usize {
        let text = self.skip_blanks(offset);
        // The end of the line is past everything on it.
        if self.at(text).is_none_or(|c| matches!(c, '\n' | '\r')) { usize::MAX } else { text }
    }

    /// The index of the innermost bracket open at `offset`.
    fn open_around(&self, offset: usize) -> Option<usize> {
        let mut depth = 0;
        for (index, (_, bracket)) in self.brackets[..self.brackets_before(offset)].iter().enumerate().rev() {
            if opener(*bracket).is_some() {
                depth += 1;
            } else if depth > 0 {
                depth -= 1;
            } else {
                return Some(index);
            }
        }
        None
    }

    fn first_word(&self, offset: usize) -> String {
        let start = self.skip_blanks(self.line_start(offset));
        self.document.rope().chars_at(start).take_while(|c| c.is_alphanumeric() || *c == '_').collect()
    }

    /// `isColonAfterLabelOrCase`.
    fn ends_case(&self, offset: usize) -> bool {
        self.at(offset) == Some(':') && matches!(self.first_word(offset).as_str(), "case" | "default")
    }

    /// Whether a statement has yet to follow what ends at `last`: `if (a)`, `else`, `do`.
    fn awaits_statement(&self, last: usize) -> bool {
        let end = if self.at(last) == Some(')') {
            let Some(open) = self.bracket_at(last).and_then(|index| opening_index(&self.brackets, index)) else { return false };
            self.skip_blanks_back(self.brackets[open].0)
        } else {
            last + 1
        };
        let word = self.word_before(end);
        // The ones that lead to a block are the formatter's in IntelliJ.
        let (is_bare, language) = (end == last + 1, self.language());
        match word.as_str() {
            "else" | "do" | "finally" => is_bare,
            "if" | "for" | "while" | "switch" | "catch" => !is_bare,
            "try" => is_bare || language == "java",
            "synchronized" | "using" | "lock" | "foreach" => !is_bare && matches!(language, "java" | "c_sharp" | "php"),
            _ => false,
        }
    }

    fn word_before(&self, end: usize) -> String {
        let start = (0..end).rev().take_while(|at| self.at(*at).is_some_and(|c| c.is_alphanumeric() || c == '_')).last().unwrap_or(end);
        self.document.text(start, end)
    }

    /// The indentation of the line where what leads to `offset` starts.
    fn statement_indent(&self, offset: usize) -> String {
        self.line_indent(self.statement_start(offset, false))
    }

    /// Where what leads to `offset` starts (`getStatementStartOffset`), with what commas keep apart or without.
    fn statement_start(&self, offset: usize, over_commas: bool) -> usize {
        let (mut at, mut start) = (offset, offset);
        while let Some(last) = at.checked_sub(1) {
            if let Some((literal, kind)) = self.literals.iter().rev().find(|(literal, _)| literal.contains(&last)) {
                at = literal.start;
                if *kind == Literal::String {
                    start = at;
                }
                continue;
            }
            match self.at(last) {
                Some(',') if over_commas => (at, start) = (last, last),
                Some('{' | '}' | '(' | '[' | ';' | ',') | None => break,
                Some(')' | ']') => {
                    let Some(open) = self.bracket_at(last).and_then(|index| opening_index(&self.brackets, index)) else { break };
                    at = self.brackets[open].0;
                    start = at;
                }
                Some('\n' | '\r') if self.typing.is_some_and(|typing| typing.colon_blocks) || matches!(self.language(), "html" | "xml") => {
                    break;
                }
                Some(':') if self.ends_case(last) => break,
                Some(c) => {
                    at = last;
                    if !c.is_whitespace() {
                        start = at;
                    }
                }
            }
        }
        start
    }

    /// The indentation of a line after the character at `previous`, before `next`, with `gap` between them, line break and all;
    /// none where nothing tells.
    fn indent_after(&self, previous: Option<usize>, next: Option<char>, gap: Range<usize>) -> Option<String> {
        let place = previous.map_or(0, |previous| previous + 1);
        if let Some(indent) = self.in_markup(place).filter(|_| next.is_none()) {
            return Some(indent);
        }
        // What HTML has outside of scripts and styles isn't code.
        let by_signs = if self.is_in_text(place) { None } else { self.indent_by_signs(previous, next, gap.end) };
        by_signs.or_else(|| next.and_then(|_| self.after_break(gap))).or_else(|| self.after_unfinished(previous?))
    }

    /// `JavaLikeLangLineIndentProvider.getIndent`. `next` is at `at`.
    fn indent_by_signs(&self, previous: Option<usize>, next: Option<char>, at: usize) -> Option<String> {
        let Some(previous) = previous else { return Some(String::new()) };
        let open = self.open_around(previous + 1);
        let in_line = open.is_some_and(|open| {
            let (open, bracket) = self.brackets[open];
            (bracket != '{' || self.is_array_brace(open)) && self.skip_to_text(open + 1) <= previous
        });
        if let Some(next) = next.filter(|next| opener(*next).is_some() && !in_line) {
            return self.indent_of_open(previous + 1, next);
        }
        if let Some(next) = next.filter(|next| opener(*next).is_some() && self.at(previous) != Some(',')) {
            return self.indent_of_open(previous + 1, next);
        }
        if self.literals.iter().any(|(literal, _)| literal.contains(&previous)) {
            return None;
        }
        let colon_blocks = self.typing?.colon_blocks;
        if let Some(indent) = self.indent_after_words(previous, at) {
            return Some(indent);
        }
        match self.at(previous)? {
            '(' | '[' | '{' => Some(self.inside_of(previous)),
            // What goes on in parentheses that have more on their line, below that line.
            _ if in_line => {
                let open = self.brackets[open?].0;
                if self.at(previous) == Some('}') {
                    return Some(self.line_indent(previous));
                }
                let in_first_line = self.whole_line_start(open) == self.whole_line_start(previous);
                let inside = |indent: &str| if self.is_json() { self.deeper(indent) } else { self.continued(indent) };
                in_first_line.then(|| self.below_first(open).unwrap_or_else(|| inside(&self.line_indent(open))))
            }
            // The same between braces, which IntelliJ's Java leaves at the line's own.
            ',' if self.language() != "java" && open.is_some_and(|open| self.has_items_beside(self.brackets[open].0, previous)) => {
                Some(self.deeper(&self.line_indent(self.brackets[open?].0)))
            }
            ':' if self.ends_case(previous) => {
                let indent = self.line_indent(previous);
                let word: String = self.document.rope().chars_at(at).take_while(|c| c.is_alphanumeric()).collect();
                let starts_case = next.is_some() && matches!(word.as_str(), "case" | "default");
                Some(if starts_case { indent } else { self.deeper(&indent) })
            }
            _ if !colon_blocks && !self.has_word_blocks() && next != Some('{') && self.awaits_statement(previous) => {
                Some(self.deeper(&self.line_indent(previous)))
            }
            ':' if self.is_json() => Some(self.continued(&self.line_indent(previous))),
            ';' if !colon_blocks => Some(self.statement_indent(previous)),
            '}' if !colon_blocks => {
                let open = self.bracket_at(previous).and_then(|index| opening_index(&self.brackets, index))?;
                // The one of an expression in markup doesn't end a statement.
                (!self.is_in_tags(self.brackets[open].0)).then(|| self.statement_indent(self.brackets[open].0))
            }
            ':' if colon_blocks => Some(self.deeper(&self.statement_indent(previous))),
            _ if colon_blocks => {
                let line = self.document.text(self.line_start(previous), previous + 1);
                let word = line.trim_start().split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
                let indent = self.line_indent(previous);
                let (level, _) = indent_style(self.style_of, self.typing);
                let ends = matches!(word, "return" | "pass" | "break" | "continue" | "raise") && indent.len() >= level;
                ends.then(|| indent[..indent.len() - if indent.ends_with('\t') { 1 } else { level }].to_owned())
            }
            _ => None,
        }
    }

    /// The indentation of what the bracket at `open` belongs to: a brace to the statement, unless it has a line of its own.
    fn outside_of(&self, open: usize) -> String {
        if self.at(open) != Some('{') || self.skip_blanks(self.line_start(open)) == open {
            return self.line_indent(open);
        }
        let around = self.open_around(open).map(|index| self.brackets[index].0);
        self.line_indent(self.statement_start(open, self.is_among_members(around)))
    }

    /// The indentation of what the bracket at `open` starts.
    fn inside_of(&self, open: usize) -> String {
        let outer = self.outside_of(open);
        let is_deep = self.at(open) == Some('(') || self.at(open) == Some('[') && self.language() == "java" || self.is_array_brace(open);
        if is_deep { self.continued(&outer) } else { self.deeper(&outer) }
    }

    /// Where End goes on a blank line: to the indentation the line should have (`EndHandler`).
    pub fn line_end(&self, caret: usize) -> Option<Edit> {
        self.typing?;
        let start = self.line_start(caret);
        let end = self.line_end_offset(caret);
        let is_in_literal = if self.is_yaml() { self.is_quoted_in_yaml(caret) } else { self.is_in_literal(caret) };
        if self.skip_blanks(start) != end || is_in_literal || caret == self.document.len_chars() {
            return None;
        }
        let previous = self.last_code_before(start);
        let indent = match self.is_yaml() {
            true => " ".repeat(self.blank_line_in_yaml(start)),
            false => self.indent_after(previous, None, start..end).or_else(|| Some(self.line_indent(previous?)))?,
        };
        let blanks = self.document.text(start, end);
        let length = indent.chars().count();
        let edit = if blanks.starts_with(&indent) { (start..start, String::new()) } else { (start..end, indent) };
        Some(Edit::new(edit.0, edit.1, length))
    }

    /// What Enter over `selection` does.
    pub fn enter(&self, selection: Range<usize>) -> Edit {
        if self.is_markdown() {
            return self.enter_in_markdown(selection);
        }
        let in_json = if self.is_json() && selection.is_empty() { self.enter_in_json(selection.start) } else { None };
        in_json.unwrap_or_else(|| self.enter_here(selection))
    }

    fn enter_here(&self, selection: Range<usize>) -> Edit {
        let caret = selection.start;
        let start = self.line_start(caret);
        let blanks_end = self.skip_blanks(start).min(caret);
        let own_indent = self.document.text(start, blanks_end);
        // `EnterAction.insertNewLineAtCaret`.
        let plain = |range: Range<usize>, indent: &str| {
            let text = format!("\n{indent}");
            let caret = text.chars().count();
            Edit::new(range, text, caret)
        };
        let rest = self.skip_blanks(selection.end);
        let rest_character = self.at(rest).filter(|c| !matches!(c, '\n' | '\r'));
        if self.typing.is_none() || blanks_end == caret && (rest_character.is_some() || self.is_yaml()) {
            // In plain text the caret goes past the blanks before what goes to the next line, but not from the indentation.
            let goes_past = self.typing.is_none() && self.settings.indent_on_enter && blanks_end < caret && rest_character.is_some();
            let blanks = if goes_past { rest - selection.end } else { 0 };
            let mut edit = plain(selection, &own_indent);
            edit.caret += blanks;
            return edit;
        }
        if let Some(edit) = self.enter_in_comment(&selection, &own_indent, rest) {
            return edit;
        }
        if self.is_yaml()
            && self.settings.indent_on_enter
            && let Some(edit) = self.enter_in_yaml(&selection, rest, rest_character)
        {
            return edit;
        }
        // The lines of a comment stay as they are, with the blanks before what goes to the next one.
        if self.literal_around(caret).is_some_and(|(comment, kind)| *kind == Literal::Comment && !self.is_line_comment(comment)) {
            let mut edit = plain(selection.clone(), &own_indent);
            edit.caret += rest - selection.end;
            return edit;
        }
        if let Some((literal, _)) = self.literal_around(caret).filter(|(_, kind)| *kind == Literal::String) {
            // `JavaEnterInTextBlockHandler`.
            if let Some(indent) = self.indent_of_text_block(literal, caret) {
                return plain(selection, &indent);
            }
            // `EnterInStringLiteralHandler`.
            if let Some((quote, breaker)) = self.string_breaker(literal).filter(|_| self.at(caret - 1) != Some('\\')) {
                let text = format!("{quote}{breaker}");
                let caret = text.chars().count();
                return Edit::new(selection, text, caret);
            }
            return plain(selection, &own_indent);
        }
        // `EnterBetweenXmlTagsHandler`.
        if self.settings.indent_on_enter
            && selection.is_empty()
            && let Some(element) = self.element_split_at(caret)
        {
            let inner = self.in_markup(caret).unwrap_or_default();
            let place = 1 + inner.chars().count();
            let outer = self.line_indent(element);
            return Edit::new(selection, format!("\n{inner}\n{outer}"), place);
        }
        let last = self.last_code_before(caret);
        let on_line = last.filter(|last| *last >= start);
        if let Some(last) = on_line
            && let Some(index) = self.bracket_at(last)
            && let Some(closing) = closer(self.brackets[index].1)
        {
            let outer = self.outside_of(last);
            let inner = self.inside_of(last);
            let place = 1 + inner.chars().count();
            // `EnterBetweenBracesFinalHandler`.
            if self.settings.indent_on_enter && self.brackets.get(index + 1) == Some(&(rest, closing)) {
                return Edit::new(selection.start..rest, format!("\n{inner}\n{outer}"), place);
            }
            // `EnterAfterUnmatchedBraceHandler`.
            let missing = if closing == '}' && self.settings.brace_on_enter && last + 1 == caret { self.missing_braces(caret) } else { 0 };
            if missing > 0 {
                let line_end = self.line_end_offset(selection.end);
                let goes_inside = rest_character.is_some_and(|c| !")];,%<?".contains(c));
                let (end, inside) = if goes_inside { (line_end, self.document.text(rest, line_end)) } else { (rest, String::new()) };
                let text = format!("\n{inner}{}\n{outer}{}", inside.trim_end(), "}".repeat(missing));
                return Edit::new(selection.start..end, text, place);
            }
        }
        let indent = self.settings.indent_on_enter.then(|| self.indent_after(last, rest_character, selection.start..rest)).flatten();
        plain(selection.start..rest, &indent.unwrap_or(own_indent))
    }

    /// How far the lines of a Java text block go in, for a caret in its first one.
    fn indent_of_text_block(&self, literal: &Range<usize>, caret: usize) -> Option<String> {
        let text = self.document.text(literal.start, literal.end);
        let is_block = self.language() == "java" && text.len() >= 6 && text.starts_with("\"\"\"") && text.ends_with("\"\"\"");
        if !is_block || caret < literal.start + 3 || self.line_start(caret) != self.line_start(literal.start) {
            return None;
        }
        let mut below = text.lines().skip(1).peekable();
        if below.peek().is_none() {
            return Some(self.continued(&self.statement_indent(literal.start)));
        }
        let line = below.find(|line| !line.trim().is_empty())?;
        Some(line[..line.len() - line.trim_start().len()].to_owned())
    }

    /// `getMaxRBraceCount` and `generateStringToInsert`.
    fn missing_braces(&self, caret: usize) -> usize {
        let (mut open, mut closed) = (0_isize, 0);
        for (at, bracket) in self.brackets.iter().filter(|(_, bracket)| matches!(bracket, '{' | '}')) {
            match (*at < caret, bracket) {
                (true, '{') => open += 1,
                (true, _) => open = (open - 1).max(0),
                (false, '{') => closed -= 1,
                (false, _) => {
                    closed += 1;
                    if closed == open {
                        return 0;
                    }
                }
            }
        }
        let most = (open - closed).max(0) as usize;
        let typed = (0..caret).rev().map_while(|at| self.at(at)).take_while(|c| matches!(c, '{' | ' ' | '\t' | '\n'));
        most.min(typed.filter(|c| *c == '{').count().max(1))
    }

    fn enter_in_comment(&self, selection: &Range<usize>, own_indent: &str, rest: usize) -> Option<Edit> {
        let typing = self.typing?;
        let caret = selection.start;
        let start = self.line_start(caret);
        let line_end = self.line_end_offset(selection.end);
        let before = self.document.text(self.skip_blanks(start).min(caret), caret);
        let after = self.document.text(rest, line_end.max(rest));
        let around = self.literal_around(caret).filter(|(_, kind)| *kind == Literal::Comment);

        // `EnterInLineCommentHandler`: the text after the caret stays a comment.
        if let Some((comment, _)) = around.filter(|(comment, _)| self.is_line_comment(comment)) {
            let text = self.document.text(comment.start, comment.end);
            let prefix = typing.line_comments.iter().find(|prefix| text.starts_with(**prefix))?;
            let typed = comment.start + prefix.chars().count();
            if after.is_empty() || caret < typed {
                return None;
            }
            let alone = self.skip_blanks_back(comment.start) == start;
            if after.starts_with(prefix) {
                let space = if after[prefix.len()..].starts_with(' ') { "" } else { " " };
                let line = format!("\n{own_indent}{prefix}{space}");
                let caret = line.chars().count();
                return Some(Edit::new(selection.start..rest + prefix.chars().count(), line, caret));
            }
            let own = self.document.text(typed, self.skip_blanks(typed).min(caret));
            let spacing = if !alone || own.is_empty() { " " } else { &own };
            let line = format!("\n{own_indent}{prefix}{spacing}");
            let caret = if alone { line.chars().count() } else { 1 + own_indent.chars().count() };
            return Some(Edit::new(selection.start..rest, line, caret));
        }

        let (opening, closing) = typing.block_comment.filter(|(opening, _)| *opening == "/*")?;
        let starts_doc = typing.doc_comments && before.starts_with("/**") && !before.contains(closing);
        let starts = before.starts_with(opening) && !before.contains(closing);
        let edit = |lines: String, tail: String, end: usize| {
            let caret = lines.chars().count();
            Edit::new(selection.start..end, lines + &tail, caret)
        };
        // `isCommentComplete`: not when the next comment starts before the end of this one, or there is none.
        let following = self.document.text(caret, (caret + REACH).min(self.document.len_chars()));
        let complete = following.find(closing).is_some_and(|end| following.find(opening).is_none_or(|next| end < next));
        if starts && !complete {
            if !self.settings.close_comment_on_enter {
                return None;
            }
            // `generateJavadoc`: what follows goes below; in a block comment it stays inside.
            let below = if after.is_empty() { String::new() } else { format!("\n{own_indent}{after}") };
            return Some(if starts_doc {
                edit(format!("\n{own_indent} * "), format!("\n{own_indent} {closing}{below}"), line_end)
            } else {
                edit(format!("\n{own_indent}"), format!("{after}\n{own_indent} {closing}"), line_end)
            });
        }
        let (comment, _) = around?;
        let is_doc = typing.doc_comments && self.document.text(comment.start, (comment.start + 3).min(comment.end)) == "/**";
        let first_line = comment.start >= start;
        let starred = before.starts_with('*') || first_line && (is_doc || after.starts_with('*'));
        if !starred || first_line && self.skip_blanks_back(comment.start) != start {
            return None;
        }
        // The asterisks stand under the opening one's.
        let indent = if first_line { format!("{own_indent} ") } else { own_indent.to_owned() };
        let rest = if after.starts_with(closing) { selection.end } else { rest };
        let own = before.strip_prefix('*').map(|text| text.len() - text.trim_start_matches(is_blank).len()).filter(|own| *own > 0);
        Some(edit(format!("\n{indent}*{}", " ".repeat(own.unwrap_or(1))), String::new(), rest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Applies what a key does to a text with `|` for the caret and `<<`, `>>` around a selection before it.
    pub(super) fn after(name: &str, text: &str, key: impl Fn(&Code, Range<usize>) -> Option<Edit>) -> String {
        let (text, selected) = match (text.find("<<"), text.find(">>")) {
            (Some(start), Some(end)) => {
                (text.replacen("<<", "", 1).replacen(">>", "", 1), text[..start].chars().count()..text[..end].chars().count() - 2)
            }
            _ => {
                // The last one, as names in Ruby have some too.
                let (before, rest) = text.rsplit_once('|').expect("a caret");
                let caret = before.chars().count();
                (format!("{before}{rest}"), caret..caret)
            }
        };
        let mut document = Document::from_text(&text);
        document.set_language(Path::new(name));
        document.parse(None);
        let code = Code::new(&document, selected.clone(), SmartKeysSettings::default());
        let Some(edit) = key(&code, selected) else { return "-".into() };
        document.replace(edit.range.start, edit.range.end, &edit.text);
        let text = document.contents();
        let caret = edit.range.start + edit.caret;
        let at = text.char_indices().nth(caret).map_or(text.len(), |(at, _)| at);
        format!("{}|{}", &text[..at], &text[at..])
    }

    pub(super) fn typed(name: &str, text: &str, character: char) -> String {
        after(name, text, |code, selected| code.typed(selected, true, character))
    }
    pub(super) fn enter(name: &str, text: &str) -> String {
        after(name, text, |code, selected| Some(code.enter(selected)))
    }
    pub(super) fn backspace(name: &str, text: &str) -> String {
        after(name, text, |code, selected| code.backspace(selected.start))
    }

    #[test]
    fn another_quote_changes_both() {
        let cases = [
            ("a.java", r#"s = <<">>ab";"#, '\'', "s = '|ab';"),
            ("a.java", r#"s = "ab<<">>;"#, '\'', "s = 'ab'|;"),
            ("a.java", r#"s = <<'>>a\'b"c';"#, '"', r#"s = "|a'b\"c";"#),
            ("a.java", r#"s = <<">>a\\";"#, '`', r"s = `|a\\`;"),
            ("a.xml", r#"<a b=<<">>c"/>"#, '\'', "<a b='|c'/>"),
            ("a.xml", r#"<a b="c<<">>/>"#, '\'', "<a b='c'|/>"),
            ("a.xml", r#"<a b=<<">>c'd"/>"#, '\'', r#"<a b='"|'c'd"/>"#),
            ("a.json", r#"{<<">>a": 1}"#, '\'', "{'|a': 1}"),
            ("a.sh", r#"a=<<">>$b""#, '\'', "a='|$b'"),
            ("a.py", "a = <<'>>b'", '"', r#"a = "|b""#),
            ("a.py", "a = f<<'>>b{c}'", '"', r#"a = f"'|"b{c}'"#),
        ];
        for (name, text, character, expected) in cases {
            assert_eq!(typed(name, text, character), expected, "{text}");
        }
    }

    #[test]
    fn text_blocks_in_java() {
        let quotes = r#"class A {
    String s = ""|;
}"#;
        let block = quotes.replace("\"\"|", "\"\"\"\n            |\"\"\"");
        assert_eq!(typed("a.java", quotes, '"'), block);
        // The quotes of the next one end this one.
        let other = "class A {\n    String s = \"\"|;\n    String t = \"\"\"\n        a\"\"\";\n}";
        assert!(typed("a.java", other, '"').contains("            |\"\"\";\n    String t"));
        assert_eq!(enter("a.java", &quotes.replace("\"\"|", "\"\"\"|\"\"\"")), block);
        let filled = quotes.replace("\"\"|", "\"\"\"|\n\n      a\n    \"\"\"");
        assert_eq!(enter("a.java", &filled), filled.replace("|\n", "\n      |\n"));
    }

    /// The answers of IntelliJ's YAML plugin, most of them for its own tests' files.
    #[test]
    fn yaml_goes_by_its_indentation() {
        let on_enter = [
            ("top:\n  key:|\n", "top:\n  key:\n    |\n"),
            ("top:\n  key: value|\n", "top:\n  key: value\n  |\n"),
            ("top:\n  -|\n", "top:\n  -\n    |\n"),
            ("top:\n  - key:|\n", "top:\n  - key:\n      |\n"),
            ("top:\n  - hello|\n", "top:\n  - hello\n  - |\n"),
            ("top:\n- hello|\n", "top:\n- hello\n- |\n"),
            ("- a|", "- a\n|"),
            ("a:\n  - b: c|\n    d: e\n", "a:\n  - b: c\n    |\n    d: e\n"),
            ("- - a|\n", "- - a\n  |\n"),
            ("- [which npm]|\n- (x)", "- [which npm]\n- |\n- (x)"),
            ("top:\n  hello:\n    country: x\n  |", "top:\n  hello:\n    country: x\n  \n  |"),
            ("top:\n  - item1\n  - |", "top:\n  - item1\n|"),
            ("top:\n  nested:\n    seq:\n      - item1\n      - |", "top:\n  nested:\n    seq:\n      - item1\n    |"),
            ("top:\n- item1\n- |\n", "top:\n- item1\n|\n"),
            ("- a: b: c|\n", "- a: b: c\n  |\n"),
            ("a: http://x|\n", "a: http://x\n|\n"),
            ("\"a: b\":|\n", "\"a: b\":\n  |\n"),
            ("a: &x|\n", "a: &x\n  |\n"),
            ("a: *x|\n", "a: *x\n|\n"),
            ("a: # c|\n", "a: # c\n|\n"),
            ("a: # c|\n  b: c", "a: # c\n  |\n  b: c"),
            ("a:\n  - b\n  # d|\n", "a:\n  - b\n  # d\n  - |\n"),
            ("- # c|\n", "- # c\n  |\n"),
            ("k:\n  a: >-|\n", "k:\n  a: >-\n    |\n"),
            ("k:\n  a: >\n    text\n      x: y|\n", "k:\n  a: >\n    text\n      x: y\n    |\n"),
            ("k:\n  a: \"b|c\"\n", "k:\n  a: \"b\n  |c\"\n"),
            ("k:\n  - a b\n    c|\n", "k:\n  - a b\n    c\n  |\n"),
            ("a:\n  - b|c\n", "a:\n  - b\n  - |c\n"),
            ("a:\n  - b| c\n", "a:\n  - b\n    |c\n"),
            ("k:\n  a: [b,| c]\n", "k:\n  a: [b,\n      |c]\n"),
            ("k:\n  a: [b,|]\n", "k:\n  a: [b,\n  |]\n"),
            ("k:\n  a: [\n    b,|\n  ]\n", "k:\n  a: [\n    b,\n    |\n  ]\n"),
            ("---|\n", "---\n|\n"),
            // Ours: IntelliJ leaves the first at the margin, and puts the second below its key.
            ("a: [|]\n", "a: [\n  |\n]\n"),
            ("a:\n  b: c| d\n", "a:\n  b: c\n    |d\n"),
        ];
        for (text, expected) in on_enter {
            assert_eq!(enter("a.yaml", text), expected, "{text:?}");
        }
        let on_space = [
            ("top:\n  a:\n  -|\n  b:\n", "top:\n  a:\n    - |\n  b:\n"),
            ("a:\n    -|\n", "a:\n  - |\n"),
            ("- a:\n  -|\n", "- a:\n    - |\n"),
            ("  -|\n", "- |\n"),
            ("a:\n  b:\n-|\n", "-"),
            ("a:\n    - b\n    -|\n", "-"),
            ("a:\n-|\n- b\n", "-"),
            ("a: >\n  -|\n", "-"),
        ];
        for (text, expected) in on_space {
            assert_eq!(typed("a.yaml", text, ' '), expected, "{text:?}");
        }
        assert_eq!(backspace("a.yaml", "a:\n  - b\n  - |"), "a:\n  - b\n  |");
        assert_eq!(backspace("a.yaml", "- - |\n"), "- |\n");
        assert_eq!(backspace("a.yaml", "a: \"- |\""), "-");
        assert_eq!(backspace("a.yaml", "a:\n     |\n"), "a:\n    |\n");
        assert_eq!(backspace("a.yaml", "a:\n  b: >\n      |x\n"), "a:\n  b: >\n    |x\n");
        let end = |text| after("a.yaml", text, |code, selected| code.line_end(selected.start));
        assert_eq!(end("a:\n  b: c\n|    \nd: e\n"), "a:\n  b: c\n  |  \nd: e\n");
        assert_eq!(end("a: >\n  x\n|\n"), "a: >\n  x\n  |\n");
    }

    /// `YAMLCopyTest`.
    #[test]
    fn lines_copied_from_yaml_bring_their_indentation() {
        let copied = |text: &str| {
            let range = text.find("<<").unwrap()..text.find(">>").unwrap() - 2;
            let mut document = Document::from_text(&text.replace("<<", "").replace(">>", ""));
            document.set_language(Path::new("a.yaml"));
            document.parse(None);
            Code::new(&document, range.clone(), SmartKeysSettings::default()).copied_from_yaml(&range)
        };
        for text in [
            "a: b <<hello>> c",
            "a:\n  <<b>>: c\n  d: e",
            "a:\n  <<b: c>>\n  d: e",
            "a:\n  b: c\n  <<d: e>>",
            "a:\n  <<b: 1\n  c: 2\nd: 3>>",
            "a: <<b\nc: d>>",
        ] {
            assert_eq!(copied(text), None, "{text:?}");
        }
        assert_eq!(copied("a:\n  <<b: 1\n  c: 2>>\n  d: 3").as_deref(), Some("  b: 1\n  c: 2"));
        assert_eq!(copied("a:\n  <<b: 1\n  c: 2\n\n>>").as_deref(), Some("  b: 1\n  c: 2\n\n"));
        assert_eq!(copied("a:\n  - b\n  <<- c\n  - d\n\n>>").as_deref(), Some("  - c\n  - d\n\n"));
        assert_eq!(copied("a:\n  - <<b: 1\n    c: 2>>\n    d: 3").as_deref(), Some("    b: 1\n    c: 2"));
        assert_eq!(copied("a:\n  - <<- b\n    - c>>\n    - d").as_deref(), Some("    - b\n    - c"));
    }

    #[test]
    fn signs_in_the_text_of_yaml_stand_alone() {
        for (text, sign) in [("a: b|", '['), ("a: don|", '\''), ("a: b |", '"'), ("a: |", '('), ("a: >\n  |", '['), ("a:|", '"')] {
            assert_eq!(typed("a.yaml", text, sign), "-", "{text:?}");
        }
        assert_eq!(typed("a.yaml", "a: |b\n", '{'), "a: {|}b\n");
        assert_eq!(typed("a.yaml", "- |\n", '['), "- [|]\n");
        assert_eq!(typed("a.yaml", "a: &x |\n", '['), "a: &x [|]\n");
        assert_eq!(typed("a.yaml", "a: |\n", '"'), "a: \"|\"\n");
        assert_eq!(typed("a.yaml", "a: \"b|\"\n", '"'), "a: \"b\"|\n");
    }

    #[test]
    fn brackets_come_in_pairs() {
        assert_eq!(typed("a.rs", "fn f|", '('), "fn f(|)");
        assert_eq!(typed("a.rs", "fn f() { g| }", '('), "fn f() { g(|) }");
        // One waits already, a word follows, in a string, in a comment, in a plain text.
        assert_eq!(typed("a.rs", "fn f() { g|) }", '('), "-");
        assert_eq!(typed("a.rs", "fn f() { |g }", '('), "-");
        assert_eq!(typed("a.rs", "fn f() { \"a| \" }", '('), "-");
        assert_eq!(typed("a.rs", "// a|", '('), "-");
        assert_eq!(typed("a.txt", "a|", '('), "-");
        // Typing the closing one goes over it, unless it is needed.
        assert_eq!(typed("a.rs", "fn f() { g(|) }", ')'), "fn f() { g()| }");
        assert_eq!(typed("a.rs", "fn f() { g((|) }", ')'), "-");
        assert_eq!(typed("a.rs", "fn f() {\n    if a {\n        |\n}", '}'), "fn f() {\n    if a {\n    }|\n}");
        assert_eq!(backspace("a.rs", "fn f() { g(|) }"), "fn f() { g| }");
        assert_eq!(backspace("a.rs", "fn f() { (g(|) }"), "-");
    }

    #[test]
    fn quotes_come_in_pairs() {
        assert_eq!(typed("a.rs", "fn f() { g(|) }", '"'), "fn f() { g(\"|\") }");
        assert_eq!(typed("a.rs", "fn f() { g(\"|\") }", '"'), "fn f() { g(\"\"|) }");
        assert_eq!(typed("a.rs", "fn f() { g(\"a\\|\") }", '"'), "-");
        assert_eq!(typed("a.rs", "fn f(a: &| ) {}", '\''), "-");
        assert_eq!(typed("a.rs", "fn f() { g(|a) }", '"'), "-");
        assert_eq!(typed("a.py", "a = |", '\''), "a = '|'");
        assert_eq!(typed("a.py", "a = \"\"|", '"'), "a = \"\"\"|\"\"\"");
        // It closes the one that is open.
        assert_eq!(typed("a.js", "a = |b' ;", '\''), "-");
        assert_eq!(backspace("a.rs", "fn f() { g(\"|\") }"), "fn f() { g(|) }");
        assert_eq!(backspace("a.rs", "fn f() { g(\"a\"|) }"), "-");
    }

    #[test]
    fn a_selection_is_surrounded() {
        assert_eq!(typed("a.rs", "a <<b>> c", '('), "a (b|) c");
        assert_eq!(typed("a.txt", "a <<b>> c", '"'), "a \"b|\" c");
        assert_eq!(typed("a.rs", "a <<[b]>> c", '('), "a (b|) c");
        assert_eq!(typed("a.rs", "a <<(b)>> c", '('), "a ((b)|) c");
        assert_eq!(typed("a.rs", "a <<'b'>> c", '"'), "a \"b|\" c");
    }

    #[test]
    fn enter_indents() {
        assert_eq!(enter("a.rs", "fn f() {|}"), "fn f() {\n    |\n}");
        assert_eq!(enter("a.rs", "fn f() {|"), "fn f() {\n    |\n}");
        assert_eq!(enter("a.rs", "fn f() {\n    if a {|\n}"), "fn f() {\n    if a {\n        |\n    }\n}");
        assert_eq!(enter("a.rs", "fn f() {|\n    a();\n}"), "fn f() {\n    |\n    a();\n}");
        assert_eq!(
            enter("a.rs", "fn f() {\n    g(|x| {|)\n}".replacen("|x|", "x,", 1).as_str()),
            "fn f() {\n    g(x, {\n        |\n    })\n}"
        );
        assert_eq!(enter("a.rs", "fn f() {\n    g(|)\n}"), "fn f() {\n    g(\n        |\n    )\n}");
        assert_eq!(enter("a.rs", "fn f() {\n    a\n        .b();|\n}"), "fn f() {\n    a\n        .b();\n    |\n}");
        assert_eq!(enter("a.rs", "fn f(\n    a: i32,\n) {|\n}"), "fn f(\n    a: i32,\n) {\n    |\n}");
        assert_eq!(enter("a.rs", "fn f() { // a {|\n}"), "fn f() { // a {\n    |\n}");
        assert_eq!(enter("a.rs", "fn f() {\n    a|}"), "fn f() {\n    a\n|}");
        assert_eq!(enter("a.rs", "    a|"), "    a\n    |");
        assert_eq!(enter("a.rs", "  |  a"), "  \n  |  a");
        assert_eq!(enter("a.txt", "  a {| b"), "  a {\n   |b");
        assert_eq!(enter("a.java", "class A {{\n    f(a,|);\n}}"), "class A {{\n    f(a,\n            |);\n}}");
        assert_eq!(enter("a.java", "if (a)|"), "if (a)\n    |");
        assert_eq!(enter("a.java", "if (a)\n    b();|"), "if (a)\n    b();\n|");
        assert_eq!(enter("a.java", "switch (a) {\n    case 1:|\n}"), "switch (a) {\n    case 1:\n        |\n}");
        assert_eq!(enter("a.java", "switch (a) {\n    case 1:\n        b();|\n}"), "switch (a) {\n    case 1:\n        b();\n        |\n}");
        assert_eq!(enter("a.java", "a = \"b|c\";"), "a = \"b\" +\n        \"|c\";");
        assert_eq!(enter("a.rs", "    f(\"b|c\");"), "    f(\"b\n    |c\");");
        assert_eq!(enter("a.rs", "fn f() {\n    f(\n        a,|\n    );\n}"), "fn f() {\n    f(\n        a,\n        |\n    );\n}");
        assert_eq!(enter("a.py", "def f():|"), "def f():\n    |");
        assert_eq!(enter("a.py", "def f():\n    return 1|"), "def f():\n    return 1\n|");
        assert_eq!(enter("a.go", "func f() {|}"), "func f() {\n\t|\n}");
        assert_eq!(enter("a.js", "a {\n  b;\n  if (c) {|}\n}"), "a {\n  b;\n  if (c) {\n    |\n  }\n}");
    }

    /// Checks where Enter puts the caret in a method of a class, or in the class, in Java.
    #[track_caller]
    fn in_java(is_code: bool, text: &str, column: usize) {
        let (before, after) = if is_code { ("class A {\n    void f() {\n        ", "\n    }\n}\n") } else { ("class A {\n    ", "\n}\n") };
        let result = enter("A.java", &format!("{before}{text}{after}"));
        let caret = result.find('|').unwrap();
        assert_eq!(caret - result[..caret].rfind('\n').unwrap() - 1, column, "{result}");
    }

    #[test]
    fn what_is_not_finished_goes_on() {
        for text in ["int a =|", "int a = b +|", "a.b()|", "return|", "return a &&|", "a ?|", "throw new|", "x -> |b;", "int[] a = {1,|"] {
            in_java(true, text, 16);
        }
        for text in ["foo(a)|", "foo(a);|", "if (a) {\n        }|", "label:|", "foo(a|);", "if (a &&|) {\n        }"] {
            in_java(true, text, 8);
        }
        for text in ["if (a)|", "try|", "synchronized (a)|", "switch (a)|"] {
            in_java(true, text, 12);
        }
        in_java(true, "for (int i = 0;|", 13);
        for text in ["int a =|", "class B extends|", "class B extends C |implements D {\n    }", "void f() throws|", "<T extends|"] {
            in_java(false, text, 12);
        }
        for text in ["@A|", "public|", "public void|", "class B|", "enum B {\n    }|", "<T>|", "void f(int a|) {\n    }"] {
            in_java(false, text, 4);
        }
        in_java(false, "void f()|", 8);
        in_java(false, "void f(int a,|", 11);
        assert_eq!(enter("a.java", "import a.|"), "import a.\n        |");
        assert_eq!(enter("a.java", "class A|"), "class A\n|");

        assert_eq!(enter("a.rs", "fn f() {\n    let a = b|\n}"), "fn f() {\n    let a = b\n        |\n}");
        assert_eq!(enter("a.rs", "fn f() {\n    a|\n}"), "fn f() {\n    a\n    |\n}");
        assert_eq!(enter("a.rs", "fn f() {\n    a|.b();\n}"), "fn f() {\n    a\n        |.b();\n}");
        assert_eq!(enter("a.rs", "fn f()\nwhere|"), "fn f()\nwhere\n    |");
        assert_eq!(enter("a.js", "a()\nb =|"), "a()\nb =\n    |");
        assert_eq!(enter("a.js", "a()\nb = c|"), "a()\nb = c\n|");
        assert_eq!(enter("a.js", "a = b| ? c : d"), "a = b\n    |? c : d");
        assert_eq!(enter("a.go", "func f() {\n\ta.b().|\n}"), "func f() {\n\ta.b().\n\t\t|\n}");
        assert_eq!(enter("a.c", "#define A \\|"), "#define A \\\n    |");
        assert_eq!(enter("a.c", "#define A 1|"), "#define A 1\n|");
        assert_eq!(enter("a.cpp", "template <typename T>|"), "template <typename T>\n|");
        assert_eq!(enter("a.cs", "class A {\n    [B]|\n}"), "class A {\n    [B]\n    |\n}");
        assert_eq!(enter("a.sh", "a &&|"), "a &&\n  |");
    }

    #[test]
    fn a_bracket_goes_by_its_line() {
        assert_eq!(enter("a.rs", "fn f() {\n    a\n        .b(|)\n}"), "fn f() {\n    a\n        .b(\n            |\n        )\n}");
        assert_eq!(
            enter("a.rs", "fn f() {\n    a\n        .b(\n            c,|)\n}"),
            "fn f() {\n    a\n        .b(\n            c,\n        |)\n}"
        );
        assert_eq!(enter("a.rs", "use a::{b,| c};"), "use a::{b,\n    |c};");
        assert_eq!(
            enter("a.java", "class A {\n    void f(int a,\n           int b) throws B, C {|\n    }\n}"),
            "class A {\n    void f(int a,\n           int b) throws B, C {\n        |\n    }\n}"
        );
        assert_eq!(enter("a.js", "switch (a) {\n    case 1:| case 2:\n}"), "switch (a) {\n    case 1:\n    |case 2:\n}");
        assert_eq!(enter("a.go", "func f() {\n\ta(`b\nc`,|)\n}"), "func f() {\n\ta(`b\nc`,\n\t\t|)\n}");
        assert_eq!(
            enter("a.tsx", "a = (\n    <b\n        c={d}| e={f}\n    />\n)"),
            "a = (\n    <b\n        c={d}\n        |e={f}\n    />\n)"
        );
    }

    #[test]
    fn a_brace_on_its_own_line_goes_to_its_place() {
        assert_eq!(typed("a.java", "class A {\n    void f()\n            |\n}", '{'), "class A {\n    void f()\n    {|}\n}");
        assert_eq!(typed("a.java", "class A {\n    int[] a =\n|;\n}", '{'), "class A {\n    int[] a =\n            {|};\n}");
        assert_eq!(typed("a.c", "int f(int a,\n      int b)\n      |", '{'), "int f(int a,\n      int b)\n{|}");
        assert_eq!(typed("a.rs", "fn f()\nwhere\n    T: A,\n    |", '{'), "fn f()\nwhere\n    T: A,\n{|}");
        assert_eq!(typed("a.js", "f(a, () =>\n        |)", '{'), "f(a, () =>\n{|})");
        assert_eq!(typed("a.tsx", "a = (\n    <b>\n|\n    </b>\n)", '{'), "a = (\n    <b>\n        {|}\n    </b>\n)");
        // In Java it closes with Enter, as there may be statements for it.
        assert_eq!(
            typed("a.java", "class A {\n    void f() {\n        if (a)\n                |\n    }\n}", '{'),
            "class A {\n    void f() {\n        if (a)\n        {|\n    }\n}"
        );
        assert_eq!(typed("a.java", "class A {\n    void f() {\n        if (a) |\n    }\n}", '{'), "-");
        assert_eq!(
            enter("a.java", "class A {\n    int[] a =\n            {|};\n}"),
            "class A {\n    int[] a =\n            {\n                    |\n            };\n}"
        );
    }

    #[test]
    fn tags_end_themselves() {
        for name in ["a.html", "a.xml", "a.jsx"] {
            let page = |text: &str| if name == "a.jsx" { format!("a = {text};\n") } else { format!("{text}\n") };
            let check = |before: &str, character: char, after: &str| {
                assert_eq!(typed(name, &page(before), character), page(after).replacen("a = -;", "-", 1).replacen("-\n", "-", 1), "{name}");
            };
            check("<b|", '>', "<b>|</b>");
            check("<b c=\"d\"|", '>', "<b c=\"d\">|</b>");
            check("<a><b|</a>", '>', "<a><b>|</b></a>");
            check("<b><b|</b>", '>', "<b><b>|</b></b>");
            check("<b|></b>", '>', "<b>|</b>");
            check("<b|</b>", '>', "-");
            check("<b|", '/', "<b/>|");
            check("<b/|>", '>', "<b/>|");
            check("<b|></b>", '/', "<b/|>");
            check("<a><b>c<|</a>", '/', "<a><b>c</b>|</a>");
            check("<b>\n        <|", '/', "<b>\n</b>|");
        }
        assert_eq!(typed("a.html", "<br|", '>'), "-");
        assert_eq!(typed("a.xml", "<br|", '>'), "<br>|</br>");
        assert_eq!(typed("a.html", "<script>if (a|</script>", '>'), "-");
        assert_eq!(typed("a.html", "<!-- <b| -->", '>'), "-");
        assert_eq!(typed("a.html", "<b>|</b>", '('), "-");
        assert_eq!(typed("a.tsx", "const a = useState<string|", '>'), "-");
        assert_eq!(typed("a.tsx", "const a = (b) =|", '>'), "-");
        assert_eq!(typed("a.jsx", "const a = <b c={d =|}></b>", '>'), "-");
        assert_eq!(typed("a.jsx", "const a = <b> </b>; const c = a |", '/'), "-");
        assert_eq!(typed("a.jsx", "const a = <>b<|", '/'), "const a = <>b</>|");
        assert_eq!(typed("a.jsx", "const a = <ul>{b.map(c => <li|)}</ul>;", '>'), "const a = <ul>{b.map(c => <li>|</li>)}</ul>;");
        assert_eq!(typed("a.html", "<b c|>", '='), "<b c=\"|\">");
        assert_eq!(typed("a.html", "<b c|=\"\">", '='), "-");
        assert_eq!(typed("a.html", "<b|>", '='), "-");
        assert_eq!(typed("a.xml", "<|", '?'), "<?| ?>");
    }

    #[test]
    fn enter_between_tags() {
        assert_eq!(enter("a.html", "<div>|</div>"), "<div>\n    |\n</div>");
        assert_eq!(enter("a.html", "<body>|</body>"), "<body>\n|\n</body>");
        assert_eq!(enter("a.html", "<div>|a</div>"), "<div>\n    |a</div>");
        assert_eq!(enter("a.html", "<div>\n    <br>|\n</div>"), "<div>\n    <br>\n    |\n</div>");
        assert_eq!(enter("a.html", "<div a=\"b\"| c=\"d\"></div>"), "<div a=\"b\"\n     |c=\"d\"></div>");
        assert_eq!(enter("a.html", "<p>|"), "<p>\n    |");
        assert_eq!(enter("a.html", "<style>\n    a {|}\n</style>"), "<style>\n    a {\n        |\n    }\n</style>");
        assert_eq!(enter("a.tsx", "a = (\n    <b>|</b>\n)"), "a = (\n    <b>\n        |\n    </b>\n)");
        assert_eq!(enter("a.tsx", "a = (\n    <b>\n        {c}|\n    </b>\n)"), "a = (\n    <b>\n        {c}\n        |\n    </b>\n)");
        assert_eq!(enter("a.tsx", "a = <b\n    c={d}|\n/>"), "a = <b\n    c={d}\n    |\n/>");
    }

    #[test]
    fn enter_continues_comments() {
        assert_eq!(enter("a.rs", "    // a |b"), "    // a \n    // |b");
        assert_eq!(enter("a.rs", "/// a| b\nfn f() {}"), "/// a\n/// |b\nfn f() {}");
        assert_eq!(enter("a.rs", "// a|\n"), "// a\n|\n");
        assert_eq!(enter("a.java", "  /**|\n  void f() {}"), "  /**\n   * |\n   */\n  void f() {}");
        assert_eq!(enter("a.java", "/*|\nint a;"), "/*\n|\n */\nint a;");
        assert_eq!(enter("a.java", "/**\n * a|\n */\nint a;"), "/**\n * a\n * |\n */\nint a;");
        assert_eq!(enter("a.java", "/** a|\n */\nint a;"), "/** a\n * |\n */\nint a;");
        assert_eq!(enter("a.java", "/** | */\nint a;"), "/** \n * | */\nint a;");
    }

    #[test]
    fn backspace_follows_the_indentation() {
        assert_eq!(backspace("a.rs", "fn f() {\n            |a\n}"), "fn f() {\n    |a\n}");
        assert_eq!(backspace("a.rs", "fn f() {\n    a();\n    |\n}"), "fn f() {\n    a();|\n}");
        assert_eq!(backspace("a.rs", "fn f() {\n\n    |a\n}"), "fn f() {\n    |a\n}");
        assert_eq!(backspace("a.rs", "fn f() {\n    a\n    |b\n}"), "fn f() {\n    a |b\n}");
        assert_eq!(backspace("a.py", "if a:\n        |b"), "if a:\n    |b");
        assert_eq!(backspace("a.txt", "a\n    |b"), "-");
    }

    #[test]
    fn end_goes_to_the_indentation_of_a_blank_line() {
        let end = |text| after("a.rs", text, |code, selection| code.line_end(selection.start));
        assert_eq!(end("fn f() {\n|\n}"), "fn f() {\n    |\n}");
        assert_eq!(end("fn f() {\n|        \n}"), "fn f() {\n    |    \n}");
        assert_eq!(end("fn f() {\n    a();\n  |\n}"), "fn f() {\n    a();\n    |\n}");
        assert_eq!(end("fn f() {\n    |a();\n}"), "-");
    }

    #[test]
    fn the_indentation_in_use_is_found() {
        let style = |text: &str| indent_style(&Document::from_text(text), None);
        assert_eq!(style("a\n  b\n    c\n  d\n"), (2, false));
        assert_eq!(style("a\n\tb\n\t\tc\n"), (4, true));
        assert_eq!(style("a\nb\n"), (4, false));
        assert_eq!(style("/*\n * a\n */\na\n    b\n"), (4, false));
    }
}
