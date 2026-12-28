// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/actions/EditorActionUtil.java.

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
    if is_identifier_part(ch) {
        CharClass::Identifier
    } else if ch.is_whitespace() {
        CharClass::Space
    } else {
        CharClass::Other
    }
}

/// `Character.isJavaIdentifierPart`: accents and vowel signs of their own too. Not what joins emoji, in the middle of which
/// IntelliJ's word moves stop.
fn is_identifier_part(ch: char) -> bool {
    use unicode_properties::{GeneralCategory as Category, UnicodeGeneralCategory as _};
    if ch.is_ascii() {
        return ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$');
    }
    let is_mark = matches!(ch.general_category(), Category::NonspacingMark | Category::SpacingMark | Category::ConnectorPunctuation);
    ch.is_alphanumeric() || is_mark && !matches!(ch, '\u{fe00}'..='\u{fe0f}') || ch == '\u{200c}'
}

/// Where word moves stop: at the starts of words, their ends or both (`CaretStop`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretStop {
    None,
    Start,
    End,
    Both,
}

/// `CaretStopBoundary`: where moves in each direction stop at words, or at lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretStopBoundary {
    None,
    /// The end that is reached last.
    Current,
    /// The end that is reached first.
    Neighbor,
    Start,
    End,
    Both,
}

impl CaretStopBoundary {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::None, "none"),
        (Self::Current, "current"),
        (Self::Neighbor, "neighbor"),
        (Self::Start, "start"),
        (Self::End, "end"),
        (Self::Both, "both"),
    ];

    pub fn backward(self) -> CaretStop {
        match self {
            Self::None => CaretStop::None,
            Self::Current | Self::Start => CaretStop::Start,
            Self::Neighbor | Self::End => CaretStop::End,
            Self::Both => CaretStop::Both,
        }
    }

    pub fn forward(self) -> CaretStop {
        match self {
            Self::None => CaretStop::None,
            Self::Current | Self::End => CaretStop::End,
            Self::Neighbor | Self::Start => CaretStop::Start,
            Self::Both => CaretStop::Both,
        }
    }
}

/// The settings of moves by words and lines, which are the editor's and hold in every text (`CaretStopOptions`, `isCamelWords`,
/// `isSmartHome`).
#[derive(Clone, Copy, Debug)]
pub struct WordSettings {
    /// "CamelHumps" words.
    pub camel: bool,
    pub word_stops: CaretStopBoundary,
    pub line_stops: CaretStopBoundary,
    /// Whether Home goes to the first letter of the line, and from there to its start.
    pub smart_home: bool,
}

impl Default for WordSettings {
    fn default() -> Self {
        Self { camel: false, word_stops: CaretStopBoundary::Current, line_stops: CaretStopBoundary::Neighbor, smart_home: true }
    }
}

/// Where the application has them; the usual ones hold without it.
pub struct WordSettingsSource(pub fn(&gpui::App) -> WordSettings);

impl gpui::Global for WordSettingsSource {}

impl WordSettings {
    pub fn get(cx: &gpui::App) -> Self {
        cx.try_global::<WordSettingsSource>().map_or_else(Self::default, |source| source.0(cx))
    }
}

/// Which characters are tokens, where words end too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tokens {
    /// None: a run of punctuation is one word (`PlainSyntaxHighlighter`, a text field's).
    None,
    /// Brackets (`PlainTextSyntaxHighlighterFactory`, a text file's).
    Brackets,
    /// Those of code.
    Code,
}

/// Text to move in by words.
pub struct WordMoves<F> {
    /// The character at an offset.
    pub at: F,
    /// "CamelHumps" words.
    pub camel: bool,
    pub tokens: Tokens,
    /// The strings and comments of the code, which are a token each.
    pub literals: Vec<std::ops::Range<usize>>,
}

impl<F: Fn(usize) -> Option<char>> WordMoves<F> {
    /// `isWordBoundary`: whether a word starts (or else ends) at `offset`.
    fn is_word_bound(&self, offset: usize, start: bool) -> bool {
        let previous = offset.checked_sub(1).and_then(&self.at).map(char_class);
        let current = (self.at)(offset).map(char_class);
        let (word, neighbor) = if start { (current, previous) } else { (previous, current) };
        match word {
            Some(CharClass::Identifier) => neighbor != word || self.camel && is_hump_bound(&self.at, offset, start),
            Some(CharClass::Other) => neighbor != word,
            _ => false,
        }
    }

    /// `isLexemeBoundary`, from the characters rather than a lexer's tokens: operators go together, as do
    /// brackets and separators of one kind (their tokens' types are the same).
    fn is_lexeme_bound(&self, offset: usize) -> bool {
        let (Some(previous), Some(current)) = (offset.checked_sub(1).and_then(&self.at), (self.at)(offset)) else { return false };
        for literal in &self.literals {
            let quoted = self.is_quoted(literal);
            if literal.start < offset && offset < literal.end {
                // `isQuotedTokenInnardsBoundary`.
                return quoted && (offset == literal.start + 1 || offset + 1 == literal.end);
            }
            if quoted && (offset == literal.start || offset == literal.end) {
                return true;
            }
        }
        let operator = |c: char| "=+-*/<>!&|:.%^~?@#".contains(c);
        let (left, right) = (char_class(previous), char_class(current));
        match self.tokens {
            Tokens::None => false,
            Tokens::Brackets => previous != current && [previous, current].iter().any(|c| "{}()[]<>".contains(*c)),
            Tokens::Code => left != right || left == CharClass::Other && previous != current && !(operator(previous) && operator(current)),
        }
    }

    /// `isQuotedToken`.
    fn is_quoted(&self, token: &std::ops::Range<usize>) -> bool {
        let quote = (self.at)(token.start).filter(|quote| matches!(quote, '"' | '\''));
        token.len() > 1 && quote.is_some() && (self.at)(token.end - 1) == quote
    }

    /// `getNextCaretStopOffset` with `handleQuoted`: past a quoted word with its quotes.
    pub fn next_quoted(&self, offset: usize, max: usize, stop: CaretStop) -> usize {
        let next = self.next(offset, max, stop);
        let inside = |token: &&std::ops::Range<usize>| token.start + 1 == next && self.is_quoted(token);
        if next < max
            && let Some(token) = self.literals.iter().find(inside)
        {
            if token.len() == 2 {
                return token.end;
            }
            let end = self.next(next, max, CaretStop::Both);
            if end + 1 == token.end {
                return self.next(end, max, stop);
            }
        }
        next
    }

    /// `getPreviousCaretStopOffset` with `handleQuoted`.
    pub fn previous_quoted(&self, offset: usize, min: usize, stop: CaretStop) -> usize {
        let previous = self.previous(offset, min, stop);
        let inside = |token: &&std::ops::Range<usize>| previous + 1 == token.end && self.is_quoted(token);
        if previous > min
            && let Some(token) = self.literals.iter().find(inside)
        {
            if token.len() == 2 {
                return token.start;
            }
            let start = self.previous(previous, min, CaretStop::Both);
            if start == token.start + 1 {
                return self.previous(start, min, stop);
            }
        }
        previous
    }

    /// `isWordStopOffset`.
    fn stops(&self, offset: usize, stop: CaretStop) -> bool {
        let (start, end) = (self.is_word_bound(offset, true), self.is_word_bound(offset, false));
        match stop {
            CaretStop::None => false,
            CaretStop::Both => start || end || self.is_lexeme_bound(offset),
            CaretStop::Start => start || !end && self.is_lexeme_bound(offset),
            CaretStop::End => end || !start && self.is_lexeme_bound(offset),
        }
    }

    /// `getNextWordStopOffset`: the next stop after `offset`, `max` at most.
    pub fn next(&self, offset: usize, max: usize, stop: CaretStop) -> usize {
        (offset + 1..max).find(|offset| self.stops(*offset, stop)).unwrap_or(max)
    }

    /// `getPreviousWordStopOffset`: the last stop before `offset`, `min` at least.
    pub fn previous(&self, offset: usize, min: usize, stop: CaretStop) -> usize {
        (min + 1..offset).rev().find(|offset| self.stops(*offset, stop)).unwrap_or(min)
    }
}

/// `EditorActionUtil.isHumpBound`: whether a hump of a "CamelHumps" name starts (or else ends) at `offset`.
fn is_hump_bound(at: &impl Fn(usize) -> Option<char>, offset: usize, start: bool) -> bool {
    let (Some(previous), Some(current)) = (offset.checked_sub(1).and_then(at), at(offset)) else { return false };
    let (hump, neighbor) = if start { (current, previous) } else { (previous, current) };
    if char_class(hump) != CharClass::Identifier {
        return false;
    }
    (previous.is_lowercase() || previous.is_numeric()) && current.is_uppercase()
        || neighbor == '_' && hump != '_'
        || neighbor == '$' && hump.is_alphanumeric()
        || previous.is_uppercase() && current.is_uppercase() && at(offset + 1).is_some_and(char::is_lowercase)
}

/// The part of the word from `start` to `end` that is the hump at `column`.
pub fn hump_at(at: impl Fn(usize) -> Option<char>, start: usize, end: usize, column: usize) -> (usize, usize) {
    let column = column.min(end.saturating_sub(1));
    let from = (start + 1..=column).rev().find(|offset| is_hump_bound(&at, *offset, true)).unwrap_or(start);
    let to = (column + 1..end).find(|offset| is_hump_bound(&at, *offset, false)).unwrap_or(end);
    (from, to)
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

/// What a word is made of: the letters of any script but those that make words of their own.
fn letter(ch: char) -> bool {
    ch.is_alphabetic() && !digit(ch) && !ideograph(ch) && !hiragana(ch) && !katakana(ch) && !mark(ch)
}

fn digit(ch: char) -> bool {
    ch.is_numeric()
}

/// The ideographs that go together, with their repeat sign. The later ones (from U+3400 or U+20000) count as letters.
fn ideograph(ch: char) -> bool {
    matches!(ch, '\u{3005}' | '\u{4E00}'..='\u{9FA5}' | '\u{F900}'..='\u{FA2D}')
}

/// Hiragana, and the signs that both kinds of kana share: the voicing marks, the middle dot and the long vowel.
fn hiragana(ch: char) -> bool {
    matches!(ch, '\u{3041}'..='\u{3094}' | '\u{3099}'..='\u{309E}' | '\u{30FB}' | '\u{30FC}')
}

/// Katakana and the shared signs. The halfwidth ones count as letters.
fn katakana(ch: char) -> bool {
    matches!(ch, '\u{3099}'..='\u{309C}' | '\u{30A1}'..='\u{30FE}')
}

/// A combining mark or an invisible sign, which goes with the character before it.
fn mark(ch: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory as _};
    !ch.is_ascii()
        && matches!(ch.general_category(), GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark | GeneralCategory::Format)
}

/// The end of the marks from `from` on.
fn marks_end(chars: &[char], from: usize) -> usize {
    from + chars[from..].iter().take_while(|&&ch| mark(ch)).count()
}

/// The end of the characters from `from` on that are `of` a kind, with the marks on them.
fn run_end(chars: &[char], from: usize, of: impl Fn(char) -> bool) -> usize {
    let mut end = from;
    while end < chars.len() && (of(chars[end]) || (end > from && mark(chars[end]))) {
        end += 1;
    }
    end
}

/// Letters, then more letters after single joining characters; `from` if there is no letter.
fn word_end(chars: &[char], from: usize) -> usize {
    let run = |i| run_end(chars, i, letter);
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
    let run = |i| run_end(chars, i, digit);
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
        return run_end(chars, start, char::is_whitespace);
    }
    // Ideographs end at a mark on one; kana go on after it.
    if ideograph(ch) {
        return marks_end(chars, start + chars[start..].iter().take_while(|&&ch| ideograph(ch)).count());
    }
    if hiragana(ch) || katakana(ch) {
        return run_end(chars, start, hiragana).max(run_end(chars, start, katakana));
    }
    let signed = pre_number(ch) && chars.get(start + 1).is_some_and(|&next| digit(next));
    if !(letter(ch) || digit(ch) || signed) {
        return marks_end(chars, start + 1);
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
                end = marks_end(chars, end + 1);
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
        let chars: Vec<char> = "alpha beta.gamma; f() -> x".chars().collect();
        let len = chars.len();
        let moves = |tokens| WordMoves { at: |i: usize| chars.get(i).copied(), camel: false, tokens, literals: Vec::new() };
        let ends = |tokens| {
            std::iter::successors(Some(0), |from| (*from < len).then(|| moves(tokens).next(*from, len, CaretStop::End))).collect::<Vec<_>>()
        };
        assert_eq!(ends(Tokens::Code), [0, 5, 10, 11, 16, 17, 19, 20, 21, 24, 26]);
        assert_eq!(ends(Tokens::Brackets), [0, 5, 10, 11, 16, 17, 19, 20, 21, 23, 24, 26]);
        assert_eq!(ends(Tokens::None), [0, 5, 10, 11, 16, 17, 19, 21, 24, 26]);
        assert_eq!(moves(Tokens::Code).previous(26, 0, CaretStop::Start), 25);
        assert_eq!(moves(Tokens::Code).previous(25, 0, CaretStop::Start), 22);
        assert_eq!(moves(Tokens::Code).previous(3, 0, CaretStop::Start), 0);
        assert_eq!(moves(Tokens::Code).next(5, len, CaretStop::Both), 6);
    }

    #[test]
    fn literals_are_tokens() {
        let chars: Vec<char> = "f(\"ab\", \"c (d).\");".chars().collect();
        let len = chars.len();
        let moves = WordMoves { at: |i: usize| chars.get(i).copied(), camel: false, tokens: Tokens::Code, literals: vec![2..6, 8..16] };
        assert_eq!(moves.next(11, len, CaretStop::End), 12);
        assert_eq!(moves.next(13, len, CaretStop::End), 15);
        assert_eq!(moves.next_quoted(2, len, CaretStop::Both), 6);
        assert_eq!(moves.previous_quoted(6, 0, CaretStop::Start), 2);
        assert_eq!(moves.next_quoted(8, len, CaretStop::Both), 9);
        let empty = WordMoves { at: |i: usize| "\"\",".chars().nth(i), camel: false, tokens: Tokens::Code, literals: vec![0..2] };
        assert_eq!((empty.next_quoted(0, 3, CaretStop::Both), empty.previous_quoted(2, 0, CaretStop::Start)), (2, 0));
    }

    #[test]
    fn humps_are_words() {
        let chars: Vec<char> = "aFooBar HTMLPage my_name __x a$b".chars().collect();
        let len = chars.len();
        let at = |i: usize| chars.get(i).copied();
        let moves = WordMoves { at, camel: true, tokens: Tokens::Code, literals: Vec::new() };
        let ends: Vec<_> = std::iter::successors(Some(0), |from| (*from < len).then(|| moves.next(*from, len, CaretStop::End))).collect();
        assert_eq!(ends, [0, 1, 4, 7, 12, 16, 19, 24, 28, 30, 32]);
        assert_eq!(moves.previous(24, 0, CaretStop::Start), 20);
        assert_eq!(moves.previous(16, 0, CaretStop::Start), 12);
        assert_eq!(hump_at(at, 0, 7, 2), (1, 4));
        assert_eq!(hump_at(at, 0, 7, 7), (4, 7));
        assert_eq!(hump_at(at, 17, 24, 21), (20, 24));
    }

    /// The JDK's word iterator in the reference build: runs of ideographs, of hiragana and of katakana, apart from other letters.
    #[test]
    fn east_asian_words_match_the_reference() {
        let cases: &[(&str, &[usize])] = &[
            ("カーひ", &[0, 2, 3]),
            ("ひーカ", &[0, 2, 3]),
            ("カ・ひ・カ", &[0, 2, 4, 5]),
            ("a漢b", &[0, 1, 2, 3]),
            ("$漢", &[0, 1, 2]),
            ("ひ\u{3099}カ", &[0, 2, 3]),
            ("a\u{301}b", &[0, 3]),
            ("〆'ヽー゛〇「", &[0, 1, 2, 5, 6, 7]),
            ("〇Ａーーひ", &[0, 2, 5]),
            ("a'゛ひゝ'・", &[0, 1, 2, 5, 6, 7]),
            ("한ゝ・らー", &[0, 1, 5]),
            ("ら字字々カ", &[0, 1, 4, 5]),
            ("カ〇a〇字ヽ", &[0, 1, 4, 5, 6]),
            ("、・ヽゝゝヽb", &[0, 1, 3, 5, 6, 7]),
            ("_ヽカ한タタ", &[0, 1, 3, 4, 6]),
            ("1ヽタらら", &[0, 1, 3, 5]),
        ];
        for &(text, expected) in cases {
            assert_eq!(java_word_bounds(&text.chars().collect::<Vec<_>>()), expected, "{text}");
        }
    }
}
