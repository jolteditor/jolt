// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BraceMatchingUtil.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BraceHighlightingHandler.kt
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/MatchBraceAction.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/CodeBlockUtil.java

//! The brackets around the caret and those that match them. Brackets in strings and comments don't count.

use std::ops::Range;

use jolt_syntax::Literal;

use crate::Document;

/// Characters looked at together at first; each next part is twice as long.
const CHUNK: usize = 4096;
/// Brackets farther from the caret than this aren't matched, so that moving it stays quick in huge files.
const REACH: usize = 512 * 1024;

/// What is highlighted for a caret.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Highlighted {
    /// The brackets, and whether they have a match.
    pub braces: Vec<(Range<usize>, bool)>,
    /// The brackets of the pair, or of the block around the caret, whose indent guide changes color.
    pub pair: Option<(usize, usize)>,
    /// The bracket the pair was found by.
    pub at: Option<usize>,
}

/// A bracket, or that of a tag, a quote around an attribute's value or an end of `CDATA`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Token {
    range: Range<usize>,
    is_opening: bool,
    kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Bracket(char),
    /// With the one that matches it.
    Tag(Option<Range<usize>>),
}

/// `BraceHighlightingAndNavigationContext`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Context {
    brace: Token,
    other: Range<usize>,
    target: usize,
    after: bool,
}

fn is_opening(bracket: char) -> bool {
    matches!(bracket, '(' | '[' | '{' | '<')
}

fn opposite(bracket: char) -> char {
    match bracket {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        ')' => '(',
        ']' => '[',
        '<' => '>',
        '>' => '<',
        _ => '{',
    }
}

struct Braces<'a> {
    document: &'a Document,
    caret: usize,
}

impl Braces<'_> {
    /// The brackets in a range, in order.
    fn in_range(&self, range: Range<usize>) -> Vec<(usize, char)> {
        let mut found: Vec<_> = self.document.rope().chars_at(range.start).take(range.len()).enumerate().collect();
        found.retain(|(_, c)| matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>'));
        if found.is_empty() {
            return found;
        }
        // Those in a page's text are only text.
        if let Some(syntax) = self.document.syntax().filter(|syntax| syntax.language().is_markup()) {
            let rope = self.document.rope();
            found.retain(|(at, _)| syntax.is_in_script(rope.char_to_byte(range.start + at) + 1));
        }
        // `CustomFileTypeBraceMatcher`: angle brackets always are in plain text.
        let is_plain = self.document.syntax().is_none();
        let literals: Vec<(Range<usize>, Literal)> = self.document.literals(range.clone());
        let mut literals = literals.iter().peekable();
        found.retain_mut(|(at, bracket)| {
            *at += range.start;
            while literals.next_if(|(literal, _)| literal.end <= *at).is_some() {}
            literals.peek().is_none_or(|(literal, _)| *at < literal.start)
                && (!matches!(bracket, '<' | '>') || is_plain || self.document.is_type_bracket(*at))
        });
        found
    }

    fn at(&self, offset: usize) -> Option<char> {
        (offset < self.document.len_chars()).then(|| self.in_range(offset..offset + 1).first().map(|(_, c)| *c)).flatten()
    }

    fn token_at(&self, offset: usize) -> Option<Token> {
        if offset >= self.document.len_chars() {
            return None;
        }
        let rope = self.document.rope();
        let tag = self.document.syntax().filter(|syntax| syntax.language().has_tags());
        if let Some(bracket) = tag.and_then(|syntax| syntax.tag_bracket(rope, rope.char_to_byte(offset))) {
            let chars = |range: Range<usize>| rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
            let kind = Kind::Tag(bracket.other.map(chars));
            return Some(Token { range: chars(bracket.range), is_opening: bracket.is_opening, kind });
        }
        let bracket = self.at(offset)?;
        Some(Token { range: offset..offset + 1, is_opening: is_opening(bracket), kind: Kind::Bracket(bracket) })
    }

    fn other(&self, token: &Token) -> Option<Range<usize>> {
        match &token.kind {
            Kind::Bracket(bracket) => self.matching(token.range.start, *bracket).map(|at| at..at + 1),
            Kind::Tag(other) => other.clone(),
        }
    }

    /// The brackets from `offset` on, or those before it backwards.
    fn from(&self, offset: usize, forward: bool) -> impl Iterator<Item = (usize, char)> + '_ {
        let bounds = self.caret.saturating_sub(REACH)..(self.caret + REACH).min(self.document.len_chars());
        let (mut next, mut length) = (offset, CHUNK);
        std::iter::from_fn(move || {
            let chunk = if forward { next..(next + length).min(bounds.end) } else { next.saturating_sub(length).max(bounds.start)..next };
            if chunk.is_empty() {
                return None;
            }
            next = if forward { chunk.end } else { chunk.start };
            length *= 2;
            let mut found = self.in_range(chunk);
            if !forward {
                found.reverse();
            }
            Some(found)
        })
        .flatten()
    }

    /// `matchBrace`: a closing bracket of another kind is passed over, unless its opening one waits too.
    fn matching(&self, offset: usize, bracket: char) -> Option<usize> {
        let forward = is_opening(bracket);
        let mut open = vec![bracket];
        for (at, bracket) in self.from(if forward { offset + 1 } else { offset }, forward) {
            if is_opening(bracket) == forward {
                open.push(bracket);
            } else if let Some(index) = open.iter().rposition(|open| *open == opposite(bracket)) {
                open.truncate(index);
                if open.is_empty() {
                    return Some(at);
                }
            }
        }
        None
    }

    /// `computeHighlightingAndNavigationContext`.
    fn context(&self, offset: usize, block_caret: bool) -> Option<Context> {
        let here = self.token_at(offset);
        let before = offset.checked_sub(1).and_then(|at| self.token_at(at));
        let context = |brace: &Option<Token>, opening: bool, after: bool| {
            let brace = brace.clone().filter(|brace| brace.is_opening == opening)?;
            let other = self.other(&brace)?;
            let target = match (opening, block_caret) {
                (true, false) => other.end,
                (true, true) => other.end - 1,
                (false, _) => other.start,
            };
            Some(Context { brace, other, target, after })
        };
        if block_caret {
            context(&here, true, false)
                .or_else(|| context(&here, false, false))
                .or_else(|| context(&before, false, true))
                .or_else(|| context(&before, true, true))
        } else {
            context(&before, false, true)
                .or_else(|| context(&here, true, false))
                .or_else(|| context(&before, true, true))
                .or_else(|| context(&here, false, false))
        }
    }
}

/// `BraceHighlightingHandler.updateBraces`: the pair of the bracket at the caret, or of one with only blanks between.
pub(crate) fn highlighted(document: &Document, caret: usize, block_caret: bool) -> Highlighted {
    let braces = Braces { document, caret };
    let blank = |at: usize| matches!(document.rope().get_char(at), Some(' ' | '\t'));
    let (mut context, mut adjusted) = (braces.context(caret, block_caret), false);
    if context.is_none() && caret > 0 && caret < document.len_chars() {
        adjusted = true;
        let start = (0..caret).rev().find(|at| !blank(*at)).map_or(0, |at| at + 1);
        if start > 0 && start < caret {
            context = braces.context(start, block_caret);
        }
        let end = (caret..document.len_chars()).find(|at| !blank(*at)).unwrap_or(document.len_chars());
        if context.is_none() && end > caret && document.rope().get_char(caret) != Some('\n') {
            context = braces.context(end, block_caret);
        }
    }
    let mut result = Highlighted::default();
    let Some(Context { brace, other, after, .. }) = context else { return result };
    let start = brace.range.start;
    result.pair = Some((start.min(other.start), start.max(other.start)));
    result.at = Some(start);
    let is_opening = brace.is_opening;
    result.braces.extend([(brace.range, true), (other, true)]);
    // The one before an opening bracket too, here always one without a match, or it would have been taken.
    if is_opening
        && !(after || adjusted || block_caret)
        && let Some(before) = start.checked_sub(1).and_then(|before| braces.token_at(before))
        && !before.is_opening
        && document.syntax().is_some()
    {
        result.braces.push((before.range, false));
    }
    result
}

/// `highlightScope`: the block around the bracket at the caret, or around the caret, unless a block's bracket is there.
pub(crate) fn scope(document: &Document, caret: usize, bracket: Option<usize>) -> Option<(usize, usize)> {
    let braces = Braces { document, caret };
    let offset = bracket.unwrap_or(caret);
    if offset >= document.len_chars() || matches!(braces.at(offset), Some('{' | '}')) {
        return None;
    }
    let mut closed = 0;
    let (start, _) = braces.from(offset, false).find(|(_, bracket)| match bracket {
        '}' => {
            closed += 1;
            false
        }
        '{' if closed == 0 => true,
        '{' => {
            closed -= 1;
            false
        }
        _ => false,
    })?;
    Some((start, braces.matching(start, '{')?))
}

/// Match Brace: past the bracket that matches the one at the caret, or to the one that opens what the caret is in.
pub(crate) fn match_target(document: &Document, caret: usize, block_caret: bool) -> Option<usize> {
    let braces = Braces { document, caret };
    if let Some(context) = braces.context(caret, block_caret) {
        return Some(context.target);
    }
    if caret >= document.len_chars() {
        return None;
    }
    let mut closed = 0;
    let bracket = braces.from(caret + 1, false).find(|(_, bracket)| match (is_opening(*bracket), closed) {
        (false, _) => {
            closed += 1;
            false
        }
        (true, 0) => true,
        (true, _) => {
            closed -= 1;
            false
        }
    });
    let rope = document.rope();
    let tag = document.syntax().filter(|syntax| syntax.language().has_tags());
    let tag = tag.and_then(|syntax| syntax.bracket_around(rope, rope.char_to_byte(caret))).map(|at| rope.byte_to_char(at));
    bracket.map(|(at, _)| at).max(tag)
}

/// `calcBlockEndOffset` and `calcBlockStartOffset`: before the bracket that ends the block the caret is in, or past the
/// end of the one that starts at it; and the same the other way.
pub(crate) fn block_edge(document: &Document, caret: usize, end: bool) -> Option<usize> {
    let braces = Braces { document, caret };
    let start = if end { caret } else { caret.checked_sub(1)? };
    if start >= document.len_chars() {
        return None;
    }
    // `isLStructuralBrace`: braces in code, all brackets alike in plain text.
    let is_plain = document.syntax().is_none();
    let opens =
        |bracket: char, opening: bool| if is_plain { is_opening(bracket) == opening } else { bracket == if opening { '{' } else { '}' } };
    let whole = braces.at(start).is_some_and(|bracket| opens(bracket, end));
    let mut depth = if whole { -1 } else { 0 };
    for (at, bracket) in braces.from(if end { start } else { start + 1 }, end) {
        if opens(bracket, end) {
            depth += 1;
        } else if opens(bracket, !end) && at != start {
            if depth == 0 {
                return Some(at + usize::from(whole == end));
            }
            depth -= 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(text: &str) -> (Document, usize) {
        let caret = text[..text.find('|').unwrap()].chars().count();
        let mut document = Document::from_text(&text.replace('|', ""));
        document.set_language(jolt_util::machine_path::MachinePath::new("a.rs"));
        document.parse(None);
        (document, caret)
    }

    #[test]
    fn the_block_around_the_caret() {
        let scope = |text| {
            let (document, caret) = document(text);
            scope(&document, caret, highlighted(&document, caret, false).at)
        };
        assert_eq!(scope("fn a() { b(|1); {} }"), Some((7, 18)));
        assert_eq!(scope("fn a() { {} b|; }"), Some((7, 15)));
        assert_eq!(scope("fn a() { {}| b; }"), None);
        assert_eq!(scope("f|n a() { }"), None);
    }

    #[test]
    fn brackets_at_the_caret_and_their_match_are_highlighted() {
        let braces = |text| {
            let (document, caret) = document(text);
            highlighted(&document, caret, false).braces
        };
        let braces =
            |text| braces(text).into_iter().map(|(range, matched): (Range<usize>, bool)| (range.start, matched)).collect::<Vec<_>>();
        assert_eq!(braces("f|(a)"), [(1, true), (3, true)]);
        assert_eq!(braces("f(|a)"), [(1, true), (3, true)]);
        assert_eq!(braces("f((a)|)"), [(4, true), (2, true)]);
        assert_eq!(braces("f(\")\" |  )"), [(8, true), (1, true)]);
        assert_eq!(braces("f(]a)|"), [(4, true), (1, true)]);
        assert_eq!(braces("a)|(b)"), [(2, true), (4, true), (1, false)]);
        assert_eq!(braces("fn f<|T>() -> A<B> {}"), [(4, true), (6, true)]);
        assert_eq!(braces("f(|a"), []);
        assert_eq!(braces("// (|)"), []);
    }

    #[test]
    fn the_caret_goes_to_the_match_and_out_of_blocks() {
        let to = |text, find: fn(&Document, usize) -> Option<usize>| {
            let (document, caret) = document(text);
            find(&document, caret)
        };
        let matching = |document: &Document, caret| match_target(document, caret, false);
        assert_eq!(to("f|(a) b", matching), Some(4));
        assert_eq!(to("f(a)| b", matching), Some(1));
        assert_eq!(to("f(a, (b), c|c)", matching), Some(1));
        assert_eq!(to("a|b", matching), None);
        let end = |document: &Document, caret| block_edge(document, caret, true);
        let start = |document: &Document, caret| block_edge(document, caret, false);
        assert_eq!(to("{ a|; {} }", end), Some(8));
        assert_eq!(to("|{ a; {} } ", end), Some(9));
        assert_eq!(to("{ {} a|; }", start), Some(1));
        assert_eq!(to("{ {} a; }| ", start), Some(0));
        assert_eq!(to("a|b", end), None);
    }
}
