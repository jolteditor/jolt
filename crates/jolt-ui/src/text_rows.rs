//! The rows a text field or area draws its text in: a line each, or as many as a line needs that is wrapped at the area's width.
//!
//! What Swing's text components do was found by trying them in the reference: a tab goes on at the next multiple of eight times the
//! width of an "m"; a row that breaks at white space keeps that character, also where it doesn't fit; a word longer than a row
//! breaks where the row is full. A caret where a line was wrapped is at the start of the next row, so that the end of the row before
//! is in front of its last character.

use std::ops::Range;

use gpui::{App, Pixels, Point, ShapedLine, TextAlign, Window, point, px};

use crate::text_metrics::closest_index;
use crate::wrapped_text::breaks_between;

/// How an area goes on with a line that is wider than it is (`JTextArea.setLineWrap`, `setWrapStyleWord`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineWrap {
    /// To its right, where it can be scrolled to.
    #[default]
    None,
    /// In the next row, after white space.
    Words,
    /// In the next row, in the middle of words too.
    Anywhere,
}

pub(crate) struct Row {
    /// Its first byte in the text.
    pub start: usize,
    /// Without a line break.
    pub len: usize,
    /// Its line does in the next row.
    pub goes_on: bool,
    pub width: Pixels,
    /// Where its last character starts, from its own start.
    last: usize,
    /// The text before, between and after its tabs.
    pieces: Vec<Piece>,
    /// See [`Rows::echo`].
    echo: Option<Pixels>,
}

struct Piece {
    /// Its first byte in the row.
    start: usize,
    x: Pixels,
    line: ShapedLine,
    /// The line's own is rounded.
    width: Pixels,
}

impl Row {
    pub fn end(&self) -> usize {
        self.start + self.len
    }

    /// Where a caret is that belongs to it and is as far right as one goes.
    pub fn last_caret(&self) -> usize {
        if self.goes_on { self.start + self.last } else { self.end() }
    }

    /// Where a byte of the text is in it.
    pub fn x(&self, at: usize) -> Pixels {
        let at = at.saturating_sub(self.start).min(self.len);
        let piece = self.pieces.iter().rfind(|piece| piece.start <= at).unwrap_or(&self.pieces[0]);
        piece.x + if at - piece.start == piece.line.len() { piece.width } else { piece.line.x_for_index(at - piece.start) }
    }

    /// The byte of the text that a caret closest to `x` is in front of.
    pub fn closest(&self, x: Pixels) -> usize {
        // `PasswordView.viewToModel`, as the reference does it: in front of the one it is over, also at its right half.
        if let Some(width) = self.echo {
            let over = (x / width).floor().max(0.) as usize;
            return self.pieces.get(over).map_or(self.end(), |piece| self.start + piece.start);
        }
        let mut at = self.len;
        for (index, piece) in self.pieces.iter().enumerate() {
            let end = piece.x + piece.width;
            match self.pieces.get(index + 1) {
                // Past the text before a tab, on the nearer side of that.
                Some(next) if x >= end && x < (end + next.x) / 2. => {
                    at = piece.start + piece.line.len();
                    break;
                }
                Some(_) if x >= end => {}
                _ => {
                    at = piece.start + closest_index(&piece.line, x - piece.x);
                    break;
                }
            }
        }
        (self.start + at).min(self.last_caret())
    }

    pub fn paint(&self, origin: Point<Pixels>, line_height: Pixels, window: &mut Window, cx: &mut App) {
        for piece in &self.pieces {
            piece.line.paint(origin + point(piece.x, px(0.)), line_height, TextAlign::Left, None, window, cx).ok();
        }
    }
}

/// Lays a text out.
pub(crate) struct Rows<'a> {
    pub text: &'a str,
    /// Shapes a part of the text that has no tabs or line breaks.
    pub shape: &'a dyn Fn(Range<usize>) -> ShapedLine,
    /// How wide a character is.
    pub advance: &'a dyn Fn(char) -> Pixels,
    /// From one tab stop to the next.
    pub tab: Pixels,
    /// How wide each character is of a text that stands for another, a password's (`PasswordView.drawEchoCharacter`).
    pub echo: Option<Pixels>,
}

impl Rows<'_> {
    /// A row for each line, or for all of the text.
    pub fn lines(&self, multiline: bool) -> Vec<Row> {
        if multiline { self.each_line().map(|line| self.row(line, false)).collect() } else { vec![self.row(0..self.text.len(), false)] }
    }

    /// Rows no wider than `width`.
    pub fn wrapped(&self, wrap: LineWrap, width: Pixels) -> Vec<Row> {
        if wrap == LineWrap::None {
            return self.lines(true);
        }
        let mut rows = Vec::new();
        for line in self.each_line() {
            let mut start = line.start;
            for end in breaks(&self.characters(line.clone()), self.tab, wrap, width) {
                rows.push(self.row(start..line.start + end, true));
                start = line.start + end;
            }
            rows.push(self.row(start..line.end, false));
        }
        rows
    }

    fn each_line(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = 0;
        self.text.split('\n').map(move |line| {
            let from = start;
            start += line.len() + 1;
            from..from + line.len()
        })
    }

    /// Its parts without tabs.
    fn parts(&self, range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = range.start;
        self.text[range].split('\t').map(move |part| {
            let from = start;
            start += part.len() + 1;
            from..from + part.len()
        })
    }

    fn row(&self, range: Range<usize>, goes_on: bool) -> Row {
        let mut x = px(0.);
        let mut pieces = Vec::new();
        if let Some(width) = self.echo {
            for (at, character) in self.text[range.clone()].char_indices() {
                let start = range.start + at;
                pieces.push(Piece { start: at, x, line: (self.shape)(start..start + character.len_utf8()), width });
                x += width;
            }
        }
        let parts: Vec<_> = if self.echo.is_some() { Vec::new() } else { self.parts(range.clone()).collect() };
        for part in parts {
            if part.start > range.start {
                x = next_stop(x, self.tab);
            }
            let line = (self.shape)(part.clone());
            let width = self.width(part.clone(), &line);
            pieces.push(Piece { start: part.start - range.start, x, line, width });
            x += width;
        }
        let last = self.text[range.clone()].char_indices().next_back().map_or(0, |(at, _)| at);
        Row { start: range.start, len: range.len(), goes_on, width: x, last, pieces, echo: self.echo }
    }

    /// Up to the end of its last character.
    fn width(&self, part: Range<usize>, line: &ShapedLine) -> Pixels {
        let last = self.text[part].char_indices().next_back();
        last.map_or(px(0.), |(at, character)| line.x_for_index(at) + (self.advance)(character))
    }

    /// Each character of a line and its width; a tab's isn't known yet.
    fn characters(&self, line: Range<usize>) -> Vec<(char, Pixels)> {
        let mut characters = Vec::new();
        for part in self.parts(line.clone()) {
            if part.start > line.start {
                characters.push(('\t', px(0.)));
            }
            let shaped = (self.shape)(part.clone());
            let width = self.width(part.clone(), &shaped);
            // Where each glyph starts; a character that shares its glyph with the one before is no wider for it.
            let mut glyphs = shaped.runs.iter().flat_map(|run| &run.glyphs).map(|glyph| (glyph.index, glyph.position.x)).peekable();
            let mut before = px(0.);
            for (at, character) in self.text[part].char_indices() {
                while glyphs.next_if(|(index, _)| *index <= at).is_some() {}
                let next = glyphs.peek().map_or(width, |(index, x)| if *index == at + character.len_utf8() { *x } else { before });
                characters.push((character, (next - before).max(px(0.))));
                before = next.max(before);
            }
        }
        characters
    }
}

/// The next tab stop after `x`.
fn next_stop(x: Pixels, tab: Pixels) -> Pixels {
    tab * ((x / tab).floor() + 1.)
}

/// The bytes that rows after the first start at.
fn breaks(characters: &[(char, Pixels)], tab: Pixels, wrap: LineWrap, width: Pixels) -> Vec<usize> {
    let mut breaks = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    loop {
        let mut x = px(0.);
        let full = characters[start..].iter().position(|(character, advance)| {
            x = if *character == '\t' { next_stop(x, tab) } else { x + *advance };
            x > width
        });
        let Some(full) = full else { return breaks };
        let at = |index: usize| characters[start + index].0;
        let end = match wrap {
            LineWrap::Words => word_break(at, full).unwrap_or(full),
            LineWrap::None | LineWrap::Anywhere => full,
        };
        // A character wider than the area has a row of its own.
        let end = start + end.max(1);
        bytes += characters[start..end].iter().map(|(character, _)| character.len_utf8()).sum::<usize>();
        breaks.push(bytes);
        start = end;
    }
}

/// Where a row that is full before the character `full` ends at a word: after the closest white space, that character's too. The
/// first one beyond Latin-1 on the way there has the line's break found by the rules for all scripts.
fn word_break(at: impl Fn(usize) -> char, full: usize) -> Option<usize> {
    for index in (0..=full).rev() {
        let character = at(index);
        if u32::from(character) > 0xFF {
            let breaks = |index: &usize| breaks_between(index.checked_sub(2).map(&at), at(index - 1), at(*index), true);
            return (1..=full).rev().find(breaks);
        }
        if character.is_whitespace() {
            return Some(index + 1);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The characters each row starts with, each character being 10 wide and a tab stop 80 from the next.
    fn wrapped(text: &str, wrap: LineWrap, width: f32) -> Vec<&str> {
        let characters: Vec<_> = text.chars().map(|character| (character, px(10.))).collect();
        let mut rows = Vec::new();
        let mut start = 0;
        for end in breaks(&characters, px(80.), wrap, px(width)) {
            rows.push(&text[start..end]);
            start = end;
        }
        rows.push(&text[start..]);
        rows
    }

    #[test]
    fn rows_break_as_in_swing() {
        assert_eq!(wrapped("one two three", LineWrap::Words, 100.), ["one two ", "three"]);
        assert_eq!(wrapped("one two three", LineWrap::Words, 70.), ["one two ", "three"], "the space needs no room");
        assert_eq!(wrapped("one two three", LineWrap::Anywhere, 100.), ["one two th", "ree"]);
        assert_eq!(wrapped("one twothree", LineWrap::Words, 60.), ["one ", "twothr", "ee"], "a long word is cut");
        assert_eq!(wrapped("one-two", LineWrap::Words, 50.), ["one-t", "wo"], "only white space ends a word");
        assert_eq!(wrapped("over  ", LineWrap::Words, 40.), ["over ", " "]);
        assert_eq!(wrapped("over ", LineWrap::Words, 40.), ["over ", ""], "the caret after it has a row");
        assert_eq!(wrapped("a\tb", LineWrap::Words, 80.), ["a\t", "b"]);
        assert_eq!(wrapped("", LineWrap::Words, 40.), [""]);
        assert_eq!(wrapped("ab", LineWrap::Anywhere, 5.), ["a", "b", ""]);
        assert_eq!(wrapped("日本語、日本", LineWrap::Words, 30.), ["日本", "語、日", "本"], "a comma doesn't start a row");
    }
}
