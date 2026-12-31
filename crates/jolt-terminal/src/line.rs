use std::ops::Range;

use crate::CellStyle;

/// A logical line of the terminal: text up to a line break, not wrapped. All ranges are byte ranges of `text`, sorted and merged.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Line {
    pub text: String,
    /// Text outside these ranges has the default style.
    pub styles: Vec<(Range<usize>, CellStyle)>,
    /// URLs of hyperlinks (OSC 8).
    pub links: Vec<(Range<usize>, String)>,
    /// Cells that are not a single character of width 1. The widths come from the emulator, so that client and emulator wrap alike.
    pub cells: Vec<(Range<usize>, CellRun)>,
    /// The line was split because of its length and continues in the next one.
    pub goes_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellRun {
    /// Each character is a cell of width 2.
    Wide,
    /// All characters form one cell, such as a letter with a combining accent.
    Cluster { columns: u8 },
}

impl Line {
    /// Appends a cell with a non-empty text.
    pub fn push(&mut self, text: &str, columns: u8, style: &CellStyle, link: Option<&str>) {
        let range = self.text.len()..self.text.len() + text.len();
        self.text.push_str(text);
        if *style != CellStyle::default() {
            join(&mut self.styles, range.clone(), style);
        }
        if let Some(link) = link {
            match self.links.last_mut() {
                Some((last, same)) if last.end == range.start && same == link => last.end = range.end,
                _ => self.links.push((range.clone(), link.into())),
            }
        }
        match (text.chars().nth(1).is_none(), columns) {
            (true, 1) => {}
            (true, 2) => join(&mut self.cells, range, &CellRun::Wide),
            _ => self.cells.push((range, CellRun::Cluster { columns })),
        }
    }

    /// The byte range and the width of each cell.
    pub fn cells(&self) -> impl Iterator<Item = (Range<usize>, u8)> {
        let (mut at, mut runs) = (0, self.cells.iter().peekable());
        std::iter::from_fn(move || {
            let character = self.text.get(at..)?.chars().next()?;
            while runs.next_if(|(range, _)| range.end <= at).is_some() {}
            let (len, columns) = match runs.peek() {
                Some((range, run)) if range.start <= at => match run {
                    CellRun::Wide => (character.len_utf8(), 2),
                    CellRun::Cluster { columns } => (range.end - at, *columns),
                },
                _ => (character.len_utf8(), 1),
            };
            at += len;
            Some((at - len..at, columns))
        })
    }

    /// The start offsets of the rows after wrapping at `width`. An empty line has one row.
    pub fn rows(&self, width: u16) -> Vec<usize> {
        let width = usize::from(width.max(1));
        if self.cells.is_empty() && self.text.is_ascii() {
            return (0..self.text.len().max(1)).step_by(width).collect();
        }
        let (mut rows, mut used) = (vec![0], 0);
        for (range, columns) in self.cells() {
            // A wide character isn't cut in two.
            if used > 0 && used + usize::from(columns) > width {
                rows.push(range.start);
                used = 0;
            }
            used += usize::from(columns);
        }
        rows
    }

    /// The length of the common prefix in bytes, including styles, links and cells.
    fn same_start(&self, other: &Self) -> usize {
        let same = self.text.bytes().zip(other.text.bytes()).take_while(|(one, other)| one == other).count();
        let same = same
            .min(first_difference(&self.styles, &other.styles))
            .min(first_difference(&self.links, &other.links))
            .min(first_difference(&self.cells, &other.cells));
        self.start_of_cell(same).min(other.start_of_cell(same))
    }

    /// The length of the common suffix in bytes, at most `most`.
    fn same_end(&self, other: &Self, most: usize) -> usize {
        let same = self.text.bytes().rev().zip(other.text.bytes().rev()).take_while(|(one, other)| one == other).count();
        let (len, other_len) = (self.text.len(), other.text.len());
        let same = same
            .min(most)
            .min(first_difference(&mirrored(&self.styles, len), &mirrored(&other.styles, other_len)))
            .min(first_difference(&mirrored(&self.links, len), &mirrored(&other.links, other_len)))
            .min(first_difference(&mirrored(&self.cells, len), &mirrored(&other.cells, other_len)));
        (len - self.end_of_cell(len - same)).min(other_len - other.end_of_cell(other_len - same))
    }

    fn start_of_cell(&self, at: usize) -> usize {
        self.cluster_at(at).map_or_else(|| self.text.floor_char_boundary(at), |cluster| cluster.start)
    }

    fn end_of_cell(&self, at: usize) -> usize {
        self.cluster_at(at).map_or_else(|| self.text.ceil_char_boundary(at), |cluster| cluster.end)
    }

    /// The multi-character cell that contains this offset.
    fn cluster_at(&self, at: usize) -> Option<Range<usize>> {
        let inside = |(range, run): &&(Range<usize>, CellRun)| range.start < at && at < range.end && *run != CellRun::Wide;
        self.cells.iter().find(inside).map(|(range, _)| range.clone())
    }

    /// The difference to an older version of the line: the lengths of the unchanged prefix and suffix, and the new text between them.
    pub(crate) fn difference(&self, before: &Self) -> (usize, usize, Self) {
        let start = self.same_start(before);
        let longest = self.text.len().min(before.text.len()) - start;
        let end = self.same_end(before, longest);
        let middle = self.part(start..self.text.len() - end).expect("bounds of cells");
        (start, end, Self { goes_on: self.goes_on, ..middle })
    }

    /// `None` if the range is out of bounds.
    pub fn part(&self, wanted: Range<usize>) -> Option<Self> {
        Some(Self {
            text: self.text.get(wanted.clone())?.into(),
            styles: within(&self.styles, &wanted),
            links: within(&self.links, &wanted),
            cells: within(&self.cells, &wanted),
            goes_on: false,
        })
    }

    pub fn append(&mut self, other: Self) {
        let len = self.text.len();
        self.text.push_str(&other.text);
        let moved = |range: Range<usize>| range.start + len..range.end + len;
        other.styles.into_iter().for_each(|(range, style)| join(&mut self.styles, moved(range), &style));
        other.links.into_iter().for_each(|(range, link)| join(&mut self.links, moved(range), &link));
        for (range, run) in other.cells {
            match run {
                CellRun::Wide => join(&mut self.cells, moved(range), &run),
                CellRun::Cluster { .. } => self.cells.push((moved(range), run)),
            }
        }
        self.goes_on = other.goes_on;
    }

    /// Whether all ranges are valid and sorted. To be checked for lines received over the connection.
    pub fn is_sound(&self) -> bool {
        fn are_sound<T>(ranges: &[(Range<usize>, T)], text: &str) -> bool {
            let mut end = 0;
            ranges.iter().all(|(range, _)| {
                let is_sound = end <= range.start && range.start < range.end && text.get(range.clone()).is_some();
                end = range.end;
                is_sound
            })
        }
        are_sound(&self.styles, &self.text) && are_sound(&self.links, &self.text) && are_sound(&self.cells, &self.text)
    }
}

/// Appends a range, merging it with an adjacent one of the same value.
fn join<T: PartialEq + Clone>(ranges: &mut Vec<(Range<usize>, T)>, range: Range<usize>, value: &T) {
    match ranges.last_mut() {
        Some((last, same)) if last.end == range.start && same == value => last.end = range.end,
        _ => ranges.push((range, value.clone())),
    }
}

fn within<T: Clone>(ranges: &[(Range<usize>, T)], wanted: &Range<usize>) -> Vec<(Range<usize>, T)> {
    let cut = |range: &Range<usize>| range.start.max(wanted.start) - wanted.start..range.end.min(wanted.end).saturating_sub(wanted.start);
    let inside = ranges.iter().filter(|(range, _)| range.start < wanted.end && wanted.start < range.end);
    inside.map(|(range, value)| (cut(range), value.clone())).collect()
}

fn mirrored<T: Clone>(ranges: &[(Range<usize>, T)], len: usize) -> Vec<(Range<usize>, T)> {
    ranges.iter().rev().map(|(range, value)| (len - range.end..len - range.start, value.clone())).collect()
}

/// The first offset where the two lists differ, or `usize::MAX`.
fn first_difference<T: PartialEq>(one: &[(Range<usize>, T)], other: &[(Range<usize>, T)]) -> usize {
    for ((range, value), (other_range, other_value)) in one.iter().zip(other) {
        if range.start != other_range.start {
            return range.start.min(other_range.start);
        }
        if value != other_value {
            return range.start;
        }
        if range.end != other_range.end {
            return range.end.min(other_range.end);
        }
    }
    let both = one.len().min(other.len());
    one.get(both).or(other.get(both)).map_or(usize::MAX, |(range, _)| range.start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    fn colored(color: u8) -> CellStyle {
        CellStyle { foreground: Color::Palette(color), ..CellStyle::default() }
    }

    /// A line from cells of (text, width, palette color).
    fn line(cells: &[(&str, u8, u8)]) -> Line {
        let mut line = Line::default();
        for (text, columns, color) in cells {
            let style = if *color == 0 { CellStyle::default() } else { colored(*color) };
            line.push(text, *columns, &style, None);
        }
        line
    }

    #[test]
    fn wraps_like_a_terminal() {
        let plain = Line { text: "abcdefgh".into(), ..Line::default() };
        assert_eq!(plain.rows(3), [0, 3, 6]);
        assert_eq!((plain.rows(4), plain.rows(8), Line::default().rows(5)), (vec![0, 4], vec![0], vec![0]));
        // The wide one doesn't fit into the first row.
        let wide = line(&[("a", 1, 0), ("b", 1, 0), ("你", 2, 0), ("e\u{301}", 1, 0), ("x", 1, 0)]);
        assert_eq!(wide.rows(3), [0, 2, 8]);
        let columns: Vec<_> = wide.cells().map(|(range, columns)| (&wide.text[range], columns)).collect();
        assert_eq!(columns, [("a", 1), ("b", 1), ("你", 2), ("e\u{301}", 1), ("x", 1)]);
    }

    #[test]
    fn only_what_differs() {
        let check = |before: &Line, after: &Line| {
            let (start, end, middle) = after.difference(before);
            let mut made = before.part(0..start).expect("a part");
            made.append(middle.clone());
            made.append(before.part(before.text.len() - end..before.text.len()).expect("a part"));
            made.goes_on = middle.goes_on;
            assert_eq!(&made, after);
            (start, end, middle.text)
        };
        let plain = |text: &str| Line { text: text.into(), ..Line::default() };
        assert_eq!(check(&plain("$ carg"), &plain("$ cargo")), (6, 0, "o".into()));
        assert_eq!(check(&plain("$ cago"), &plain("$ cargo")), (4, 2, "r".into()));
        assert_eq!(check(&plain("aaa"), &plain("aa")), (2, 0, "".into()));
        assert_eq!(check(&plain("hello"), &plain("helllo")), (4, 1, "l".into()));
        assert_eq!(check(&plain("ä"), &plain("ö")), (0, 0, "ö".into()));
        // The same text in another color.
        let (red, green) = (line(&[("a", 1, 0), ("b", 1, 1), ("c", 1, 1)]), line(&[("a", 1, 0), ("b", 1, 1), ("c", 1, 2)]));
        assert_eq!(check(&red, &green), (2, 0, "c".into()));
        // Not a part of a cell.
        let (one, other) = (line(&[("e\u{301}", 1, 0), ("x", 1, 0)]), line(&[("e\u{302}", 1, 0), ("x", 1, 0)]));
        assert_eq!(check(&one, &other), (0, 1, "e\u{302}".into()));
    }
}
