//! How far each line of a text is indented, kept through its changes: drawing the indent guides of a long block needs the lines
//! far above it on every frame.

use std::sync::{Arc, OnceLock};

use ropey::{Rope, RopeSlice};

use crate::line_actions::visual_column;

/// Stands for a line with nothing on it.
const BLANK: u32 = u32::MAX;

/// Read when they are first asked for.
#[derive(Clone, Default)]
pub(crate) struct LineIndents(OnceLock<Arc<Known>>);

#[derive(Clone)]
struct Known {
    tab: usize,
    columns: Vec<u32>,
}

/// The lines about to change: where they start, how many there are, and how many the text has.
pub(crate) struct Changing {
    first: usize,
    count: usize,
    lines: usize,
}

fn columns(line: RopeSlice, tab: usize) -> u32 {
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

impl LineIndents {
    /// The columns each line is indented by; none if it is blank.
    pub fn get(&self, rope: &Rope, tab: usize) -> impl Fn(usize) -> Option<usize> {
        let read = || Arc::new(Known { tab, columns: rope.lines().map(|line| columns(line, tab)).collect() });
        let known = self.0.get_or_init(read);
        let known = if known.tab == tab { known.clone() } else { read() };
        move |line| known.columns.get(line).copied().filter(|columns| *columns != BLANK).map(|columns| columns as usize)
    }

    /// Before the characters `start..end` change. A line break next to them may join with one in them.
    pub fn before_change(&self, rope: &Rope, start: usize, end: usize) -> Option<Changing> {
        self.0.get()?;
        let first = rope.char_to_line(start).saturating_sub(1);
        let lines = rope.len_lines();
        Some(Changing { first, count: (rope.char_to_line(end) + 2).min(lines) - first, lines })
    }

    pub fn changed(&mut self, rope: &Rope, change: Changing) {
        let Some(known) = self.0.get_mut() else { return };
        let Known { tab, columns: all } = Arc::make_mut(known);
        let count = change.count + rope.len_lines() - change.lines;
        let new = rope.lines_at(change.first).take(count).map(|line| columns(line, *tab));
        all.splice(change.first..change.first + change.count, new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_keep_the_indents_right() {
        let mut rope = Rope::from_str("a\n  b\r\n\tc\n   \n    d");
        let mut indents = LineIndents::default();
        let all = |indents: &LineIndents, rope: &Rope| {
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
            assert_eq!(all(&indents, &rope), all(&LineIndents::default(), &rope), "{piece:?} at {start}..{end}: {rope:?}");
        }
    }
}
