//! How far each line of a text is indented, or how long it is, kept through the text's changes: drawing the indent guides of a
//! long block needs the lines far above it on every frame, and scrolling sideways needs the longest of all lines.

use std::sync::{Arc, OnceLock};

use ropey::{Rope, RopeSlice};

use crate::special_characters;

/// The column after a character at `column`, with tabs of `tab` columns.
pub fn advance(column: usize, ch: char, tab: usize) -> usize {
    column + if ch == '\t' { tab - column % tab } else { 1 }
}

pub fn visual_column(text: &str, tab: usize) -> usize {
    text.chars().fold(0, |column, ch| advance(column, ch, tab))
}

/// Stands for a line with nothing on it.
const BLANK: u32 = u32::MAX;

/// Something counted in columns for each line, read when it is first asked for.
#[derive(Clone)]
pub struct LineColumns {
    of: fn(RopeSlice, usize) -> u32,
    known: OnceLock<Arc<Known>>,
}

#[derive(Clone)]
struct Known {
    tab: usize,
    columns: Vec<u32>,
}

/// The lines about to change: where they start, how many there are, and how many the text has.
pub struct Changing {
    first: usize,
    count: usize,
    lines: usize,
}

fn indent(line: RopeSlice, tab: usize) -> u32 {
    let (mut spaces, mut rest) = (0, line.chars());
    let next = rest.by_ref().find(|c| {
        spaces += usize::from(*c == ' ');
        *c != ' '
    });
    match next {
        Some(c) if !c.is_whitespace() => spaces as u32,
        Some('\n' | '\r') | None => BLANK,
        Some(_) => {
            let blanks: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            let is_blank = blanks.chars().count() == line.len_chars();
            if is_blank { BLANK } else { visual_column(&blanks, tab) as u32 }
        }
    }
}

fn length(line: RopeSlice, tab: usize) -> u32 {
    let mut column = 0;
    for chunk in line.chunks() {
        let text = chunk.trim_end_matches(['\n', '\r']);
        if text.bytes().all(|byte| (b' '..=b'~').contains(&byte)) {
            column += text.len();
        } else {
            let after = |column, ch| if ch == '\t' { advance(column, ch, tab) } else { column + special_characters::columns(ch) };
            column = text.chars().fold(column, after);
        }
    }
    column as u32
}

impl LineColumns {
    /// The columns that lines are indented by.
    pub fn indents() -> Self {
        Self { of: indent, known: OnceLock::new() }
    }

    /// How many columns' room lines take, without their breaks.
    pub fn lengths() -> Self {
        Self { of: length, known: OnceLock::new() }
    }

    fn known(&self, rope: &Rope, tab: usize) -> Arc<Known> {
        let read = || Arc::new(Known { tab, columns: rope.lines().map(|line| (self.of)(line, tab)).collect() });
        let known = self.known.get_or_init(read);
        if known.tab == tab { known.clone() } else { read() }
    }

    /// Of each line; none of one without any, if it is blank.
    pub fn get(&self, rope: &Rope, tab: usize) -> impl Fn(usize) -> Option<usize> {
        let known = self.known(rope, tab);
        move |line| known.columns.get(line).copied().filter(|columns| *columns != BLANK).map(|columns| columns as usize)
    }

    /// Goes over all lines.
    pub fn each(&self, rope: &Rope, tab: usize, visit: impl FnMut((usize, u32))) {
        self.known(rope, tab).columns.iter().copied().enumerate().for_each(visit);
    }

    /// Before the characters `start..end` change. A line break next to them may join with one in them.
    pub fn before_change(&self, rope: &Rope, start: usize, end: usize) -> Option<Changing> {
        self.known.get()?;
        let first = rope.char_to_line(start).saturating_sub(1);
        let lines = rope.len_lines();
        Some(Changing { first, count: (rope.char_to_line(end) + 2).min(lines) - first, lines })
    }

    pub fn changed(&mut self, rope: &Rope, change: Changing) {
        let Some(known) = self.known.get_mut() else { return };
        let Known { tab, columns: all } = Arc::make_mut(known);
        let count = change.count + rope.len_lines() - change.lines;
        let new = rope.lines_at(change.first).take(count).map(|line| (self.of)(line, *tab));
        all.splice(change.first..change.first + change.count, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_keep_the_lengths_right() {
        let mut rope = Rope::from_str("a\tb\n\r\n12345");
        let mut lengths = LineColumns::lengths();
        let all = |lengths: &LineColumns, rope: &Rope| {
            let mut all = Vec::new();
            lengths.each(rope, 4, |(_, columns)| all.push(columns));
            all
        };
        assert_eq!(all(&lengths, &rope), [5, 0, 5]);
        // A character that is shown by its code, as wide as that.
        assert_eq!(all(&LineColumns::lengths(), &Rope::from_str("é\u{a0}\0b\ta")), [13]);
        for (start, end, text) in [(3, 4, "é"), (0, 1, ""), (2, 5, ""), (0, 0, "\n\tx\n"), (1, 2, "abc")] {
            let change = lengths.before_change(&rope, start, end).unwrap();
            rope.remove(start..end);
            rope.insert(start, text);
            lengths.changed(&rope, change);
            assert_eq!(all(&lengths, &rope), all(&LineColumns::lengths(), &rope), "{text:?} at {start}..{end}: {rope:?}");
        }
    }

    #[test]
    fn changes_keep_the_indents_right() {
        let mut rope = Rope::from_str("a\n  b\r\n\tc\n   \n    d");
        let mut indents = LineColumns::indents();
        let all = |indents: &LineColumns, rope: &Rope| {
            let at = indents.get(rope, 4);
            (0..rope.len_lines() + 1).map(at).collect::<Vec<_>>()
        };
        assert_eq!(all(&indents, &rope), [Some(0), Some(2), Some(4), None, Some(4), None]);
        let pieces = ["", "\n", "\r", "  ", "x", "\t", "\r\n", "\n  y\n", " \n\n z"];
        let mut seed = 7_usize;
        let mut next = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % below
        };
        for _ in 0..2000 {
            let start = next(rope.len_chars() + 1);
            let end = (start + next(6)).min(rope.len_chars());
            let piece = pieces[next(pieces.len())];
            let change = indents.before_change(&rope, start, end).unwrap();
            rope.remove(start..end);
            rope.insert(start, piece);
            indents.changed(&rope, change);
            assert_eq!(all(&indents, &rope), all(&LineColumns::indents(), &rope), "{piece:?} at {start}..{end}: {rope:?}");
        }
    }
}
