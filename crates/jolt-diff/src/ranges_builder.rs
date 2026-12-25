// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/diff-impl/src/com/intellij/openapi/vcs/ex/RangesBuilder.kt.

//! The changed line ranges of a document against its VCS base (`RangesBuilder`), as the gutter's
//! change markers show them.

use crate::by_line;
use crate::iterable::{DiffIterable, ExpandChangeBuilder, Range};
use crate::manager::LineOffsets;
use crate::trim::{ComparisonPolicy, expand_by, is_equals};

/// Lines of unchanged context compared around the changed part of the texts.
const CONTEXT_LINES: usize = 5;

/// `createRanges(current, vcs)`: the changed ranges, `start1..end1` the base's lines and
/// `start2..end2` the document's.
pub fn create_ranges(current: &[u16], vcs: &[u16]) -> Vec<Range> {
    let (vcs_offsets, current_offsets) = (LineOffsets::new(vcs), LineOffsets::new(current));
    compare_texts(vcs, current, &vcs_offsets, &current_offsets).changes().to_vec()
}

/// `createInnerRanges(lineRange, text1, text2, …)` for each of the `changes` between the texts: its parts, those that are equal
/// but for white space among them, with lines counted from its first; none for lines only added or only removed.
pub fn create_inner_ranges(current: &[u16], vcs: &[u16], changes: &[Range]) -> Vec<Option<Vec<(Range, bool)>>> {
    let (vcs_offsets, current_offsets) = (LineOffsets::new(vcs), LineOffsets::new(current));
    let parts = changes.iter().map(|change| {
        let has_both = change.start1 != change.end1 && change.start2 != change.end2;
        has_both.then(|| {
            let lines1 = lines(vcs, &vcs_offsets, change.start1..change.end1);
            let lines2 = lines(current, &current_offsets, change.start2..change.end2);
            safe_compare_lines(&lines1, &lines2, ComparisonPolicy::IgnoreWhitespaces).iterate_all()
        })
    });
    parts.collect()
}

/// `DiffRangeUtil.getLines`.
fn lines(text: &[u16], offsets: &LineOffsets, range: std::ops::Range<usize>) -> Vec<Vec<u16>> {
    range.map(|line| text[offsets.line_start(line)..offsets.line_end(line)].to_vec()).collect()
}

/// `compareLines(text1, text2, lineOffsets1, lineOffsets2)`: the texts' equal ends left out, but
/// for a few lines of context, and the rest compared by lines.
fn compare_texts(text1: &[u16], text2: &[u16], offsets1: &LineOffsets, offsets2: &LineOffsets) -> DiffIterable {
    let range = expand_by(0, 0, text1.len(), text2.len(), |i1, i2| text1[i1] == text2[i2]);
    let (count1, count2) = (offsets1.line_count(), offsets2.line_count());
    if range.is_empty() {
        return DiffIterable::create(Vec::new(), count1, count2);
    }
    let start = offsets1.line_number(range.start1).saturating_sub(CONTEXT_LINES);
    let tail = (count1 as isize - offsets1.line_number(range.end1) as isize - 1 - CONTEXT_LINES as isize).max(0) as usize;
    let lines1 = lines(text1, offsets1, start..count1 - tail);
    let lines2 = lines(text2, offsets2, start..count2 - tail);
    let iterable = compare_line_lists(&lines1, &lines2);
    // `DiffIterableUtil.expandedIterable`: shifted back into the whole texts.
    let changes =
        iterable.changes().iter().map(|c| Range::new(c.start1 + start, c.end1 + start, c.start2 + start, c.end2 + start)).collect();
    DiffIterable::create(changes, count1, count2)
}

/// `compareLines(lines1, lines2)`: compared ignoring whitespace, then lines matched there but
/// unequal left changed (`processLines`), so whitespace-only changes stay one change.
fn compare_line_lists(lines1: &[Vec<u16>], lines2: &[Vec<u16>]) -> DiffIterable {
    let iw = safe_compare_lines(lines1, lines2, ComparisonPolicy::IgnoreWhitespaces);
    let mut builder = ExpandChangeBuilder::new(lines1, lines2);
    for range in iw.unchanged() {
        for i in 0..range.end1 - range.start1 {
            let (index1, index2) = (range.start1 + i, range.start2 + i);
            if lines1[index1] == lines2[index2] {
                builder.mark_equal_one(index1, index2);
            }
        }
    }
    builder.finish()
}

/// `safeCompareLines`: by lines, or, when that is too big, the one change between the equal
/// ends (`fastCompareLines`).
fn safe_compare_lines(lines1: &[Vec<u16>], lines2: &[Vec<u16>], policy: ComparisonPolicy) -> DiffIterable {
    let refs1: Vec<&[u16]> = lines1.iter().map(Vec::as_slice).collect();
    let refs2: Vec<&[u16]> = lines2.iter().map(Vec::as_slice).collect();
    by_line::compare(&refs1, &refs2, policy).unwrap_or_else(|_| {
        let range = expand_by(0, 0, lines1.len(), lines2.len(), |i1, i2| is_equals(&lines1[i1], &lines2[i2], policy));
        let ranges = if range.is_empty() { Vec::new() } else { vec![range] };
        DiffIterable::create(ranges, lines1.len(), lines2.len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(vcs: &str, current: &str) -> Vec<Range> {
        create_ranges(&current.encode_utf16().collect::<Vec<_>>(), &vcs.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn builds_the_changed_ranges() {
        let base = "a\nb\nc\nd\n";
        assert!(ranges(base, base).is_empty());
        assert_eq!(ranges(base, "a\nb\nx\nc\nd\n"), vec![Range::new(2, 2, 2, 3)]);
        assert_eq!(ranges(base, "a\nd\n"), vec![Range::new(1, 3, 1, 1)]);
        assert_eq!(ranges(base, "a\nB\nc\nd\n"), vec![Range::new(1, 2, 1, 2)]);
        // "X\n\nY\nZ" vs " X\n Y\n\n Z": one change, not two around a matched empty line.
        assert_eq!(ranges("X\n\nY\nZ", " X\n Y\n\n Z"), vec![Range::new(0, 4, 0, 4)]);
    }
}
