//! The rows of a terminal's lines after wrapping.

use std::collections::BTreeMap;

use jolt_terminal::{Position, Shown};

/// A row: the number of its line, and which of the line's rows it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    pub line: u64,
    pub row: usize,
}

impl Place {
    /// The position of a column of the row.
    pub fn cell(self, column: usize, columns: usize) -> Option<Position> {
        Some(Position { line: self.line, cell: u32::try_from(self.row * columns + column).ok()? })
    }
}

/// Rows are counted from the oldest line of the scrollback. Lines that aren't loaded count as one row.
#[derive(Debug, Default)]
pub(super) struct Rows {
    columns: u16,
    is_alternate: bool,
    first: u64,
    end: u64,
    /// The additional rows of lines that take more than one.
    additional: BTreeMap<u64, usize>,
    /// Their sum.
    sum: usize,
}

impl Rows {
    /// Follows an update. `changed` are the lines that are new or different.
    pub fn update(&mut self, shown: &Shown, changed: impl IntoIterator<Item = u64>) {
        let (extent, columns) = (shown.extent(), shown.state.size.columns);
        let is_same = (columns, shown.state.is_alternate) == (self.columns, self.is_alternate);
        (self.columns, self.is_alternate, self.first, self.end) = (columns, shown.state.is_alternate, extent.first, extent.end);
        if is_same {
            let after = self.additional.split_off(&extent.end);
            let kept = self.additional.split_off(&extent.first);
            let removed = std::mem::replace(&mut self.additional, kept);
            self.sum -= removed.values().chain(after.values()).sum::<usize>();
            changed.into_iter().for_each(|number| self.measure(shown, number));
        } else {
            self.additional.clear();
            self.sum = 0;
            (extent.first..extent.end).for_each(|number| self.measure(shown, number));
        }
    }

    fn measure(&mut self, shown: &Shown, number: u64) {
        let additional = shown.line(number).map_or(0, |line| line.rows(self.columns).len() - 1);
        let before = if additional == 0 || !(self.first..self.end).contains(&number) {
            self.additional.remove(&number)
        } else {
            self.sum += additional;
            self.additional.insert(number, additional)
        };
        self.sum -= before.unwrap_or(0);
    }

    pub fn count(&self) -> usize {
        (self.end - self.first) as usize + self.sum
    }

    fn rows_of(&self, line: u64) -> usize {
        1 + self.additional.get(&line).copied().unwrap_or(0)
    }

    /// The index of a row, or of the nearest one that exists.
    pub fn index(&self, place: Place) -> usize {
        if place.line < self.first {
            return 0;
        }
        if place.line >= self.end {
            return self.count().saturating_sub(1);
        }
        // The lines near the end are the usual ones.
        let after = self.additional.range(place.line..).map(|(_, additional)| additional).sum::<usize>();
        (place.line - self.first) as usize + self.sum - after + place.row.min(self.rows_of(place.line) - 1)
    }

    /// The first rows of lines, which are in ascending order.
    pub fn indexes(&self, lines: impl IntoIterator<Item = u64>) -> Vec<usize> {
        let (mut additional, mut before) = (self.additional.iter().peekable(), 0);
        let lines = lines.into_iter().filter(|line| (self.first..self.end).contains(line));
        let index = |line: u64| {
            while let Some((_, rows)) = additional.next_if(|(number, _)| **number < line) {
                before += rows;
            }
            (line - self.first) as usize + before
        };
        lines.map(index).collect()
    }

    /// The row with an index. Past the end, it is the last one.
    pub fn at(&self, index: usize) -> Place {
        let last = Place { line: self.end.saturating_sub(1).max(self.first), row: usize::MAX };
        if index >= self.count() {
            return Place { row: self.rows_of(last.line) - 1, ..last };
        }
        let from_end = self.count() - index;
        // How many rows come after the lines that were looked at.
        let mut passed = 0;
        let mut line = self.end;
        for (number, additional) in self.additional.iter().rev() {
            let between = (line - number - 1) as usize;
            if passed + between >= from_end {
                break;
            }
            passed += between;
            if passed + additional + 1 >= from_end {
                return Place { line: *number, row: passed + additional + 1 - from_end };
            }
            passed += additional + 1;
            line = *number;
        }
        Place { line: line - (from_end - passed) as u64, row: 0 }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use jolt_terminal::{Change, Extent, Line, Size, State, Update};

    use super::*;

    #[test]
    fn rows_have_an_index() {
        let mut shown = Shown::default();
        let mut rows = Rows::default();
        let line = |number: u64, len: usize| {
            let middle = Line { text: "x".repeat(len), ..Line::default() };
            Change { number, start: 0, end: 0, middle }
        };
        let mut take = |rows: &mut Rows, columns: u16, first: u64, end: u64, changes: Vec<Change>| {
            let state = State { size: Size { columns, rows: 4 }, ..State::default() };
            let extent = Extent { first, top: first, rows_above: 0, end };
            let changed: Vec<_> = changes.iter().map(|change| change.number).collect();
            shown.apply(Update { state: Some(state), extent: Some(extent), changes, ..Update::default() }).unwrap();
            rows.update(&shown, changed);
            // The lengths of all lines, in rows.
            let lens = (first..end).map(|number| shown.line(number).map_or(1, |line| Arc::clone(line).rows(columns).len()));
            let all: Vec<_> = (first..).zip(lens).flat_map(|(line, len)| (0..len).map(move |row| Place { line, row })).collect();
            assert_eq!(rows.count(), all.len());
            for (index, place) in all.iter().enumerate() {
                assert_eq!((rows.at(index), rows.index(*place)), (*place, index));
            }
            assert_eq!(Some(&rows.at(all.len())), all.last());
            let starts: Vec<_> = (first..end).map(|line| rows.index(Place { line, row: 0 })).collect();
            assert_eq!(rows.indexes(0..end + 5), starts);
        };
        take(&mut rows, 10, 0, 1, vec![line(0, 0)]);
        take(&mut rows, 10, 0, 6, vec![line(1, 25), line(2, 10), line(4, 11), line(5, 31)]);
        // Line 3 isn't loaded.
        take(&mut rows, 10, 2, 7, vec![line(5, 3), line(6, 20)]);
        take(&mut rows, 4, 2, 7, Vec::new());
        take(&mut rows, 4, 6, 7, Vec::new());
        assert_eq!(rows.index(Place { line: 1, row: 0 }), 0);
        assert_eq!(rows.index(Place { line: 9, row: 3 }), rows.count() - 1);
    }
}
