// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/table/JBTable.java
// (DefaultColumnInfoBasedRowSorter).

//! The order of a table's rows by one of its columns, which a click on the column's name chooses and turns around
//! ([`crate::table::Table::set_sorting`]).
//!
//! The rows keep their numbers in the model; the table shows them in places from the top. Rows that are equal keep the model's
//! order, whichever way they are sorted.

use std::cmp::Ordering;
use std::rc::Rc;

use gpui::App;

/// A column the rows are sorted by (`RowSorter.SortKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortKey {
    pub column: usize,
    pub descending: bool,
}

/// Compares two rows of the model by a column of it (`ColumnInfo.getComparator`).
type Compare = dyn Fn(usize, usize, usize, &App) -> Ordering;

#[derive(Clone)]
pub struct Sorting {
    compare: Rc<Compare>,
    /// Whether a column sorts (`ColumnInfo.isSortable`).
    sorts: Rc<dyn Fn(usize) -> bool>,
    /// The clicked column, and those clicked before it, which sort the rows that are equal in it.
    keys: Vec<SortKey>,
    most_keys: usize,
    /// The rows from the top, and the place of each row.
    rows: Vec<usize>,
    places: Vec<Option<usize>>,
}

/// Whether a row of the model shows (`RowFilter`).
pub(crate) type RowFilter = dyn Fn(usize, &App) -> bool;

impl Sorting {
    /// Sorts by the columns `sorts` tells, one at a time (`setMaxSortKeys(1)`), `compare` comparing by a column the two rows after it.
    pub fn new(sorts: impl Fn(usize) -> bool + 'static, compare: impl Fn(usize, usize, usize, &App) -> Ordering + 'static) -> Self {
        Self { compare: Rc::new(compare), sorts: Rc::new(sorts), keys: Vec::new(), most_keys: 1, rows: Vec::new(), places: Vec::new() }
    }

    /// The model's order, for a table that only leaves rows out.
    pub(crate) fn none() -> Self {
        Self::new(|_| false, |_, _, _, _| Ordering::Equal)
    }

    /// Sorted from the start (`SortableColumnModel.getDefaultSortKey`), if the column sorts.
    pub fn by(mut self, column: usize, descending: bool) -> Self {
        self.keys = Some(SortKey { column, descending }).filter(|_| (self.sorts)(column)).into_iter().collect();
        self
    }

    /// By up to `count` columns at a time (`DefaultRowSorter.setMaxSortKeys`; a plain `TableRowSorter` has three).
    pub fn most_keys(mut self, count: usize) -> Self {
        self.most_keys = count;
        self
    }

    pub fn key(&self) -> Option<SortKey> {
        self.keys.first().copied()
    }

    /// `DefaultRowSorter.toggleSortOrder`: up by another column, the other way by the same one. Whether the column sorts.
    pub(crate) fn toggle(&mut self, column: usize) -> bool {
        if !(self.sorts)(column) {
            return false;
        }
        match self.keys.first_mut().filter(|key| key.column == column) {
            Some(key) => key.descending = !key.descending,
            None => {
                self.keys.retain(|key| key.column != column);
                self.keys.insert(0, SortKey { column, descending: false });
                self.keys.truncate(self.most_keys);
            }
        }
        true
    }

    /// Puts those of `count` rows that `filter` lets through in order, and tells how many they are.
    pub(crate) fn sort(&mut self, count: usize, filter: Option<&RowFilter>, cx: &App) -> usize {
        self.rows = (0..count).filter(|&row| filter.is_none_or(|filter| filter(row, cx))).collect();
        self.rows.sort_by(|&row, &other| {
            let by_key = |key: &SortKey| {
                let order = (self.compare)(key.column, row, other, cx);
                if key.descending { order.reverse() } else { order }
            };
            self.keys.iter().map(by_key).find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
        });
        self.places = vec![None; count];
        for (place, &row) in self.rows.iter().enumerate() {
            self.places[row] = Some(place);
        }
        self.rows.len()
    }

    /// `convertRowIndexToModel`.
    pub(crate) fn row_at(&self, place: usize) -> Option<usize> {
        self.rows.get(place).copied()
    }

    /// `convertRowIndexToView`.
    pub(crate) fn place_of(&self, row: usize) -> Option<usize> {
        self.places.get(row).copied().flatten()
    }
}

/// The marks before the digits, in the order that Java's `Collator` has them.
const MARKS: &str = "_,;:!?/.`^~'\"()[]{}@$*\\&#%+<=>|";

/// Compares lower-cased texts as Java's `Collator` does in English: marks, digits, letters; accents, spaces and hyphens only count
/// where the rest is the same.
pub fn collate(a: &str, b: &str) -> Ordering {
    let is_minor = |c: &char| matches!(c, ' ' | '-' | '\u{300}'..='\u{36f}');
    let decomposed = |text: &str| icu_normalizer::DecomposingNormalizerBorrowed::new_nfd().normalize(text).into_owned();
    let major = |text: &str| -> Vec<(u8, u32)> {
        let rank = |c: char| match MARKS.find(c) {
            Some(place) => (0, place as u32),
            None if c.is_numeric() => (1, c as u32),
            None => (2, c as u32),
        };
        text.chars().filter(|c| !is_minor(c)).map(rank).collect()
    };
    let minor = |text: &str| -> Vec<u32> { text.chars().map(|c| if is_minor(&c) { c as u32 } else { 0 }).collect() };
    let (a, b) = (decomposed(a), decomposed(b));
    major(&a).cmp(&major(&b)).then_with(|| minor(&a).cmp(&minor(&b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_in_javas_order() {
        // What `Collator.getInstance(Locale.US)` says.
        let greater = [("a b", "ab"), ("a b", "aa"), ("a-b", "ab"), ("résumé", "resume"), ("iso-8859-1", "iso88590"), ("a b c", "ab c")];
        let less =
            [("a b", "ac"), ("a-b", "ac"), ("a_b", "aa"), ("a/b", "a.b"), ("a10", "a2"), ("résumé", "resumf"), ("a b", "a-b"), ("-a", "b")];
        for (a, b) in greater {
            assert_eq!((collate(a, b), collate(b, a)), (Ordering::Greater, Ordering::Less), "{a} {b}");
        }
        for (a, b) in less {
            assert_eq!(collate(a, b), Ordering::Less, "{a} {b}");
        }
        assert_eq!(collate("a", "a"), Ordering::Equal);
    }

    #[gpui::test]
    fn columns_clicked_before(cx: &mut gpui::TestAppContext) {
        let rows = [["b", "1"], ["a", "2"], ["c", "1"]];
        let mut sorting =
            Sorting::new(|_| true, move |column, row, other, _| rows[row][column].cmp(rows[other][column])).by(0, false).most_keys(3);
        let mut order = |column: Option<usize>| {
            column.map(|column| sorting.toggle(column));
            cx.update(|cx| sorting.sort(3, None, cx));
            (sorting.rows.iter().map(|&row| rows[row][0]).collect::<String>(), sorting.key())
        };
        let by = |column, descending| Some(SortKey { column, descending });
        assert_eq!(order(None), ("abc".to_owned(), by(0, false)));
        // The first column still sorts the rows that are the same in the second.
        assert_eq!(order(Some(1)), ("bca".to_owned(), by(1, false)));
        assert_eq!(order(Some(1)), ("abc".to_owned(), by(1, true)));
        // It starts in ascending order again.
        assert_eq!(order(Some(0)), ("abc".to_owned(), by(0, false)));
    }

    #[gpui::test]
    fn sorts_as_the_reference(cx: &mut gpui::TestAppContext) {
        let authors = ["me", "me", "someone else", "me", "me"];
        let subjects = ["Show", "Give", "Keep", "Fix", "First"];
        let compare = move |column: usize, row: usize, other: usize, _: &App| {
            let of = |row: usize| if column == 0 { subjects[row] } else { authors[row] };
            of(row).cmp(of(other))
        };
        let mut sorting = Sorting::new(|column| column < 2, compare);
        let mut order = |column: Option<usize>| {
            let toggled = column.is_none_or(|column| sorting.toggle(column));
            cx.update(|cx| sorting.sort(5, None, cx));
            (toggled, sorting.rows.clone())
        };
        assert_eq!(order(None), (true, vec![0, 1, 2, 3, 4]));
        assert_eq!(order(Some(0)), (true, vec![4, 3, 1, 2, 0]));
        assert_eq!(order(Some(0)), (true, vec![0, 2, 1, 3, 4]));
        // Equal rows stay as they are in the model, both ways.
        assert_eq!(order(Some(1)), (true, vec![0, 1, 3, 4, 2]));
        assert_eq!(order(Some(1)), (true, vec![2, 0, 1, 3, 4]));
        assert_eq!(order(Some(2)), (false, vec![2, 0, 1, 3, 4]));
        assert_eq!((sorting.row_at(0), sorting.place_of(0), sorting.row_at(5)), (Some(2), Some(1), None));
        assert_eq!(sorting.key(), Some(SortKey { column: 1, descending: true }));
    }
}
