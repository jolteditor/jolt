//! The selected text of a terminal.

use std::ops::Range;

use jolt_terminal::{Line, Shown};

/// A place between two characters: the number of a line, and a byte offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Point {
    pub line: u64,
    pub offset: usize,
}

/// What a drag selects: characters, or whole words or lines after a double or triple click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unit {
    Character,
    Word,
    Line,
}

impl Unit {
    pub fn of_clicks(count: usize) -> Self {
        match count % 3 {
            1 => Self::Character,
            2 => Self::Word,
            _ => Self::Line,
        }
    }

    fn around(self, at: Point, shown: &Shown) -> Range<Point> {
        let Some(line) = shown.line(at.line) else { return at..at };
        match self {
            Self::Character => at..at,
            Self::Word => {
                let word = word_at(&line.text, at.offset);
                Point { offset: word.start, ..at }..Point { offset: word.end, ..at }
            }
            // With the line break, as in an editor.
            Self::Line if at.line + 1 < shown.extent().end => Point { offset: 0, ..at }..Point { line: at.line + 1, offset: 0 },
            Self::Line => Point { offset: 0, ..at }..Point { offset: line.text.len(), ..at },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    /// What the first click selected.
    anchor: Range<Point>,
    unit: Unit,
    pub range: Range<Point>,
}

impl Selection {
    pub fn new(at: Point, unit: Unit, shown: &Shown) -> Self {
        let anchor = unit.around(at, shown);
        Self { anchor: anchor.clone(), unit, range: anchor }
    }

    pub fn all(shown: &Shown) -> Self {
        let extent = shown.extent();
        let last = extent.end.saturating_sub(1).max(extent.first);
        let end = Point { line: last, offset: shown.line(last).map_or(0, |line| line.text.len()) };
        let range = Point { line: extent.first, offset: 0 }..end;
        Self { anchor: range.clone(), unit: Unit::Character, range }
    }

    pub fn extend_to(&mut self, at: Point, shown: &Shown) {
        let head = self.unit.around(at, shown);
        self.range = self.anchor.start.min(head.start)..self.anchor.end.max(head.end);
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    /// The selected part of a line, and whether the line break after it is selected.
    pub fn on_line(&self, number: u64, line: &Line) -> Option<(Range<usize>, bool)> {
        let Range { start, end } = self.range;
        if self.is_empty() || !(start.line..=end.line).contains(&number) {
            return None;
        }
        // The text can have changed since it was selected.
        let limit = |offset: usize| line.text.floor_char_boundary(offset);
        let from = if number == start.line { limit(start.offset) } else { 0 };
        let to = if number == end.line { limit(end.offset) } else { line.text.len() };
        Some((from..to.max(from), number < end.line))
    }

    /// The selected lines that aren't loaded.
    pub fn missing(&self, shown: &Shown) -> Option<Range<u64>> {
        shown.missing(self.range.start.line..self.range.end.line + 1)
    }

    pub fn text(&self, shown: &Shown) -> String {
        let mut text = String::new();
        for number in self.range.start.line..=self.range.end.line {
            let Some(line) = shown.line(number) else { continue };
            let Some((part, has_break)) = self.on_line(number, line) else { continue };
            text.push_str(&line.text[part]);
            if has_break && !line.goes_on {
                text.push('\n');
            }
        }
        text
    }
}

/// The word at an offset, or the run of other characters of the same kind.
fn word_at(text: &str, offset: usize) -> Range<usize> {
    fn kind(character: char) -> u8 {
        match character {
            character if character.is_alphanumeric() || character == '_' => 0,
            character if character.is_whitespace() => 1,
            _ => 2,
        }
    }
    let offset = text.floor_char_boundary(offset);
    let after = text[offset..].chars().next().map(kind);
    let before = text[..offset].chars().next_back().map(kind);
    // At the end of a word, it is the word.
    let wanted = match (before, after) {
        (Some(0), Some(1 | 2) | None) => 0,
        (_, Some(kind)) => kind,
        (Some(kind), None) => kind,
        (None, None) => return offset..offset,
    };
    let start = text[..offset].char_indices().rev().take_while(|(_, character)| kind(*character) == wanted).last();
    let end = text[offset..].char_indices().find(|(_, character)| kind(*character) != wanted);
    start.map_or(offset, |(at, _)| at)..end.map_or(text.len(), |(at, _)| offset + at)
}

#[cfg(test)]
mod tests {
    use jolt_terminal::{Change, Extent, Update};

    use super::*;

    fn shown(lines: &[(&str, bool)]) -> Shown {
        let mut shown = Shown::default();
        let extent = Extent { first: 5, top: 5, rows_above: 0, end: 5 + lines.len() as u64 };
        let change = |(number, (text, goes_on)): (u64, &(&str, bool))| {
            let middle = Line { text: (*text).into(), goes_on: *goes_on, ..Line::default() };
            Change { number, start: 0, end: 0, middle }
        };
        let changes = (5..).zip(lines).map(change).collect();
        shown.apply(Update { extent: Some(extent), changes, ..Update::default() }).unwrap();
        shown
    }

    #[test]
    fn words() {
        let text = "ls -la größe_2";
        assert_eq!([0, 1, 2, 3, 4, 9].map(|at| word_at(text, at)), [0..2, 0..2, 0..2, 3..4, 4..6, 7..text.len()]);
        assert_eq!(word_at("a  b", 2), 1..3);
        assert_eq!(word_at("", 0), 0..0);
    }

    #[test]
    fn selecting() {
        let shown = shown(&[("one two", false), ("three ", true), ("four", false), ("", false)]);
        let at = |line, offset| Point { line, offset };
        let mut selection = Selection::new(at(5, 5), Unit::Character, &shown);
        assert!(selection.is_empty());
        selection.extend_to(at(7, 2), &shown);
        // The third line continues the second one.
        assert_eq!(selection.text(&shown), "wo\nthree fo");
        selection.extend_to(at(5, 1), &shown);
        assert_eq!(selection.text(&shown), "ne t");

        let mut selection = Selection::new(at(5, 5), Unit::Word, &shown);
        assert_eq!(selection.text(&shown), "two");
        selection.extend_to(at(5, 1), &shown);
        assert_eq!(selection.text(&shown), "one two");
        selection.extend_to(at(6, 1), &shown);
        assert_eq!(selection.text(&shown), "two\nthree");

        assert_eq!(Selection::new(at(5, 5), Unit::Line, &shown).text(&shown), "one two\n");
        assert_eq!(Selection::all(&shown).text(&shown), "one two\nthree four\n");
    }
}
