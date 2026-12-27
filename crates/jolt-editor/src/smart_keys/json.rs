// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - json/src/com/intellij/json/editor/JsonEnterHandler.java
// - json/src/com/intellij/json/editor/JsonTypedHandler.java
// - json/src/com/intellij/json/editor/JsonCopyPastePostProcessor.java
// - json/src/com/intellij/json/editor/JsonCopyPasteProcessor.java

//! The commas, quotes and blanks that come and go while typing and pasting JSON. IntelliJ asks the syntax tree with its errors;
//! here the brackets, names and values around the caret tell.

use std::ops::Range;

use jolt_syntax::Literal;

use super::{Code, Edit, SmartKeysSettings};
use crate::Document;
use crate::statement_moving::PARSE_BUDGET;

/// The characters read before and after a place.
const REACH: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open(char),
    Close(char),
    Comma,
    Colon,
    Text,
    /// A number, `true` or a name without quotes.
    Word,
    Comment,
}

#[derive(Debug, Clone)]
struct Token {
    range: Range<usize>,
    kind: Kind,
}

/// What a text is made of. Places in it are numbers of tokens.
struct Tokens(Vec<Token>);

impl Tokens {
    fn kind(&self, at: Option<usize>) -> Option<Kind> {
        self.0.get(at?).map(|token| token.kind)
    }

    fn before(&self, at: usize) -> Option<Kind> {
        self.kind(at.checked_sub(1))
    }

    /// The first token that ends after `offset`.
    fn after(&self, offset: usize) -> usize {
        self.0.partition_point(|token| token.range.end <= offset)
    }

    /// The bracket around a token.
    fn container(&self, at: usize) -> Option<usize> {
        let mut depth = 0;
        for index in (0..at).rev() {
            match self.0[index].kind {
                Kind::Close(_) => depth += 1,
                Kind::Open(_) if depth == 0 => return Some(index),
                Kind::Open(_) => depth -= 1,
                _ => {}
            }
        }
        None
    }

    fn is_in(&self, at: usize, bracket: char) -> bool {
        self.kind(self.container(at)) == Some(Kind::Open(bracket))
    }

    /// The last token of the value that starts at one.
    fn value_end(&self, start: usize) -> Option<usize> {
        match self.kind(Some(start))? {
            Kind::Text | Kind::Word => Some(start),
            Kind::Open(_) => {
                let mut depth = 0;
                (start..self.0.len()).find(|index| {
                    match self.0[*index].kind {
                        Kind::Open(_) => depth += 1,
                        Kind::Close(_) => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                })
            }
            _ => None,
        }
    }

    /// The first token of the value that ends at one.
    fn value_start(&self, end: usize) -> Option<usize> {
        match self.kind(Some(end))? {
            Kind::Text | Kind::Word => Some(end),
            Kind::Close(_) => self.container(end),
            _ => None,
        }
    }

    /// Whether a token is a property's name, with a colon after it or not.
    fn is_name(&self, at: usize) -> bool {
        matches!(self.kind(Some(at)), Some(Kind::Text | Kind::Word)) && self.before(at) != Some(Kind::Colon) && self.is_in(at, '{')
    }

    fn is_property_value(&self, start: usize) -> bool {
        self.before(start) == Some(Kind::Colon) && self.is_in(start, '{')
    }

    /// Whether a property with a value ends at a token.
    fn ends_property(&self, end: usize) -> bool {
        self.value_start(end).is_some_and(|start| self.is_property_value(start))
    }

    /// The property or the entry of an array that a token belongs to (`getParentPropertyOrArrayItem`).
    fn item(&self, at: usize) -> Option<(usize, usize)> {
        let (start, end) = match self.kind(Some(at))? {
            Kind::Open(_) | Kind::Text | Kind::Word => (at, self.value_end(at)?),
            Kind::Close(_) => (self.value_start(at)?, at),
            _ => return None,
        };
        if self.is_property_value(start) {
            return Some((start.checked_sub(2)?, end));
        }
        if self.is_name(start) && self.kind(Some(end + 1)) == Some(Kind::Colon) {
            return Some((start, self.value_end(end + 2)?));
        }
        self.is_in(start, '[').then_some((start, end))
    }
}

/// A text with changes, and how much of it is still the same.
struct Changed {
    document: Document,
    /// The characters before the first change, and after the last.
    before: usize,
    after: usize,
}

impl Changed {
    fn new(document: &Document) -> Self {
        Self { document: document.clone(), before: usize::MAX, after: usize::MAX }
    }

    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.before = self.before.min(range.start);
        self.after = self.after.min(self.document.len_chars() - range.end);
        self.document.replace(range.start, range.end, text);
    }

    /// The changes as one, with the caret at a place in the new text.
    fn edit(self, original: &Document, caret: usize) -> Edit {
        let (before, after) = (self.before.min(caret), self.after);
        let text = self.document.text(before, self.document.len_chars() - after);
        Edit::new(before..original.len_chars() - after, text, caret - before)
    }
}

impl Code<'_> {
    pub(super) fn is_json(&self) -> bool {
        self.language() == "json"
    }

    /// The tokens around a range.
    fn json_tokens(&self, around: Range<usize>) -> Tokens {
        let end = (around.end + REACH).min(self.document.len_chars());
        let mut at = around.start.saturating_sub(REACH);
        let mut literals = self.literals.iter().peekable();
        let mut tokens: Vec<Token> = Vec::new();
        while at < end
            && let Some(c) = self.at(at)
        {
            while literals.next_if(|(literal, _)| literal.end <= at).is_some() {}
            if let Some((literal, kind)) = literals.peek().filter(|(literal, _)| literal.start <= at) {
                let kind = if *kind == Literal::String { Kind::Text } else { Kind::Comment };
                tokens.push(Token { range: literal.clone(), kind });
                at = literal.end;
                continue;
            }
            let kind = match c {
                '{' | '[' => Kind::Open(c),
                '}' | ']' => Kind::Close(c),
                ',' => Kind::Comma,
                ':' => Kind::Colon,
                // One that isn't closed.
                '"' => {
                    let line_end = self.line_end_offset(at);
                    tokens.push(Token { range: at..line_end, kind: Kind::Text });
                    at = line_end;
                    continue;
                }
                _ => Kind::Word,
            };
            if !c.is_whitespace() {
                match tokens.last_mut() {
                    Some(last) if kind == Kind::Word && last.kind == Kind::Word && last.range.end == at => last.range.end += 1,
                    _ => tokens.push(Token { range: at..at + 1, kind }),
                }
            }
            at += 1;
        }
        Tokens(tokens)
    }

    /// `JsonEnterHandler`: Enter goes on after the value, with the comma that is missing there.
    pub(super) fn enter_in_json(&self, caret: usize) -> Option<Edit> {
        if !self.settings.json.comma_on_enter {
            return None;
        }
        let tokens = self.json_tokens(caret..caret);
        let next = tokens.after(caret);
        let token = tokens.0.get(next)?;
        let is_at = token.range.start <= caret;
        let end_of = |at: usize| tokens.0[at].range.end;
        // Where a comma goes, and the caret.
        let (comma, place) = match (token.kind, next.checked_sub(1)) {
            // `handleComma`
            (Kind::Comma, Some(before)) if tokens.ends_property(before) => (None, token.range.end),
            (Kind::Close('}'), Some(before)) if tokens.ends_property(before) => {
                let end = end_of(before);
                let is_below = !is_at && self.document.text(end, token.range.start).contains('\n');
                (is_below.then_some(end), end + usize::from(is_below))
            }
            (Kind::Text | Kind::Word, Some(before))
                if !is_at && tokens.is_name(next) && (tokens.ends_property(before) || tokens.is_name(before)) =>
            {
                (Some(end_of(before)), end_of(before) + 1)
            }
            // `handleJsonValue`
            (kind, _) => {
                let start = match kind {
                    Kind::Text | Kind::Word | Kind::Open(_) if is_at => next,
                    Kind::Colon | Kind::Comment if is_at => return None,
                    _ => tokens.container(next)?,
                };
                let end = tokens.value_end(start).filter(|_| tokens.is_property_value(start))?;
                let following = tokens.kind(Some(end + 1));
                match tokens.0[start].kind {
                    Kind::Open(_) if matches!(following, Some(Kind::Text | Kind::Word)) => (Some(end_of(end)), caret),
                    Kind::Open(_) => return None,
                    _ if following == Some(Kind::Comma) => (None, end_of(end + 1)),
                    _ => (Some(end_of(end)), end_of(end) + 1),
                }
            }
        };
        if comma.is_none() && place == caret {
            return None;
        }
        let mut changed = Changed::new(self.document);
        if let Some(comma) = comma.filter(|comma| *comma < self.document.len_chars()) {
            changed.replace(comma..comma, ",");
            changed.document.parse(Some(PARSE_BUDGET));
        }
        let place = place.min(changed.document.len_chars());
        let enter = Code::new(&changed.document, place..place, self.settings).styled_as(self.style_of).enter_here(place..place);
        changed.replace(enter.range.clone(), &enter.text);
        Some(changed.edit(self.document, enter.range.start + enter.caret))
    }

    /// What typing a character does here, if there is more to it than in other languages.
    pub(super) fn typed_in_json(&self, selection: &Range<usize>, forward: bool, character: char) -> Option<Edit> {
        let caret = selection.start;
        match character {
            ':' | ',' if selection.is_empty() => {
                let around = self.literal_around(caret).map(|(literal, kind)| (literal, *kind));
                match around {
                    Some((literal, Literal::String)) => self.moved_out_of_quotes(literal, caret, character),
                    None if character == ':' => self.colon_after_name(caret),
                    _ => None,
                }
            }
            '{' | '[' | '"' | '\'' => {
                let mut edit = self.typed_here(selection.clone(), forward, character)?;
                // `processPairedBracesComma`
                if edit.closes && self.settings.json.comma_after_pair {
                    let tokens = self.json_tokens(selection.clone());
                    let next = tokens.after(selection.end);
                    let before = tokens.0.partition_point(|token| token.range.end <= caret);
                    let following = tokens.kind(Some(next)).filter(|_| tokens.0[next].range.start >= selection.end);
                    let is_missing = match tokens.before(before) {
                        Some(Kind::Colon) => matches!(following, Some(Kind::Text | Kind::Word)) && tokens.is_in(before, '{'),
                        Some(Kind::Open('[') | Kind::Comma) if tokens.is_in(before, '[') => {
                            matches!(following, Some(Kind::Text | Kind::Word | Kind::Open(_)))
                        }
                        _ => false,
                    };
                    if is_missing {
                        edit.text.push(',');
                        edit.after = 1;
                    }
                }
                Some(edit)
            }
            _ => None,
        }
    }

    /// `handleMoveOutsideQuotes`, for a character typed before a string's closing quote.
    fn moved_out_of_quotes(&self, literal: &Range<usize>, caret: usize, character: char) -> Option<Edit> {
        let is_asked = if character == ':' { self.settings.json.colon_out } else { self.settings.json.comma_out };
        if !is_asked || caret + 1 != literal.end || self.at(caret) != Some('"') || self.at(literal.end) == Some(character) {
            return None;
        }
        let tokens = self.json_tokens(literal.clone());
        let at = tokens.after(literal.start);
        let fits = if character == ':' { tokens.is_name(at) } else { tokens.is_property_value(at) || tokens.is_in(at, '[') };
        if !fits {
            return None;
        }
        let has_blank = self.at(literal.end).is_some_and(|c| c.is_whitespace() && c != '\n');
        let is_spaced = character == ':' && self.settings.json.space_after_colon && !has_blank;
        let text = format!("\"{character}{}", if is_spaced { " " } else { "" });
        let place = text.chars().count();
        Some(Edit { spaced: is_spaced, ..Edit::new(caret..caret + 1, text, place) })
    }

    /// A colon after a property's name: quotes for the name and a blank after it (`addPropertyNameQuotesIfNeeded` and
    /// `addWhiteSpaceAfterColonIfNeeded`).
    fn colon_after_name(&self, caret: usize) -> Option<Edit> {
        let tokens = self.json_tokens(caret..caret);
        let at = tokens.0.partition_point(|token| token.range.end <= caret).checked_sub(1)?;
        if !tokens.is_name(at) {
            return None;
        }
        let name = &tokens.0[at];
        let text = self.document.text(name.range.start, name.range.end);
        let is_plain = name.kind == Kind::Word
            && !matches!(text.as_str(), "true" | "false" | "null")
            && text.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '-'))
            && text.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '$'));
        let quotes = is_plain && self.settings.json.quote_names;
        let has_blank = self.at(caret).is_some_and(|c| c.is_whitespace() && c != '\n');
        let is_spaced = self.settings.json.space_after_colon && !has_blank;
        if !quotes && !is_spaced {
            return None;
        }
        let colon = if is_spaced { ": " } else { ":" };
        let (start, text) = if quotes {
            (name.range.start, format!("\"{text}\"{}{colon}", self.document.text(name.range.end, caret)))
        } else {
            (caret, colon.to_owned())
        };
        let place = text.chars().count();
        Some(Edit { spaced: is_spaced, ..Edit::new(start..caret, text, place) })
    }

    /// Whether a range is in the quotes of one string, where text is escaped (`getSingleElementFromSelectionOrNull`).
    pub fn is_in_json_string(&self, range: &Range<usize>) -> bool {
        let inside = |literal: &Range<usize>| literal.start < range.start && range.end < literal.end;
        self.is_json()
            && self.settings.json.escape_pasted
            && self.literals.iter().any(|(literal, kind)| *kind == Literal::String && inside(literal))
    }
}

/// `fixCommasOnPaste`: puts the commas between what was pasted and what is around it right.
pub(crate) fn with_commas(document: &Document, pasted: Edit, settings: SmartKeysSettings) -> Edit {
    let is_json = document.syntax().is_some_and(|syntax| syntax.language().name == "json");
    if !is_json || !settings.json.commas_on_paste || pasted.text.trim().is_empty() {
        return pasted;
    }
    let mut changed = Changed::new(document);
    changed.replace(pasted.range.clone(), &pasted.text);
    changed.document.parse(Some(PARSE_BUDGET));
    let mut caret = pasted.range.start + pasted.caret;
    let bounds = pasted.range.start..pasted.range.start + pasted.text.chars().count();
    let changes = {
        let code = Code::new(&changed.document, bounds.clone(), settings);
        if code.is_in_literal(bounds.start) {
            return pasted;
        }
        commas_of(&code.json_tokens(bounds.clone()), &bounds)
    };
    if changes.is_empty() {
        return pasted;
    }
    for (range, text) in changes {
        if range.end < caret || !range.is_empty() && range.end <= caret {
            caret = (caret + text.len()).saturating_sub(range.len());
        }
        changed.replace(range, text);
    }
    changed.edit(document, caret)
}

/// The commas that are missing or too much at both ends of `bounds`, the last one first.
fn commas_of(tokens: &Tokens, bounds: &Range<usize>) -> Vec<(Range<usize>, &'static str)> {
    let is_inside = |at: &usize| tokens.0.get(*at).is_some_and(|token| token.range.start < bounds.end && token.range.start >= bounds.start);
    let mut changes = Vec::new();
    // `fixTrailingComma`
    let last = tokens.0.partition_point(|token| token.range.start < bounds.end).checked_sub(1).filter(is_inside);
    if let Some(last) = last {
        if tokens.0[last].kind == Kind::Comma {
            if matches!(tokens.kind(Some(last + 1)), Some(Kind::Close(_))) {
                changes.push((tokens.0[last].range.clone(), ""));
            }
        } else if let Some((_, end)) = tokens.item(last)
            && matches!(tokens.kind(Some(end + 1)), Some(Kind::Text | Kind::Word | Kind::Open(_)))
        {
            let end = tokens.0[end].range.end;
            changes.push((end..end, ","));
        }
    }
    // `fixLeadingComma`
    let first = Some(tokens.0.partition_point(|token| token.range.start < bounds.start)).filter(is_inside);
    if let Some((start, _)) = first.and_then(|first| tokens.item(first))
        && matches!(tokens.before(start), Some(Kind::Text | Kind::Word | Kind::Close(_)))
    {
        let end = tokens.0[start - 1].range.end;
        changes.push((end..end, ","));
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::super::tests::{after, enter, typed};
    use super::*;

    /// From IntelliJ's `JsonTypingHandlingTest`, but where it formats the object, and what its editor does.
    #[test]
    fn enter_adds_commas() {
        let cases = [
            ("{\"a\": true|\n}", "{\"a\": true,\n  |\n}"),
            ("{\"a\": tr|ue}", "{\"a\": true,\n|}"),
            ("{\"a\": {|}}", "{\"a\": {\n  |\n}}"),
            ("{\"a\": {|} \"b\": 5}", "{\"a\": {\n  |\n}, \"b\": 5}"),
            ("{\"a\": {}|\n}", "{\"a\": {},\n  |\n}"),
            ("{\"a\": 1|, \"b\": 2}", "{\"a\": 1,\n  |\"b\": 2}"),
            ("{\"a\": 1 | \"b\": 2}", "{\"a\": 1,\n  |\"b\": 2}"),
            ("{\"a\": 1\n|\n\"b\": 2}", "{\"a\": 1,\n  |\n\n\"b\": 2}"),
            ("{\n  \"a\": |5\n}", "{\n  \"a\": 5,\n  |\n}"),
            ("{\n  \"a\": \"x|y\"\n}", "{\n  \"a\": \"xy\",\n  |\n}"),
            ("{\n  \"a\": [|]\n  \"b\": 1\n}", "{\n  \"a\": [\n    |\n  ],\n  \"b\": 1\n}"),
            ("{\n  \"a\": {\n    \"b\": 1|\n  }\n  \"c\": 2\n}", "{\n  \"a\": {\n    \"b\": 1,\n    |\n  }\n  \"c\": 2\n}"),
            ("{\n  \"x\": 5|}\n", "{\n  \"x\": 5\n|}\n"),
            ("{\n  \"a\": 1,|\n}", "{\n  \"a\": 1,\n  |\n}"),
            ("{\n  \"a\": [1|\n  ]\n}", "{\n  \"a\": [1\n    |\n  ]\n}"),
            ("{\n  \"a\":|\n}", "{\n  \"a\":\n          |\n}"),
        ];
        for (text, expected) in cases {
            assert_eq!(enter("a.json", text), expected, "{text}");
        }
    }

    #[test]
    fn pairs_bring_a_comma() {
        let cases = [
            (" [ | {\"a\": 5} ]", '{', " [ {|}, {\"a\": 5} ]"),
            (" [ | {\"a\": 5} ]", '"', " [ \"|\", {\"a\": 5} ]"),
            ("{ \"x\": | \"y\": {\"a\": 5} }", '[', "{ \"x\": [|], \"y\": {\"a\": 5} }"),
            ("{ \"x\": | \"y\": {\"a\": 5} }", '"', "{ \"x\": \"|\", \"y\": {\"a\": 5} }"),
            ("[|1]", '{', "[{|},1]"),
            ("[1, | 2]", '[', "[1, [|], 2]"),
            ("[|]", '{', "[{|}]"),
            ("{\"a\": 1, | \"b\": 2}", '"', "{\"a\": 1, \"|\" \"b\": 2}"),
            ("{|}", '\'', "{'|'}"),
            ("{\"MyKey\": \"This \\|\"}", '"', "-"),
        ];
        for (text, character, expected) in cases {
            assert_eq!(typed("a.json", text, character), expected, "{text}");
        }
    }

    #[test]
    fn a_colon_brings_quotes_and_a_blank() {
        let cases = [
            ("{ x|}", "{ \"x\": |}"),
            ("{\n  \"x\"|\n}", "{\n  \"x\": |\n}"),
            ("{\n  \"x\"| 5\n}", "-"),
            ("{\n  x |\n}", "{\n  \"x\" : |\n}"),
            ("{\n  true|\n}", "{\n  true: |\n}"),
            ("{\n  \"a\": 1\n  x|\n}", "{\n  \"a\": 1\n  \"x\": |\n}"),
            ("{\"x|\"}", "-"),
            ("{\n  \"x\": x|\n}", "-"),
            ("[x|]", "-"),
        ];
        for (text, expected) in cases {
            assert_eq!(typed("a.json", text, ':'), expected, "{text}");
        }
    }

    #[test]
    fn signs_move_out_of_quotes_when_asked() {
        let mut settings = SmartKeysSettings::default();
        (settings.json.colon_out, settings.json.comma_out) = (true, true);
        let typed = |text: &str, character| {
            after("a.json", text, |code, selected| Code::new(code.document, selected.clone(), settings).typed(selected, true, character))
        };
        assert_eq!(typed("{\"x|\"}", ':'), "{\"x\": |}");
        assert_eq!(typed("{\"x|\":}", ':'), "-");
        assert_eq!(typed("{\"x\": \"value|\"}", ','), "{\"x\": \"value\",|}");
        assert_eq!(typed("{\"x\": [\"value|\"]}", ','), "{\"x\": [\"value\",|]}");
        assert_eq!(typed("{\"x\": [\"value|\",]}", ','), "-");
        assert_eq!(typed("{\"x|\": 1}", ','), "-");
    }
}
