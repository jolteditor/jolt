// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/Range.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/RangesBuilder.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerBlockOperations.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/DocumentTracker.kt (RangeChangeHandler's shift)
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/VisibleRangeMerger.java
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerDrawUtil.java
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerColorScheme.kt

//! The lines a document changed against its VCS base (`LineStatusTracker`'s ranges), and how
//! the gutter marks them in the New UI: rounded bars beside the folding outline.

use std::ops::Range;

/// A changed range (`Range`): the document's lines `line1..line2` replace the base's
/// `vcs_line1..vcs_line2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineStatusRange {
    pub line1: usize,
    pub line2: usize,
    pub vcs_line1: usize,
    pub vcs_line2: usize,
}

/// `Range.getType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeType {
    Inserted,
    Deleted,
    Modified,
}

impl LineStatusRange {
    pub fn kind(&self) -> RangeType {
        if self.vcs_line1 == self.vcs_line2 {
            RangeType::Inserted
        } else if self.line1 == self.line2 {
            RangeType::Deleted
        } else {
            RangeType::Modified
        }
    }

    /// `LineStatusMarkerColorScheme.getErrorStripeColor`'s attributes.
    pub fn stripe_key(&self) -> &'static str {
        match self.kind() {
            RangeType::Inserted => "DIFF_INSERTED",
            RangeType::Deleted => "DIFF_DELETED",
            RangeType::Modified => "DIFF_MODIFIED",
        }
    }
}

impl RangeType {
    /// `LineStatusMarkerColorScheme.getColor`'s scheme key.
    pub fn color_key(self) -> &'static str {
        match self {
            RangeType::Inserted => "ADDED_LINES_COLOR",
            RangeType::Deleted => "DELETED_LINES_COLOR",
            RangeType::Modified => "MODIFIED_LINES_COLOR",
        }
    }
}

/// The rows a line shows in (`EditorUtil.logicalLineToYRange`): all of them, and those no other line shows in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineRows {
    pub all: Range<usize>,
    pub own: Option<Range<usize>>,
}

/// Rows to be marked in one color (`ChangedLines`); none, at the top of `rows.start`, for deleted lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedRows {
    pub rows: Range<usize>,
    pub kind: RangeType,
}

/// Changes that touch each other (`ChangesBlock`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangesBlock {
    pub changes: Vec<ChangedRows>,
    pub ranges: Vec<LineStatusRange>,
}

impl ChangesBlock {
    /// `LineStatusMarkerDrawUtil.isBlockUnderY`: whether `y` is in the block, each row being `line_height` tall. A third of a line around deleted lines' place counts (`getTriangleAimGap`).
    pub fn is_under(&self, y: f32, line_height: f32) -> bool {
        let (Some(first), Some(last)) = (self.changes.first(), self.changes.last()) else { return false };
        let gap = |change: &ChangedRows| if change.rows.is_empty() { (line_height as i32 / 3) as f32 } else { 0. };
        first.rows.start as f32 * line_height - gap(first) <= y && last.rows.end as f32 * line_height + gap(last) > y
    }

    /// `VisibleRangeMerger.appendChange`, for one that touches the last.
    fn append(&mut self, range: LineStatusRange, new: ChangedRows) {
        if self.ranges.last() != Some(&range) {
            self.ranges.push(range);
        }
        let Some(last) = self.changes.pop() else { return self.changes.push(new) };
        let merged = if last.kind == new.kind { last.kind } else { RangeType::Modified };
        if last.rows.is_empty() && new.rows.is_empty() {
            self.changes.push(ChangedRows { kind: merged, ..last });
        } else if last.kind == new.kind {
            let rows = last.rows.start.min(new.rows.start)..last.rows.end.max(new.rows.end);
            self.changes.push(ChangedRows { rows, kind: merged });
        } else {
            let both = last.rows.start.max(new.rows.start)..last.rows.end.min(new.rows.end);
            if last.rows.start != both.start {
                self.changes.push(ChangedRows { rows: last.rows.start..both.start, kind: last.kind });
            }
            if both.start != both.end {
                self.changes.push(ChangedRows { rows: both.clone(), kind: merged });
            }
            if new.rows.end != both.end {
                self.changes.push(ChangedRows { rows: both.end..new.rows.end, kind: new.kind });
            }
        }
    }
}

/// `VisibleRangeMerger`: the changes among the `visible` lines, first and last, in blocks of those that touch. A row that
/// several lines show in, as some are folded, is a modified one.
pub fn visible_blocks(ranges: &[LineStatusRange], visible: (usize, usize), rows: impl Fn(usize) -> LineRows) -> Vec<ChangesBlock> {
    let mut blocks: Vec<ChangesBlock> = Vec::new();
    let shown = ranges.iter().skip_while(|range| range.line2 < visible.0).take_while(|range| range.line1 <= visible.1 + 1);
    for &range in shown {
        let mut append = |rows: Range<usize>, kind| {
            match blocks.last() {
                Some(block) if block.changes.last().is_some_and(|last| last.rows.end >= rows.start) => {}
                _ => blocks.push(ChangesBlock::default()),
            }
            blocks.last_mut().expect("just added").append(range, ChangedRows { rows, kind });
        };
        let first = rows(range.line1);
        let mut start = first.all.start;
        let mut shared_start = first.own.map_or(first.all.end, |own| own.start) - start;
        if range.line1 == range.line2 {
            match shared_start {
                0 => append(start..start, range.kind()),
                rows => append(start..start + rows, RangeType::Modified),
            }
            continue;
        }
        let last = rows(range.line2 - 1);
        let end = last.all.end;
        let shared_end = end - last.own.map_or(last.all.start, |own| own.end);
        if range.kind() == RangeType::Modified {
            append(start..end, range.kind());
            continue;
        }
        if shared_start != 0 && end - start > shared_start {
            append(start..start + shared_start, RangeType::Modified);
            start += shared_start;
            shared_start = 0;
        }
        if shared_end != 0 && end - start > shared_end {
            append(start..end - shared_end, range.kind());
            append(end - shared_end..end, RangeType::Modified);
        } else {
            let shared = shared_start != 0 || shared_end != 0;
            append(start..end, if shared { RangeType::Modified } else { range.kind() });
        }
    }
    blocks
}

/// `DiffUtil.isSelectedByLine`.
fn is_selected_by_line(range: &LineStatusRange, line: usize) -> bool {
    range.line1 == range.line2 && line == range.line1 || (range.line1..range.line2).contains(&line)
}

/// The first change after `line` (`LineStatusTrackerBlockOperations.getNextRange`).
pub fn next_range(ranges: &[LineStatusRange], line: usize) -> Option<LineStatusRange> {
    ranges.iter().find(|range| line < range.line2 && !is_selected_by_line(range, line)).copied()
}

/// The last change before `line` (`getPrevRange`).
pub fn previous_range(ranges: &[LineStatusRange], line: usize) -> Option<LineStatusRange> {
    ranges.iter().rev().find(|range| line > range.line1 && !is_selected_by_line(range, line)).copied()
}

/// The change at `line` (`getRangeForLine`).
pub fn range_at(ranges: &[LineStatusRange], line: usize) -> Option<LineStatusRange> {
    ranges.iter().find(|range| is_selected_by_line(range, line)).copied()
}

/// The ranges once the text from line `first` to line `last` has been replaced by one with `inserted` line breaks, until the
/// document is compared again: those after it move (`DocumentTracker.LineTracker.rangeChanged`), and what it replaced is gone.
pub fn follow_edit(ranges: &[LineStatusRange], first: usize, last: usize, inserted: usize) -> Vec<LineStatusRange> {
    let moved = |line: usize| match line {
        line if line <= first => line,
        line if line > last => line - (last - first) + inserted,
        line => line.min(first + inserted + 1),
    };
    let ranges = ranges.iter().map(|range| LineStatusRange { line1: moved(range.line1), line2: moved(range.line2), ..*range });
    ranges.filter(|range| range.line1 != range.line2 || range.vcs_line1 != range.vcs_line2).collect()
}

/// `RangesBuilder.createRanges`: the changed line ranges between the base and the document's
/// text, line separators normalized as a document's are (`jolt_diff::line_status_ranges`).
pub fn compute(base: &str, current: &str) -> Vec<LineStatusRange> {
    let normalize = |text: &str| -> Vec<u16> { text.replace("\r\n", "\n").replace('\r', "\n").encode_utf16().collect() };
    jolt_diff::line_status_ranges(&normalize(current), &normalize(base))
        .into_iter()
        .map(|range| LineStatusRange { line1: range.start2, line2: range.end2, vcs_line1: range.start1, vcs_line2: range.end1 })
        .collect()
}

/// `Registry gutter.vcs.changes.width`'s default, the `Gutter.VcsChanges.width` theme key's.
pub const MARKER_WIDTH: i32 = 4;
/// `getGutterArea`: past the extra right free painters area's start, 1 pixel left for brace
/// highlighters and 2 more for markers narrower than 5 (IDEA-286352).
pub const MARKER_OFFSET: f32 = 1. + 2.;
/// `getTriangleHeight` in the New UI: a deletion's marker reaches this far either side of its line.
pub const DELETED_MARKER_HALF_HEIGHT: f32 = 5.;
/// `LineStatusMarkerDrawUtil.getHoveredMarkerExtraWidth`: a hovered marker's extra width, to the
/// left.
pub const HOVERED_MARKER_EXTRA_WIDTH: f32 = 3.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touching_changes_are_one_block() {
        use RangeType::*;
        let range = |line1, line2, vcs_line1, vcs_line2| LineStatusRange { line1, line2, vcs_line1, vcs_line2 };
        let blocks = |ranges: &[LineStatusRange], rows: &dyn Fn(usize) -> LineRows| -> Vec<Vec<(Range<usize>, RangeType)>> {
            let blocks = visible_blocks(ranges, (0, 100), rows).into_iter();
            blocks.map(|block| block.changes.into_iter().map(|change| (change.rows, change.kind)).collect()).collect()
        };
        let plain = |line: usize| LineRows { all: line..line + 1, own: Some(line..line + 1) };
        let (inserted, modified, deleted) = (range(1, 3, 1, 1), range(3, 4, 1, 3), range(6, 6, 5, 7));
        assert_eq!(blocks(&[inserted, modified, deleted], &plain), [vec![(1..3, Inserted), (3..4, Modified)], vec![(6..6, Deleted)]]);
        // Lines 2 to 4 are folded into row 2, whose start is line 2's and whose end is line 4's.
        let folded = |line: usize| match line {
            0..=1 => plain(line),
            2..=4 => LineRows { all: 2..3, own: None },
            _ => plain(line - 2),
        };
        assert_eq!(blocks(&[range(1, 3, 1, 1)], &folded), [vec![(1..2, Inserted), (2..3, Modified)]]);
        assert_eq!(blocks(&[range(4, 6, 4, 4)], &folded), [vec![(2..3, Modified), (3..4, Inserted)]]);
        assert_eq!(blocks(&[range(3, 3, 3, 4)], &folded), [vec![(2..3, Modified)]]);
        assert_eq!(blocks(&[range(5, 5, 5, 6)], &folded), [vec![(3..3, Deleted)]]);
    }

    #[test]
    fn a_block_is_under_the_pointer_near_deleted_lines() {
        let deleted = ChangedRows { rows: 2..2, kind: RangeType::Deleted };
        let block = ChangesBlock { changes: vec![deleted], ranges: Vec::new() };
        let under = |y| block.is_under(y, 22.);
        assert_eq!([36., 37., 50., 51.].map(under), [false, true, true, false]);
    }

    #[test]
    fn ranges_follow_an_edit() {
        let range = |line1, line2, vcs_line1, vcs_line2| LineStatusRange { line1, line2, vcs_line1, vcs_line2 };
        // The last line, which had been inserted, is taken back: lines 1 and 2 become one.
        assert_eq!(follow_edit(&[range(2, 3, 2, 2)], 1, 2, 0), []);
        // Two line breaks typed before a change, and after it.
        assert_eq!(follow_edit(&[range(4, 6, 4, 5)], 1, 1, 2), [range(6, 8, 4, 5)]);
        assert_eq!(follow_edit(&[range(4, 6, 4, 5)], 8, 8, 2), [range(4, 6, 4, 5)]);
        // Lines 3 to 7 are replaced by one line: what was changed among them ends with it.
        assert_eq!(follow_edit(&[range(2, 5, 2, 3), range(7, 9, 5, 5)], 3, 7, 0), [range(2, 4, 2, 3), range(4, 5, 5, 5)]);
    }

    #[test]
    fn ranges_follow_the_line_changes() {
        let base = "a\nb\nc\nd\n";
        assert_eq!(compute(base, base), vec![]);
        let inserted = compute(base, "a\nb\nx\nc\nd\n");
        assert_eq!(inserted, vec![LineStatusRange { line1: 2, line2: 3, vcs_line1: 2, vcs_line2: 2 }]);
        assert_eq!(inserted[0].kind(), RangeType::Inserted);
        let deleted = compute(base, "a\nd\n");
        assert_eq!(deleted, vec![LineStatusRange { line1: 1, line2: 1, vcs_line1: 1, vcs_line2: 3 }]);
        assert_eq!(deleted[0].kind(), RangeType::Deleted);
        let modified = compute(base, "a\nB\nc\nd\n");
        assert_eq!(modified[0].kind(), RangeType::Modified);
        assert_eq!(compute("a\r\nb\r\n", "a\nb\n"), vec![]);
    }
}
