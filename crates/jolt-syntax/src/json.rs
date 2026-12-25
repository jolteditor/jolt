// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - json/syntax/src/com/intellij/json/syntax/_JsonLexer.flex
// - json/src/com/intellij/json/highlighting/JsonSyntaxHighlighterFactory.java
// - json/src/com/intellij/json/highlighting/JsonStringLiteralLexer.java
// - platform/core-impl/src/com/intellij/lexer/StringLiteralLexer.java

//! The colors of JSON, by its tokens: the grammar gives up on all that follows an error, which JSON has most of the
//! time it is written.

use std::ops::Range;

use ropey::Rope;
use tree_sitter::Tree;

/// How far a line is read from its start. In a longer one, its tree tells where a token starts.
const LONGEST_START: usize = 10_000;
/// How far the colon after a key may be from it.
const COLON_WITHIN: usize = 200;

/// The tokens in the bytes `range` of a text, by the captures they are.
pub(crate) fn tokens(rope: &Rope, tree: &Tree, range: &Range<usize>) -> Vec<(Range<usize>, &'static str)> {
    let text = tree.root_node().byte_range();
    let line = rope.line_to_byte(rope.byte_to_line(range.start));
    let leaf = |at: usize| tree.root_node().descendant_for_byte_range(at, at);
    let mut start = if range.start - line < LONGEST_START {
        line
    } else {
        let token = std::iter::successors(leaf(range.start), |node| node.parent()).find(|node| node.kind() == "string");
        token.map_or(range.start, |string| string.start_byte())
    };
    // In a comment of several lines.
    if let Some(comment) = leaf(start).filter(|node| node.kind() == "comment") {
        start = comment.start_byte();
    }
    let start = start.max(text.start);
    let end = (range.end + COLON_WITHIN).min(text.end);
    if start >= end {
        return Vec::new();
    }
    let part = rope.char_to_byte(rope.byte_to_char(start))..rope.char_to_byte(rope.byte_to_char(end));
    let text = rope.byte_slice(part.clone()).to_string();
    let mut found = Vec::new();
    let mut at = 0;
    while at < text.len() && part.start + at < range.end {
        let (len, capture) = token(&text[at..]);
        let is_key = matches!(capture, Some("string" | "identifier" | "keyword" | "number")) && {
            let mut rest = text[at + len..].chars();
            rest.find(|char| !char.is_whitespace()) == Some(':')
        };
        let place = |from: usize, to: usize| part.start + at + from..part.start + at + to;
        if let Some(capture) = capture {
            found.push((place(0, len), if is_key { "property" } else { capture }));
        }
        if capture == Some("string") {
            let escapes = escapes(&text[at..at + len]).into_iter();
            found.extend(
                escapes.map(|(escape, is_valid)| (place(escape.start, escape.end), if is_valid { "escape" } else { "escape.invalid" })),
            );
        }
        at += len;
    }
    found
}

/// The token that `text` starts with: its length and capture.
fn token(text: &str) -> (usize, Option<&'static str>) {
    let first = text.chars().next().unwrap_or_default();
    let one = |capture| (first.len_utf8(), Some(capture));
    match first {
        '{' | '}' => one("punctuation.brace"),
        '[' | ']' => one("punctuation.bracket"),
        ',' => one("punctuation.comma"),
        ':' => one("punctuation.colon"),
        '"' | '\'' => (string_len(text, first), Some("string")),
        '/' if text.starts_with("//") => (text.find(['\r', '\n']).unwrap_or(text.len()), Some("comment")),
        '/' if text.starts_with("/*") => (text[2..].find("*/").map_or(text.len(), |end| end + 4), Some("comment.block")),
        _ => {
            let is_of_word = |char: char| char.is_alphanumeric() || "_$~!()*-./@^<>=".contains(char);
            let word = text.find(|char| !is_of_word(char)).unwrap_or(text.len());
            let number = number_len(text);
            match &text[..word] {
                _ if number > 0 && number >= word => (number, Some("number")),
                "true" | "false" | "null" => (word, Some("keyword")),
                "" => (first.len_utf8(), None),
                _ => (word, Some("identifier")),
            }
        }
    }
}

/// Up to its other quote, or the end of its line.
fn string_len(text: &str, quote: char) -> usize {
    let mut chars = text.char_indices().skip(1);
    while let Some((at, char)) = chars.next() {
        match char {
            '\r' | '\n' => return at,
            '\\' if !text[at + 1..].starts_with(['\r', '\n']) => {
                chars.next();
            }
            _ if char == quote => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// `NUMBER`, whose exponent may lack its digits.
fn number_len(text: &str) -> usize {
    let sign = usize::from(text.starts_with('-'));
    let digits = |from: usize| text[from..].bytes().take_while(u8::is_ascii_digit).count();
    if let Some(name) = ["Infinity", "NaN"].iter().find(|name| text[sign..].starts_with(**name))
        && (sign == 0 || *name == "Infinity")
    {
        return sign + name.len();
    }
    let whole = if text[sign..].starts_with('0') { 1 } else { digits(sign) };
    if whole == 0 {
        return 0;
    }
    let mut end = sign + whole;
    if text[end..].starts_with('.') && digits(end + 1) > 0 {
        end += 1 + digits(end + 1);
    }
    if text[end..].starts_with(['e', 'E']) {
        end += 1;
        end += usize::from(text[end..].starts_with(['+', '-']));
        end += digits(end);
    }
    end
}

/// The escapes in a string, and whether JSON has them.
fn escapes(string: &str) -> Vec<(Range<usize>, bool)> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(slash) = string[at..].find('\\').map(|slash| at + slash) {
        let Some(next) = string[slash + 1..].chars().next() else {
            found.push((slash..slash + 1, false));
            break;
        };
        let (end, is_valid) = if next == 'u' {
            let quote = &string[..1];
            let code: String = string[slash + 2..].chars().take(4).take_while(|char| !quote.starts_with(*char)).collect();
            (slash + 2 + code.len(), code.len() == 4 && code.bytes().all(|byte| byte.is_ascii_hexdigit()))
        } else {
            (slash + 1 + next.len_utf8(), "nrbtf'\"\\/".contains(next))
        };
        found.push((slash..end, is_valid));
        at = end;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<(&str, &'static str)> {
        let mut at = 0;
        let mut found = Vec::new();
        while at < text.len() {
            let (len, capture) = token(&text[at..]);
            found.extend(capture.map(|capture| (&text[at..at + len], capture)));
            at += len;
        }
        found
    }

    #[test]
    fn tokens_by_their_first_characters() {
        assert_eq!(
            all("-2.5e+3 0 12ab -Infinity 1e"),
            [("-2.5e+3", "number"), ("0", "number"), ("12ab", "identifier"), ("-Infinity", "number"), ("1e", "number"),]
        );
        assert_eq!(
            all("null, nullable /* a\nb */ // c\n[é]"),
            [
                ("null", "keyword"),
                (",", "punctuation.comma"),
                ("nullable", "identifier"),
                ("/* a\nb */", "comment.block"),
                ("// c", "comment"),
                ("[", "punctuation.bracket"),
                ("é", "identifier"),
                ("]", "punctuation.bracket"),
            ]
        );
        assert_eq!(all("\"a\\\"b\" \"open\n'c'"), [("\"a\\\"b\"", "string"), ("\"open", "string"), ("'c'", "string")]);
    }

    #[test]
    fn escapes_that_json_has() {
        let found =
            |string: &str| escapes(string).into_iter().map(|(range, is_valid)| (string[range].to_owned(), is_valid)).collect::<Vec<_>>();
        assert_eq!(
            found(r#""\t\u0021\x\0377""#),
            [("\\t", true), ("\\u0021", true), ("\\x", false), ("\\0", false)].map(|(a, b)| (a.to_owned(), b))
        );
        assert_eq!(found(r#""\u12""#), [("\\u12".to_owned(), false)]);
    }
}
