// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/diff/util/Range.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/DiffIterable.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/FairDiffIterable.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/ChangeDiffIterableBase.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/DiffChangeDiffIterable.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/RangesDiffIterable.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/InvertedDiffIterableWrapper.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/SubiterableDiffIterable.kt
// - platform/util/diff/src/com/intellij/diff/comparison/iterables/DiffIterableUtil.kt
// - platform/util/diff/src/com/intellij/diff/comparison/DiffTooBigException.kt

//! The differences between two sequences (`DiffIterable`): their changed ranges, in order, and
//! the unchanged ranges between them.

use std::hash::Hash;

use crate::lcs;

/// `DiffTooBigException`: the texts differ more than the comparison takes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffTooBig;

/// A pair of ranges, `[start1, end1)` of the first sequence and `[start2, end2)` of the second
/// (`com.intellij.diff.util.Range`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub start1: usize,
    pub end1: usize,
    pub start2: usize,
    pub end2: usize,
}

impl Range {
    pub fn new(start1: usize, end1: usize, start2: usize, end2: usize) -> Self {
        assert!(start1 <= end1 && start2 <= end2, "[{start1}, {end1}, {start2}, {end2}]");
        Self { start1, end1, start2, end2 }
    }

    pub fn is_empty(&self) -> bool {
        self.start1 == self.end1 && self.start2 == self.end2
    }
}

/// `DiffIterable`: the changed ranges, which don't overlap and aren't empty (but may touch), and
/// the unchanged ranges `ChangeDiffIterableBase.UnchangedIterator` walks between them. A
/// `FairDiffIterable`, which compares elements one by one, is one too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffIterable {
    pub length1: usize,
    pub length2: usize,
    changes: Vec<Range>,
    unchanged: Vec<Range>,
}

impl DiffIterable {
    /// `DiffIterableUtil.create(ranges, …)`: the iterable of these changes.
    pub fn create(changes: Vec<Range>, length1: usize, length2: usize) -> Self {
        let unchanged = unchanged_between(&changes, length1, length2);
        Self { length1, length2, changes, unchanged }
    }

    /// `DiffIterableUtil.createUnchanged`: the iterable whose unchanged ranges these are.
    pub fn create_unchanged(ranges: Vec<Range>, length1: usize, length2: usize) -> Self {
        Self::create(ranges, length1, length2).invert()
    }

    /// `DiffIterableUtil.invert` (`InvertedDiffIterableWrapper`): changed and unchanged swapped.
    pub fn invert(self) -> Self {
        Self { length1: self.length1, length2: self.length2, changes: self.unchanged, unchanged: self.changes }
    }

    pub fn changes(&self) -> &[Range] {
        &self.changes
    }

    pub fn unchanged(&self) -> &[Range] {
        &self.unchanged
    }

    /// `DiffIterableUtil.iterateAll`: the changed and unchanged ranges in order, each with whether
    /// it is unchanged; empty unchanged ranges left out.
    pub fn iterate_all(&self) -> Vec<(Range, bool)> {
        let mut result = Vec::new();
        let peek = |start1: usize, start2: usize, next: Option<&Range>| {
            let range = match next {
                Some(change) => Range::new(start1, change.start1, start2, change.start2),
                None => Range::new(start1, self.length1, start2, self.length2),
            };
            (!range.is_empty()).then_some(range)
        };
        let mut next_unchanged = peek(0, 0, self.changes.first());
        let mut index = 0;
        loop {
            if let Some(range) = next_unchanged.take() {
                result.push((range, true));
                continue;
            }
            let Some(&range) = self.changes.get(index) else { break };
            index += 1;
            result.push((range, false));
            next_unchanged = peek(range.end1, range.end2, self.changes.get(index));
        }
        result
    }

    /// `SubiterableDiffIterable`: the changes within `[start1, end1)` and `[start2, end2)`,
    /// relative to them, starting the search at `changes[first_index]`.
    pub fn subiterable(changes: &[Range], start1: usize, end1: usize, start2: usize, end2: usize, first_index: usize) -> Self {
        let mut result = Vec::new();
        for range in &changes[first_index.min(changes.len())..] {
            if range.end1 < start1 || range.end2 < start2 {
                continue;
            }
            if range.start1 > end1 || range.start2 > end2 {
                break;
            }
            let new = Range::new(
                start1.max(range.start1) - start1,
                end1.min(range.end1) - start1,
                start2.max(range.start2) - start2,
                end2.min(range.end2) - start2,
            );
            if new.is_empty() {
                continue;
            }
            result.push(new);
        }
        Self::create(result, end1 - start1, end2 - start2)
    }
}

/// `ChangeDiffIterableBase.UnchangedIterator`: the ranges between the changes, a change at the
/// very start skipped; touching changes leave an empty range between them.
fn unchanged_between(changes: &[Range], length1: usize, length2: usize) -> Vec<Range> {
    let mut result = Vec::new();
    let (mut last1, mut last2) = (0, 0);
    let mut iter = changes.iter().peekable();
    if let Some(first) = iter.peek()
        && first.start1 == 0
        && first.start2 == 0
    {
        last1 = first.end1;
        last2 = first.end2;
        iter.next();
    }
    for change in iter {
        assert!(change.start1 >= last1 || change.start2 >= last2);
        result.push(Range::new(last1, change.start1, last2, change.start2));
        last1 = change.end1;
        last2 = change.end2;
    }
    if last1 != length1 || last2 != length2 {
        result.push(Range::new(last1, length1, last2, length2));
    }
    result
}

/// `DiffIterableUtil.diff(Array<T>, Array<T>)`: the elements compared by equality.
pub fn diff<'a, T: Eq + Hash>(data1: &'a [T], data2: &'a [T]) -> Result<DiffIterable, DiffTooBig> {
    let changes = lcs::build_changes(data1, data2).map_err(|_| DiffTooBig)?;
    Ok(from_changes(&changes, data1.len(), data2.len()))
}

/// `DiffIterableUtil.diff(IntArray, IntArray)`.
pub fn diff_ints(data1: &[i32], data2: &[i32]) -> Result<DiffIterable, DiffTooBig> {
    let changes = lcs::build_changes_ints(data1, data2).map_err(|_| DiffTooBig)?;
    Ok(from_changes(&changes, data1.len(), data2.len()))
}

/// `DiffChangeDiffIterable`.
fn from_changes(changes: &[lcs::Change], length1: usize, length2: usize) -> DiffIterable {
    let ranges = changes
        .iter()
        .map(|change| Range::new(change.line0, change.line0 + change.deleted, change.line1, change.line1 + change.inserted))
        .collect();
    DiffIterable::create(ranges, length1, length2)
}

/// `DiffIterableUtil.ChangeBuilder`: changes from the gaps between ranges marked equal, in order.
pub(crate) struct ChangeBuilder {
    pub length1: usize,
    pub length2: usize,
    pub index1: usize,
    pub index2: usize,
    changes: Vec<Range>,
}

impl ChangeBuilder {
    pub fn new(length1: usize, length2: usize) -> Self {
        Self { length1, length2, index1: 0, index2: 0, changes: Vec::new() }
    }

    pub fn mark_equal_one(&mut self, index1: usize, index2: usize) {
        self.mark_equal(index1, index2, index1 + 1, index2 + 1);
    }

    pub fn mark_equal_count(&mut self, index1: usize, index2: usize, count: usize) {
        self.mark_equal(index1, index2, index1 + count, index2 + count);
    }

    pub fn mark_equal(&mut self, index1: usize, index2: usize, end1: usize, end2: usize) {
        self.mark_equal_with(index1, index2, end1, end2, &mut |_, change| Some(change));
    }

    /// `markEqual` with the gap passed through `add`, as `ExpandChangeBuilder` narrows it.
    pub fn mark_equal_with(
        &mut self,
        index1: usize,
        index2: usize,
        end1: usize,
        end2: usize,
        add: &mut dyn FnMut(&Self, Range) -> Option<Range>,
    ) {
        if index1 == end1 && index2 == end2 {
            return;
        }
        assert!(self.index1 <= index1 && self.index2 <= index2 && index1 <= end1 && index2 <= end2);
        if self.index1 != index1 || self.index2 != index2 {
            let change = Range::new(self.index1, index1, self.index2, index2);
            if let Some(change) = add(self, change) {
                self.changes.push(change);
            }
        }
        self.index1 = end1;
        self.index2 = end2;
    }

    /// `finish`.
    pub fn finish(self) -> DiffIterable {
        self.finish_with(&mut |_, change| Some(change))
    }

    pub fn finish_with(mut self, add: &mut dyn FnMut(&Self, Range) -> Option<Range>) -> DiffIterable {
        assert!(self.index1 <= self.length1 && self.index2 <= self.length2);
        if self.length1 != self.index1 || self.length2 != self.index2 {
            let change = Range::new(self.index1, self.length1, self.index2, self.length2);
            if let Some(change) = add(&self, change) {
                self.changes.push(change);
            }
            self.index1 = self.length1;
            self.index2 = self.length2;
        }
        DiffIterable::create(self.changes, self.length1, self.length2)
    }
}

/// `DiffIterableUtil.ExpandChangeBuilder`: each change narrowed to its unequal middle
/// (`TrimUtil.expand`), and dropped when nothing is left.
pub(crate) struct ExpandChangeBuilder<'a, T> {
    objects1: &'a [T],
    objects2: &'a [T],
    builder: ChangeBuilder,
}

impl<'a, T: PartialEq> ExpandChangeBuilder<'a, T> {
    pub fn new(objects1: &'a [T], objects2: &'a [T]) -> Self {
        Self { objects1, objects2, builder: ChangeBuilder::new(objects1.len(), objects2.len()) }
    }

    pub fn index1(&self) -> usize {
        self.builder.index1
    }

    pub fn index2(&self) -> usize {
        self.builder.index2
    }

    pub fn mark_equal_one(&mut self, index1: usize, index2: usize) {
        let (o1, o2) = (self.objects1, self.objects2);
        self.builder.mark_equal_with(index1, index2, index1 + 1, index2 + 1, &mut |_, change| expand_change(o1, o2, change));
    }

    pub fn finish(self) -> DiffIterable {
        let (o1, o2) = (self.objects1, self.objects2);
        self.builder.finish_with(&mut |_, change| expand_change(o1, o2, change))
    }
}

fn expand_change<T: PartialEq>(objects1: &[T], objects2: &[T], change: Range) -> Option<Range> {
    let range = crate::trim::expand_by(change.start1, change.start2, change.end1, change.end2, |i1, i2| objects1[i1] == objects2[i2]);
    (!range.is_empty()).then_some(range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_the_unchanged_ranges_between_changes() {
        let iterable = DiffIterable::create(vec![Range::new(0, 1, 0, 0), Range::new(3, 3, 2, 4)], 5, 6);
        assert_eq!(iterable.unchanged(), &[Range::new(1, 3, 0, 2), Range::new(3, 5, 4, 6)]);
        let all: Vec<bool> = iterable.iterate_all().into_iter().map(|(_, equal)| equal).collect();
        assert_eq!(all, vec![false, true, false, true]);
    }

    #[test]
    fn diffs_words() {
        let iterable = diff(&["a", "b", "c"], &["a", "c", "d"]).unwrap();
        assert_eq!(iterable.changes(), &[Range::new(1, 2, 1, 1), Range::new(3, 3, 2, 3)]);
    }
}
