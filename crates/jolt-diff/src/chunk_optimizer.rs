// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/util/diff/src/com/intellij/diff/comparison/ChunkOptimizer.kt.

//! `ChunkOptimizer`: touching changes merged or shifted, where an equal element can move from
//! one side of a change to the other, to fewer and better placed chunks.

use crate::iterable::{DiffIterable, Range};
use crate::trim::{expand_backward_by, expand_forward_by};

/// Which side the two changes touch on (`Side`): whether ranges' `end1 == start1` (left).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    pub fn select<T>(self, left: T, right: T) -> T {
        match self {
            Side::Left => left,
            Side::Right => right,
        }
    }
}

/// `ChunkOptimizer.build`, with the data's equality and the implementation's `getShift`: 0 to
/// leave the changes, more to shift them forward, less to shift them back.
pub(crate) fn optimize(
    length1: usize,
    length2: usize,
    iterable: &DiffIterable,
    equals: impl Fn(usize, usize) -> bool,
    get_shift: impl Fn(Side, usize, usize, Range, Range) -> isize,
) -> DiffIterable {
    let mut ranges: Vec<Range> = Vec::new();
    for &range in iterable.unchanged() {
        ranges.push(range);
        process_last_ranges(&mut ranges, &equals, &get_shift);
    }
    DiffIterable::create_unchanged(ranges, length1, length2)
}

fn process_last_ranges(
    ranges: &mut Vec<Range>,
    equals: &impl Fn(usize, usize) -> bool,
    get_shift: &impl Fn(Side, usize, usize, Range, Range) -> isize,
) {
    if ranges.len() < 2 {
        return; // nothing to do
    }
    let range1 = ranges[ranges.len() - 2];
    let range2 = ranges[ranges.len() - 1];
    if range1.end1 != range2.start1 && range1.end2 != range2.start2 {
        // if changes do not touch and we still can perform one of these optimisations, it means
        // that the given DiffIterable is not LCS (because we can build a smaller one)
        return;
    }
    let count1 = range1.end1 - range1.start1;
    let count2 = range2.end1 - range2.start1;

    let equal_forward = expand_forward_by(range1.end1, range1.end2, range1.end1 + count2, range1.end2 + count2, equals);
    let equal_backward = expand_backward_by(range2.start1 - count1, range2.start2 - count1, range2.start1, range2.start2, equals);

    // nothing to do
    if equal_forward == 0 && equal_backward == 0 {
        return;
    }

    // merge chunks left [A]B[B] -> [AB]B
    if equal_forward == count2 {
        ranges.truncate(ranges.len() - 2);
        ranges.push(Range::new(range1.start1, range1.end1 + count2, range1.start2, range1.end2 + count2));
        process_last_ranges(ranges, equals, get_shift);
        return;
    }

    // merge chunks right [A]A[B] -> A[AB]
    if equal_backward == count1 {
        ranges.truncate(ranges.len() - 2);
        ranges.push(Range::new(range2.start1 - count1, range2.end1, range2.start2 - count1, range2.end2));
        process_last_ranges(ranges, equals, get_shift);
        return;
    }

    let touch_side = if range1.end1 == range2.start1 { Side::Left } else { Side::Right };
    let shift = get_shift(touch_side, equal_forward, equal_backward, range1, range2);
    if shift != 0 {
        ranges.truncate(ranges.len() - 2);
        let shift_to = |value: usize| (value as isize + shift) as usize;
        ranges.push(Range::new(range1.start1, shift_to(range1.end1), range1.start2, shift_to(range1.end2)));
        ranges.push(Range::new(shift_to(range2.start1), range2.end1, shift_to(range2.start2), range2.end2));
    }
}
