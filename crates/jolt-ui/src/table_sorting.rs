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

/// The column the rows are sorted by (`RowSorter.SortKey`), one at a time (`setMaxSortKeys(1)`).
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
    key: Option<SortKey>,
    /// The rows from the top, and the place of each row.
    rows: Vec<usize>,
    places: Vec<usize>,
}

impl Sorting {
    /// Sorts by the columns `sorts` tells, `compare` comparing by a column the two rows after it.
    pub fn new(sorts: impl Fn(usize) -> bool + 'static, compare: impl Fn(usize, usize, usize, &App) -> Ordering + 'static) -> Self {
        Self { compare: Rc::new(compare), sorts: Rc::new(sorts), key: None, rows: Vec::new(), places: Vec::new() }
    }

    /// Sorted from the start (`SortableColumnModel.getDefaultSortKey`), if the column sorts.
    pub fn by(mut self, column: usize, descending: bool) -> Self {
        self.key = Some(SortKey { column, descending }).filter(|_| (self.sorts)(column));
        self
    }

    pub fn key(&self) -> Option<SortKey> {
        self.key
    }

    /// `DefaultRowSorter.toggleSortOrder`: up by another column, the other way by the same one. Whether the column sorts.
    pub(crate) fn toggle(&mut self, column: usize) -> bool {
        if !(self.sorts)(column) {
            return false;
        }
        let descending = self.key.is_some_and(|key| key.column == column && !key.descending);
        self.key = Some(SortKey { column, descending });
        true
    }

    /// Puts `count` rows in order.
    pub(crate) fn sort(&mut self, count: usize, cx: &App) {
        self.rows = (0..count).collect();
        if let Some(SortKey { column, descending }) = self.key {
            self.rows.sort_by(|&row, &other| {
                let order = (self.compare)(column, row, other, cx);
                if descending { order.reverse() } else { order }
            });
        }
        self.places = vec![0; count];
        for (place, &row) in self.rows.iter().enumerate() {
            self.places[row] = place;
        }
    }

    /// `convertRowIndexToModel`.
    pub(crate) fn row_at(&self, place: usize) -> Option<usize> {
        self.rows.get(place).copied()
    }

    /// `convertRowIndexToView`.
    pub(crate) fn place_of(&self, row: usize) -> Option<usize> {
        self.places.get(row).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            cx.update(|cx| sorting.sort(5, cx));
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
