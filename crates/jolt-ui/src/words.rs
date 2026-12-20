// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/editor-ui-api/src/com/intellij/openapi/editor/actions/EditorActionUtil.java.

//! Words in text, two ways:
//! - the editor's (`EditorActionUtil.moveCaretToNextWord` and `moveCaretToPreviousWord`): runs of
//!   identifier characters, white space, and other characters one at a time; the editor's word
//!   moves and deletes use them, in editors and, through `TextComponentEditorImpl`, in text fields;
//! - Swing's (`Utilities.getWordStart`, `getNextWord`, which take the JDK's word `BreakIterator`):
//!   what a double click in a text field selects. That iterator's rules are the JDK's, not
//!   Unicode's: they are reproduced from what the reference build selects (see
//!   [`java_word_bounds`]).

/// What a character is to the editor's word moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    Identifier,
    Space,
    Other,
}

pub fn char_class(ch: char) -> CharClass {
    if ch.is_alphanumeric() || ch == '_' {
        CharClass::Identifier
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Other
    }
}

/// `EditorActionUtil.moveCaretToNextWord` within a line of `len` characters (`at` gives each):
/// past white space, then to the end of the run there (one character for any other character).
/// `None` when only white space follows.
pub fn next_word_end(len: usize, at: impl Fn(usize) -> Option<char>, mut column: usize) -> Option<usize> {
    while column < len && at(column).map(char_class) == Some(CharClass::Space) {
        column += 1;
    }
    if column >= len {
        return None;
    }
    let class = at(column).map(char_class);
    if class == Some(CharClass::Other) {
        return Some(column + 1);
    }
    while column < len && at(column).map(char_class) == class {
        column += 1;
    }
    Some(column)
}

/// `EditorActionUtil.moveCaretToPreviousWord` within a line: back past white space, then to the
/// start of the run there (one character for any other character); the line's start at most.
pub fn previous_word_start(at: impl Fn(usize) -> Option<char>, mut column: usize) -> usize {
    while column > 0 && at(column - 1).map(char_class) == Some(CharClass::Space) {
        column -= 1;
    }
    if column == 0 {
        return 0;
    }
    let class = at(column - 1).map(char_class);
    if class == Some(CharClass::Other) {
        return column - 1;
    }
    while column > 0 && at(column - 1).map(char_class) == class {
        column -= 1;
    }
    column
}

/// Characters that join letters on both sides into one word: dash and connector punctuation,
/// the soft hyphen, the hyphenation point, quotes and the full stop.
fn mid_word(ch: char) -> bool {
    matches!(
        ch,
        '-' | '_' | '\u{00AD}' | '\u{2027}' | '"' | '\'' | '.'
            | '\u{058A}' | '\u{05BE}' | '\u{1400}' | '\u{1806}' | '\u{2010}'..='\u{2015}' | '\u{2E17}' | '\u{2E1A}'
            | '\u{2E3A}' | '\u{2E3B}' | '\u{2E40}' | '\u{301C}' | '\u{3030}' | '\u{30A0}' | '\u{FE31}' | '\u{FE32}'
            | '\u{FE58}' | '\u{FE63}' | '\u{FF0D}' | '\u{203F}' | '\u{2040}' | '\u{2054}' | '\u{FE33}' | '\u{FE34}'
            | '\u{FE4D}'..='\u{FE4F}' | '\u{FF3F}'
    )
}

/// Characters that join digits on both sides into one number.
fn mid_number(ch: char) -> bool {
    matches!(ch, '"' | '\'' | ',' | '.' | '\u{066B}')
}

/// Characters that may start a number: currency signs, `#`, `.` and `^`.
fn pre_number(ch: char) -> bool {
    matches!(
        ch,
        '#' | '.' | '^' | '$' | '\u{00A2}'..='\u{00A5}' | '\u{058F}' | '\u{060B}' | '\u{09F2}' | '\u{09F3}' | '\u{09FB}'
            | '\u{0AF1}' | '\u{0BF9}' | '\u{0E3F}' | '\u{17DB}' | '\u{20A0}'..='\u{20C0}' | '\u{A838}' | '\u{FDFC}'
            | '\u{FE69}' | '\u{FF04}' | '\u{FFE0}' | '\u{FFE1}' | '\u{FFE5}' | '\u{FFE6}'
    )
}

/// Characters that may end a number: `%`, `&`, `¢`, the Arabic percent sign, per mille and per ten
/// thousand.
fn post_number(ch: char) -> bool {
    matches!(ch, '%' | '&' | '\u{00A2}' | '\u{066A}' | '\u{2030}' | '\u{2031}')
}

fn letter(ch: char) -> bool {
    ch.is_alphabetic()
}

fn digit(ch: char) -> bool {
    ch.is_numeric()
}

/// Letters, then more letters after single joining characters; `from` if there is no letter.
fn word_end(chars: &[char], from: usize) -> usize {
    let run = |mut i: usize| {
        while i < chars.len() && letter(chars[i]) {
            i += 1;
        }
        i
    };
    let mut end = run(from);
    if end == from {
        return from;
    }
    while end + 1 < chars.len() && mid_word(chars[end]) && letter(chars[end + 1]) {
        end = run(end + 1);
    }
    end
}

/// Digits, then more digits after single joining characters; `from` if there is no digit.
fn number_end(chars: &[char], from: usize) -> usize {
    let run = |mut i: usize| {
        while i < chars.len() && digit(chars[i]) {
            i += 1;
        }
        i
    };
    let mut end = run(from);
    if end == from {
        return from;
    }
    while end + 1 < chars.len() && mid_number(chars[end]) && digit(chars[end + 1]) {
        end = run(end + 1);
    }
    end
}

/// Where the segment starting at `start` ends: a run of white space; words and numbers in turn
/// (a word first, or a number after a sign that may start one), a number possibly with a closing
/// sign; any other character alone.
fn segment_end(chars: &[char], start: usize) -> usize {
    let ch = chars[start];
    if ch.is_whitespace() {
        let mut end = start + 1;
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        return end;
    }
    let signed = pre_number(ch) && chars.get(start + 1).is_some_and(|&next| digit(next));
    if !(letter(ch) || digit(ch) || signed) {
        return start + 1;
    }
    let mut end = if signed { start + 1 } else { word_end(chars, start) };
    loop {
        let number = number_end(chars, end);
        if number == end {
            break;
        }
        let word = word_end(chars, number);
        if word == number {
            end = number;
            if end < chars.len() && post_number(chars[end]) {
                end += 1;
            }
            break;
        }
        end = word;
    }
    end.max(start + 1)
}

/// The boundaries of the word `BreakIterator` Swing's text components take, as the reference
/// build's double clicks show them: 0, every segment's end.
pub fn java_word_bounds(chars: &[char]) -> Vec<usize> {
    let mut bounds = vec![0];
    let mut at = 0;
    while at < chars.len() {
        at = segment_end(chars, at);
        bounds.push(at);
    }
    bounds
}

/// `Utilities.getWordStart` and `getWordEnd`: the segment that holds `offset` (the one starting
/// there at a boundary, the last one at the end).
pub fn java_word_at(chars: &[char], offset: usize) -> (usize, usize) {
    let bounds = java_word_bounds(chars);
    let start = bounds.iter().rev().find(|&&b| b <= offset && b < chars.len()).copied().unwrap_or(0);
    let end = bounds.iter().find(|&&b| b > start).copied().unwrap_or(chars.len());
    (start, end)
}

/// `Utilities.getNextWord`: the next boundary after `offset` that doesn't start white space, or
/// the end.
pub fn java_next_word(chars: &[char], offset: usize) -> usize {
    java_word_bounds(chars)
        .into_iter()
        .filter(|&b| b > offset)
        .find(|&b| b >= chars.len() || !chars[b].is_whitespace())
        .unwrap_or(chars.len())
}

/// `Utilities.getPreviousWord`: the last boundary before `offset` that doesn't start white space,
/// or the start.
pub fn java_previous_word(chars: &[char], offset: usize) -> usize {
    java_word_bounds(chars).into_iter().rev().filter(|&b| b < offset).find(|&b| b >= chars.len() || !chars[b].is_whitespace()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The word a double click selects in the reference build, at each offset given.
    #[test]
    fn double_clicks_match_the_reference() {
        let cases: &[(&str, usize, (usize, usize))] = &[
            ("bb_cc zz", 1, (0, 5)),
            ("dd.ee zz", 1, (0, 5)),
            ("ff,gg zz", 3, (3, 5)),
            ("12.34 zz", 1, (0, 5)),
            ("x'yz zz", 1, (0, 4)),
            ("ab:cd zz", 2, (2, 3)),
            ("a-b zz", 1, (0, 3)),
            ("  ab zz", 2, (2, 4)),
            ("ab12cd zz", 2, (0, 6)),
            ("café zz", 1, (0, 4)),
            ("a.b.c zz", 2, (0, 5)),
            ("_ab zz", 1, (1, 3)),
            ("ab_ zz", 2, (2, 3)),
            ("a--b zz", 1, (1, 2)),
            ("a..b zz", 3, (3, 4)),
            ("1,234 zz", 1, (0, 5)),
            ("a1.b zz", 1, (0, 2)),
            ("a\"b zz", 1, (0, 3)),
            ("$12 zz", 1, (0, 3)),
            ("12% zz", 1, (0, 3)),
            ("a12% zz", 1, (0, 4)),
            ("1-2 zz", 1, (1, 2)),
            (".5 zz", 0, (0, 2)),
            ("a    b zz", 2, (1, 5)),
            ("x.5 zz", 1, (1, 3)),
            ("ab- zz", 2, (2, 3)),
            ("#12 zz", 1, (0, 3)),
            ("a&b zz", 1, (1, 2)),
            ("abcdefgh ijkl.mnop", 10, (9, 18)),
        ];
        for &(text, offset, expected) in cases {
            let chars: Vec<char> = text.chars().collect();
            assert_eq!(java_word_at(&chars, offset), expected, "{text} at {offset}");
        }
    }

    #[test]
    fn editor_words_stop_at_runs() {
        let chars: Vec<char> = "alpha beta.gamma delta_x".chars().collect();
        let at = |i: usize| chars.get(i).copied();
        assert_eq!(next_word_end(chars.len(), at, 11), Some(16));
        assert_eq!(previous_word_start(at, 24), 17);
        assert_eq!(previous_word_start(at, 17), 11);
        assert_eq!(previous_word_start(at, 11), 10);
    }
}
