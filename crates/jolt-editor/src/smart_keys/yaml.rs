// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/yaml/src/smart/YAMLEnterAtIndentHandler.java
// - plugins/yaml/src/smart/YAMLEmptySequenceItemBackspaceHandler.kt
// - plugins/yaml/src/formatter/YAMLHyphenTypedHandler.java
// - plugins/yaml/src/formatter/YAMLFormattingContext.java (where a new line goes)

//! What Enter, Backspace and a typed `- ` do in YAML, where the indentation is the structure.
//!
//! IntelliJ asks its syntax tree. Here the lines tell, as a file seldom parses while it is written.

use std::ops::Range;

use jolt_syntax::Literal;

use super::{Code, Edit, IndentStyle, is_blank};

/// What a key or an item's hyphen has after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    /// Nothing, or only an anchor or a tag.
    Empty,
    /// `|` or `>`, whose text comes in the next lines.
    Block,
    Text,
}

/// What a line starts: items, and at most one key.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Line {
    /// The columns of the hyphens before anything else.
    pub hyphens: Vec<usize>,
    /// Whether a value or key can start at its end, rather than go on.
    is_open: bool,
    pub key: Option<usize>,
    pub colon: Option<usize>,
    /// The value of the key, else of the last item.
    value: Value,
    has_comment: bool,
}

impl Line {
    pub fn read(line: &str) -> Self {
        let line: Vec<char> = line.chars().collect();
        let ends_word = |at: usize| line.get(at).is_none_or(|c| is_blank(*c));
        let skip = |mut at: usize| {
            while line.get(at).is_some_and(|c| is_blank(*c)) {
                at += 1;
            }
            at
        };
        let mut hyphens = Vec::new();
        let mut at = skip(0);
        while line.get(at) == Some(&'-') && ends_word(at + 1) {
            hyphens.push(at);
            at = skip(at + 1);
        }
        let start = at;
        let (mut key, mut colon) = (None, None);
        let mut value = at;
        let mut comment = None;
        // Whether a quote here starts a string, and whether this is in an anchor or tag, after which one can.
        let (mut starts, mut in_property) = (true, false);
        while let Some(&c) = line.get(at) {
            match c {
                '"' | '\'' if starts => {
                    at += 1;
                    while let Some(&inner) = line.get(at)
                        && inner != c
                    {
                        at += if inner == '\\' && c == '"' { 2 } else { 1 };
                    }
                }
                '#' if at == 0 || is_blank(line[at - 1]) => {
                    comment = Some(at);
                    break;
                }
                // What is in brackets isn't the line's own key.
                ':' if key.is_none() && ends_word(at + 1) && !line.get(start).is_some_and(|c| matches!(c, '[' | '{')) => {
                    (key, colon) = (Some(start), Some(at));
                    value = skip(at + 1);
                }
                _ => {}
            }
            if is_blank(c) {
                starts |= in_property;
                in_property = false;
            } else {
                in_property |= starts && matches!(c, '&' | '!');
                starts = matches!(c, '[' | '{' | ',' | ':');
            }
            at += 1;
        }
        let end = comment.unwrap_or(line.len()).max(value);
        let text: String = line[value.min(line.len())..end.min(line.len())].iter().collect();
        let mut words = text.split_whitespace().skip_while(|word| word.starts_with(['&', '!'])).peekable();
        let value = match (words.next(), words.next()) {
            (None, _) => Value::Empty,
            (Some(word), None) if word.starts_with(['|', '>']) && word[1..].chars().all(|c| matches!(c, '0'..='9' | '+' | '-')) => {
                Value::Block
            }
            _ => Value::Text,
        };
        let is_open = starts && comment.is_none() && line.last().is_none_or(|c| is_blank(*c) || matches!(c, '[' | '{' | ','));
        Self { hyphens, is_open, key, colon, value, has_comment: comment.is_some() }
    }

    /// The key itself, in the text that the line was read from.
    pub fn key_text(&self, line: &str) -> Option<String> {
        let (start, end) = (self.key?, self.colon?);
        Some(line.chars().skip(start).take(end - start).collect::<String>().trim_end().to_owned())
    }

    pub fn is_empty_key(&self) -> bool {
        self.key.is_some() && self.value == Value::Empty
    }

    /// The column of what the line's value belongs to.
    fn owner(&self) -> Option<usize> {
        self.key.or_else(|| self.hyphens.last().copied())
    }
}

/// Where a new line goes.
struct Place {
    column: usize,
    /// It is for another item of the same list.
    hyphen: bool,
}

impl Code<'_> {
    pub fn is_yaml(&self) -> bool {
        self.language() == "yaml"
    }

    fn column(&self, offset: usize) -> usize {
        offset - self.line_start(offset)
    }

    /// Whether `offset` is in quotes. The text of a block scalar is a string for the grammar too.
    pub(super) fn is_quoted_in_yaml(&self, offset: usize) -> bool {
        let literal = self.literal_around(offset).filter(|(_, kind)| *kind == Literal::String);
        literal.is_some_and(|(literal, _)| matches!(self.at(literal.start), Some('"' | '\'')))
    }

    /// The lines above the one that starts at `start`, from there up: where each starts and its text, without those that are blank
    /// or only a comment.
    pub(super) fn lines_above(&self, start: usize) -> impl Iterator<Item = (usize, String)> + '_ {
        let mut start = start;
        std::iter::from_fn(move || {
            loop {
                let end = start.checked_sub(1)?;
                start = self.line_start(end);
                let line = self.document.text(start, end);
                if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
                    return Some((start, line));
                }
            }
        })
    }

    /// The first line below `offset`'s that has more than a comment.
    fn line_below(&self, offset: usize) -> Option<String> {
        let rope = self.document.rope();
        let lines = rope.lines_at(rope.char_to_line(offset) + 1).map(|line| line.to_string());
        lines.map(|line| line.trim_end().to_owned()).find(|line| !line.is_empty() && !line.trim_start().starts_with('#'))
    }

    /// The lines above `line` that are indented by `most` columns or less, from there up, without comments. The others aren't read,
    /// as there may be very many.
    fn outer_lines(&self, line: usize, most: usize) -> impl Iterator<Item = (usize, String)> + '_ {
        let indents = self.document.line_indents();
        let lines = (0..line).rev().filter(move |line| indents(*line).is_some_and(|indent| indent <= most));
        lines.map(|line| (line, self.document.line(line))).filter(|(_, text)| !text.trim_start().starts_with('#'))
    }

    /// The column of the text of a block scalar (`|` or `>`) that the line of `offset` is in.
    pub(super) fn block_text_column(&self, offset: usize) -> Option<usize> {
        let (line, _) = self.document.position_of(offset);
        let mut column = indent_of(&self.document.line(line));
        // The line with the key is the first further left, unless that is text too.
        while column > 0 {
            let (above, text) = self.outer_lines(line, column - 1).next()?;
            let read = Line::read(&text);
            if let Some(owner) = read.owner().filter(|_| read.value == Value::Block) {
                let indents = self.document.line_indents();
                let first = (above + 1..line).find_map(indents);
                // What stands no deeper than the key is no longer its text.
                return (column > owner).then(|| first.unwrap_or(indent_of(&self.document.line(line))));
            }
            column = indent_of(&text);
        }
        None
    }

    /// Where the line after a caret goes, with nothing or `rest` after it. None leaves it to the rules for all languages.
    fn yaml_place(&self, caret: usize, rest: Option<char>) -> Option<Place> {
        let style = IndentStyle::of(self.style_of, self.typing);
        let at = |column| Some(Place { column, hyphen: false });
        let start = self.line_start(caret);
        if let Some(column) = self.block_text_column(caret) {
            return at(column);
        }
        let text = self.document.text(start, caret);
        let own = indent_of(&text);
        if text.trim_start().starts_with('#') {
            // As if it weren't there.
            let below = self.line_below(caret).map_or(0, |line| indent_of(&line));
            let (above, line) = self.lines_above(start).next()?;
            let end = above + line.trim_end().chars().count();
            let Some(place) = self.yaml_place(end, None) else { return at(own) };
            let line = Line::read(&line);
            let column = line.owner().filter(|_| line.value == Value::Empty).unwrap_or(place.column);
            return Some(Place { column: column.max(below), hyphen: place.hyphen });
        }
        let line = Line::read(&text);
        if let Some(open) = self.open_around(caret) {
            return self.place_in_brackets(open, caret, rest, &style);
        }
        let Some(owner) = line.owner() else {
            // A text over several lines, or one that isn't a key yet.
            let line = self.document.position_of(caret).0;
            let above = own.checked_sub(1).and_then(|most| self.outer_lines(line, most).next()).map(|(_, above)| Line::read(&above));
            return match above.and_then(|above| above.owner().filter(|_| above.value == Value::Text)) {
                Some(owner) => at(owner),
                None if rest == Some(':') => at(own + style.level),
                None => at(own),
            };
        };
        if rest.is_some() {
            // A word of an item broken in two makes two items.
            let is_word = line.key.is_none() && line.value == Value::Text && !text.ends_with(is_blank) && self.at(caret) == rest;
            return match is_word && rest != Some(':') {
                true => Some(Place { column: owner, hyphen: true }),
                false => at(owner + style.level),
            };
        }
        match line.value {
            // A key with a comment has no value for IntelliJ's formatter, unless there is one below.
            Value::Empty
                if line.has_comment && line.key.is_some() && self.line_below(caret).is_none_or(|below| indent_of(&below) <= owner) =>
            {
                at(owner)
            }
            Value::Empty | Value::Block => at(owner + style.level),
            Value::Text => {
                // One at the margin of the last line isn't in the list for IntelliJ, nor is one after a list's first in a line.
                let is_last = owner == 0 && self.line_end_offset(caret) == self.document.len_chars();
                Some(Place { column: owner, hyphen: line.key.is_none() && line.hyphens.len() == 1 && !is_last })
            }
        }
    }

    fn place_in_brackets(&self, open: usize, caret: usize, rest: Option<char>, style: &IndentStyle) -> Option<Place> {
        let at = |column| Some(Place { column, hyphen: false });
        let (bracket, _) = self.brackets[open];
        if self.line_start(bracket) != self.line_start(caret) {
            return None;
        }
        let owner = Line::read(&self.document.text(self.line_start(bracket), bracket)).owner().unwrap_or_else(|| self.column(bracket));
        if self.last_code_before(caret) == Some(bracket) {
            at(owner + style.level)
        } else if rest.is_some_and(|rest| matches!(rest, ']' | '}')) {
            at(owner)
        } else {
            // `getContinuationWithoutFirstIndent`.
            at(owner + 2 * style.level)
        }
    }

    pub(super) fn enter_in_yaml(&self, selection: &Range<usize>, rest: usize, rest_character: Option<char>) -> Option<Edit> {
        let caret = selection.start;
        if let Some(range) = self.empty_item_before(caret).filter(|_| selection.is_empty() && !self.at(caret).is_some_and(is_blank)) {
            return Some(Edit::new(range, String::new(), 0));
        }
        let style = IndentStyle::of(self.style_of, self.typing);
        let edit = |end: usize, column: usize, tail: &str| {
            let text = format!("\n{}{tail}", " ".repeat(column));
            let caret = text.chars().count();
            Edit::new(caret_range(selection, end), text, caret)
        };
        if let Some((literal, _)) = self.literal_around(caret).filter(|_| self.is_quoted_in_yaml(caret)) {
            let start = self.line_start(caret);
            let owner = Line::read(&self.document.text(start, literal.start.max(start))).owner();
            let own = indent_of(&self.document.text(start, caret));
            return Some(edit(selection.end, if literal.start < start { own } else { owner.unwrap_or(own) }, ""));
        }
        let place = self.yaml_place(caret, rest_character)?;
        let edit = edit(rest, place.column, if place.hyphen { "- " } else { "" });
        // Brackets that end right here get a line of their own.
        if let Some(open) = self.open_around(caret)
            && self.last_code_before(caret) == Some(self.brackets[open].0)
            && matches!(rest_character, Some(']' | '}'))
        {
            let outer = " ".repeat(place.column.saturating_sub(style.level));
            return Some(Edit { text: format!("{}\n{outer}", edit.text), ..edit });
        }
        Some(edit)
    }

    /// Where a blank line that starts at `start` is to be indented to.
    pub(super) fn blank_line_in_yaml(&self, start: usize) -> usize {
        let above = self.lines_above(start).next().map(|(above, line)| above + line.trim_end().chars().count());
        above.and_then(|end| self.yaml_place(end, None)).map_or(0, |place| place.column)
    }

    /// Whether a bracket or quote typed at `caret` starts something, and isn't a sign in a text.
    pub(super) fn starts_in_yaml(&self, caret: usize) -> bool {
        Line::read(&self.document.text(self.line_start(caret), caret)).is_open && self.block_text_column(caret).is_none()
    }

    /// The hyphen and space right before `caret`, as an item without anything.
    fn hyphen_before(&self, caret: usize) -> Option<usize> {
        let line = self.document.text(self.line_start(caret), caret);
        let read = Line::read(&line);
        let hyphen = *read.hyphens.last()?;
        (read.key.is_none() && hyphen + 2 == line.chars().count() && self.literal_around(caret).is_none()).then_some(hyphen)
    }

    /// What Enter takes away after an item's hyphen: the hyphen, and what the list is indented by.
    fn empty_item_before(&self, caret: usize) -> Option<Range<usize>> {
        let hyphen = self.hyphen_before(caret)?;
        let start = self.line_start(caret);
        let hyphens = Line::read(&self.document.text(start, caret)).hyphens;
        let parent = match hyphens.len().checked_sub(2) {
            Some(outer) => hyphens[outer],
            None => {
                let mut above = self.outer_lines(self.document.position_of(caret).0, hyphen).map(|(_, line)| Line::read(&line));
                let owner = above.find_map(|line| {
                    let key = line.key.filter(|key| *key < hyphen || *key == hyphen && line.value != Value::Text);
                    key.or_else(|| line.hyphens.iter().copied().rfind(|outer| *outer < hyphen))
                });
                owner.unwrap_or(0)
            }
        };
        Some((caret - 2).saturating_sub(hyphen - parent).max(start)..caret)
    }

    /// `YAMLEmptySequenceItemBackspaceHandler`, and what Backspace does in the text of a block scalar, which is no string here.
    pub(super) fn backspace_in_yaml(&self, caret: usize) -> Option<Edit> {
        if self.hyphen_before(caret).is_some() {
            return Some(Edit::new(caret - 2..caret, String::new(), 0));
        }
        None
    }

    /// `YAMLHyphenTypedHandler`: a list's first hyphen goes to its place when a space follows.
    pub(super) fn space_after_hyphen(&self, caret: usize) -> Option<Edit> {
        let start = self.line_start(caret);
        let text = self.document.text(start, caret);
        let column = indent_of(&text);
        if text.trim_start() != "-"
            || !self.at(caret).is_none_or(|c| matches!(c, '\n' | '\r'))
            || self.literal_around(caret).is_some()
            || self.open_around(caret).is_some()
            || self.block_text_column(caret).is_some()
        {
            return None;
        }
        let next = self.line_below(caret).map(|line| (indent_of(&line), Line::read(&line)));
        if next.is_some_and(|(indent, line)| indent == column && !line.hyphens.is_empty()) {
            return None;
        }
        let style = IndentStyle::of(self.style_of, self.typing);
        let place = match self.lines_above(start).next() {
            None => 0,
            Some((_, above)) => {
                let above = Line::read(&above);
                let owner = above.owner().filter(|_| above.value == Value::Empty)?;
                let is_in = if above.key.is_some() { owner <= column } else { owner < column };
                is_in.then_some(owner + style.level)?
            }
        };
        let text = format!("{}- ", " ".repeat(place));
        let length = text.chars().count();
        (place != column).then(|| Edit::new(start..caret, text, length))
    }
}

fn caret_range(selection: &Range<usize>, end: usize) -> Range<usize> {
    selection.start..end.max(selection.end)
}

pub(super) fn indent_of(line: &str) -> usize {
    line.chars().take_while(|c| is_blank(*c)).count()
}
