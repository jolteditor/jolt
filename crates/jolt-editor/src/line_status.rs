// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/Range.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/RangesBuilder.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/LineStatusTrackerBlockOperations.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/DocumentTracker.kt (RangeChangeHandler's shift)
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/VisibleRangeMerger.java
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerDrawUtil.java
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerColorScheme.kt
// - platform/util/diff/src/com/intellij/util/diff/Diff.kt (translateLine)

//! The lines a document changed against its VCS base (`LineStatusTracker`'s ranges), and how
//! the gutter marks them in the New UI: rounded bars beside the folding outline.

pub(crate) mod painting;
mod staged;

use std::ops::Range;
use std::sync::Arc;

pub use staged::{StagedChanges, StagedLines};

/// A changed range (`Range`): the document's lines `line1..line2` replace the base's
/// `vcs_line1..vcs_line2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineStatusRange {
    pub line1: usize,
    pub line2: usize,
    pub vcs_line1: usize,
    pub vcs_line2: usize,
}

impl LineStatusRange {
    /// One more line at each end, where both texts, of so many lines, have one (`LineStatusMarkerPopupActions.expand`).
    pub fn expanded(self, line_count: usize, vcs_line_count: usize) -> Self {
        let before = usize::from(self.line1 != 0 && self.vcs_line1 != 0);
        let after = usize::from(self.line2 < line_count && self.vcs_line2 < vcs_line_count);
        Self {
            line1: self.line1 - before,
            line2: self.line2 + after,
            vcs_line1: self.vcs_line1 - before,
            vcs_line2: self.vcs_line2 + after,
        }
    }
}

/// `Range.getType`, `Range.InnerRange.getType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeType {
    Inserted,
    Deleted,
    Modified,
    /// Only the white space differs (an inner range's `EQUAL`).
    Equal,
}

/// A part of a modified range (`Range.InnerRange`), its lines counted from the range's first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InnerRange {
    pub line1: usize,
    pub line2: usize,
    pub kind: RangeType,
}

/// A changed range as the gutter marks it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkedRange {
    pub range: LineStatusRange,
    /// Its parts, when lines that differ in white space only are told from the others.
    pub inner: Option<Arc<[InnerRange]>>,
    /// Marked by an outline (`DefaultLineFlags.isIgnored`).
    pub is_ignored: bool,
    /// With git's staging area, what the index has there.
    pub staged: Option<StagedLines>,
}

impl From<LineStatusRange> for MarkedRange {
    fn from(range: LineStatusRange) -> Self {
        Self { range, inner: None, is_ignored: false, staged: None }
    }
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
            RangeType::Modified | RangeType::Equal => "DIFF_MODIFIED",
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
            RangeType::Equal => "WHITESPACES_MODIFIED_LINES_COLOR",
        }
    }

    /// `LineStatusMarkerColorScheme.getIgnoredBorderColor`'s scheme key.
    pub fn ignored_color_key(self) -> &'static str {
        match self {
            RangeType::Inserted => "IGNORED_ADDED_LINES_BORDER_COLOR",
            RangeType::Deleted => "IGNORED_DELETED_LINES_BORDER_COLOR",
            RangeType::Modified | RangeType::Equal => "IGNORED_MODIFIED_LINES_BORDER_COLOR",
        }
    }
}

/// The key of the outline around a block of changes (`LineStatusMarkerColorScheme.getBorderColor`), which most schemes leave out.
pub const BORDER_COLOR_KEY: &str = "BORDER_LINES_COLOR";

/// The rows a line shows in (`EditorUtil.logicalLineToYRange`): all of them, and those no other line shows in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineRows {
    pub all: Range<usize>,
    pub own: Option<Range<usize>>,
}

/// What the mark of rows shows besides their kind (`VisibleRangeMerger.FlagsProvider`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowFlags {
    /// `DefaultLineFlags`.
    Default { is_ignored: bool },
    /// `StageLineFlags`: whether something of the rows is staged, and whether something isn't. They are those of one of the ranges,
    /// or of several: in IntelliJ, two ranges' flags are never equal.
    Stage { range: Option<usize>, is_staged: bool, is_unstaged: bool },
}

impl RowFlags {
    fn of(marked: &MarkedRange, index: usize) -> Self {
        match marked.staged {
            Some(staged) => Self::Stage { range: Some(index), is_staged: staged.has_staged, is_unstaged: staged.has_unstaged },
            None => Self::Default { is_ignored: marked.is_ignored },
        }
    }

    /// `FlagsProvider.mergeFlags`.
    fn merged(self, other: Self) -> Self {
        match (self, other) {
            (Self::Default { is_ignored }, Self::Default { is_ignored: other }) => Self::Default { is_ignored: is_ignored && other },
            _ => {
                let ((staged, unstaged), (other_staged, other_unstaged)) = (self.staging(), other.staging());
                Self::Stage { range: None, is_staged: staged || other_staged, is_unstaged: unstaged || other_unstaged }
            }
        }
    }

    /// Whether something is staged, and whether something isn't.
    fn staging(self) -> (bool, bool) {
        match self {
            Self::Stage { is_staged, is_unstaged, .. } => (is_staged, is_unstaged),
            Self::Default { .. } => (false, true),
        }
    }
}

/// Rows to be marked in one color (`ChangedLines`); none, at the top of `rows.start`, for deleted lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedRows {
    pub rows: Range<usize>,
    pub kind: RangeType,
    pub flags: RowFlags,
}

/// Changes that touch each other (`ChangesBlock`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangesBlock {
    pub changes: Vec<ChangedRows>,
    pub ranges: Vec<LineStatusRange>,
}

impl ChangesBlock {
    /// From its first change to its last.
    fn rows(&self) -> Range<usize> {
        match (self.changes.first(), self.changes.last()) {
            (Some(first), Some(last)) => first.rows.start..last.rows.end,
            _ => 0..0,
        }
    }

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
        let kind = if last.kind == new.kind { last.kind } else { RangeType::Modified };
        let flags = last.flags.merged(new.flags);
        if last.rows.is_empty() && new.rows.is_empty() {
            self.changes.push(ChangedRows { kind, flags, ..last });
        } else if last.rows.is_empty() && new.kind == RangeType::Equal || new.rows.is_empty() && last.kind == RangeType::Equal {
            self.changes.extend([last, new]);
        } else if last.kind == new.kind && last.flags == new.flags {
            let rows = last.rows.start.min(new.rows.start)..last.rows.end.max(new.rows.end);
            self.changes.push(ChangedRows { rows, ..last });
        } else {
            let both = last.rows.start.max(new.rows.start)..last.rows.end.min(new.rows.end);
            if last.rows.start != both.start {
                self.changes.push(ChangedRows { rows: last.rows.start..both.start, ..last });
            }
            if both.start != both.end {
                self.changes.push(ChangedRows { rows: both.clone(), kind, flags });
            }
            if new.rows.end != both.end {
                self.changes.push(ChangedRows { rows: both.end..new.rows.end, ..new });
            }
        }
    }
}

/// `VisibleRangeMerger`: the changes among the `visible` lines, first and last, in blocks of those that touch. A row that
/// several lines show in, as some are folded, is a modified one.
pub fn visible_blocks(ranges: &[MarkedRange], visible: (usize, usize), rows: impl Fn(usize) -> LineRows) -> Vec<ChangesBlock> {
    let mut blocks: Vec<ChangesBlock> = Vec::new();
    let shown = ranges.iter().enumerate();
    let shown =
        shown.skip_while(|(_, marked)| marked.range.line2 < visible.0).take_while(|(_, marked)| marked.range.line1 <= visible.1 + 1);
    for (index, marked) in shown {
        let MarkedRange { range, inner, is_ignored, .. } = marked;
        let mut append = |rows: Range<usize>, kind| {
            match blocks.last() {
                Some(block) if block.changes.last().is_some_and(|last| last.rows.end >= rows.start) => {}
                _ => blocks.push(ChangesBlock::default()),
            }
            let new = ChangedRows { rows, kind, flags: RowFlags::of(marked, index) };
            blocks.last_mut().expect("just added").append(*range, new);
        };
        match inner.as_ref().filter(|_| !is_ignored) {
            Some(inner) => {
                for part in inner.iter() {
                    append_lines(range.line1 + part.line1..range.line1 + part.line2, part.kind, &rows, &mut append);
                }
            }
            None => append_lines(range.line1..range.line2, range.kind(), &rows, &mut append),
        }
    }
    blocks
}

/// `VisibleRangeMerger.processLine`.
fn append_lines(lines: Range<usize>, kind: RangeType, rows: &impl Fn(usize) -> LineRows, append: &mut impl FnMut(Range<usize>, RangeType)) {
    let first = rows(lines.start);
    let mut start = first.all.start;
    let mut shared_start = first.own.map_or(first.all.end, |own| own.start) - start;
    if lines.is_empty() {
        return match shared_start {
            0 => append(start..start, kind),
            rows => append(start..start + rows, RangeType::Modified),
        };
    }
    let last = rows(lines.end - 1);
    let end = last.all.end;
    let shared_end = end - last.own.map_or(last.all.start, |own| own.end);
    if matches!(kind, RangeType::Modified | RangeType::Equal) {
        return append(start..end, kind);
    }
    if shared_start != 0 && end - start > shared_start {
        append(start..start + shared_start, RangeType::Modified);
        start += shared_start;
        shared_start = 0;
    }
    if shared_end != 0 && end - start > shared_end {
        append(start..end - shared_end, kind);
        append(end - shared_end..end, RangeType::Modified);
    } else {
        let is_shared = shared_start != 0 || shared_end != 0;
        append(start..end, if is_shared { RangeType::Modified } else { kind });
    }
}

/// `DiffUtil.isSelectedByLine`.
pub(crate) fn is_selected_by_line(range: &LineStatusRange, line: usize) -> bool {
    range.line1 == range.line2 && line == range.line1 || (range.line1..range.line2).contains(&line)
}

/// The changes in the `selected` lines (`LineStatusTrackerBlockOperations.getRangesForLines`).
pub fn ranges_for_lines(ranges: &[LineStatusRange], selected: &[std::ops::Range<usize>]) -> Vec<LineStatusRange> {
    // `DiffUtil.isSelectedByLine` for a `BitSet`: deleted lines are in the one they were before.
    let is_selected =
        |range: &&LineStatusRange| selected.iter().any(|lines| lines.start < range.line2.max(range.line1 + 1) && range.line1 < lines.end);
    ranges.iter().filter(is_selected).copied().collect()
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
/// Those it is in lose their parts (`InnerRangesDocumentTrackerHandler.afterBulkRangeChange`).
pub fn follow_edit(ranges: &[MarkedRange], first: usize, last: usize, inserted: usize) -> Vec<MarkedRange> {
    let moved = |line: usize| match line {
        line if line <= first => line,
        line if line > last => line - (last - first) + inserted,
        line => line.min(first + inserted + 1),
    };
    let ranges = ranges.iter().map(|marked| {
        let old = marked.range;
        let is_touched = old.line1 <= last && first < old.line2;
        let range = LineStatusRange { line1: moved(old.line1), line2: moved(old.line2), ..old };
        MarkedRange { range, inner: marked.inner.clone().filter(|_| !is_touched), ..marked.clone() }
    });
    ranges.filter(|MarkedRange { range, .. }| range.line1 != range.line2 || range.vcs_line1 != range.vcs_line2).collect()
}

/// `RangesBuilder.createRanges`: the changed line ranges between the base and the document's
/// text, line separators normalized as a document's are (`jolt_diff::line_status_ranges`).
pub fn compute(base: &str, current: &str) -> Vec<LineStatusRange> {
    jolt_diff::line_status_ranges(&normalized(current), &normalized(base)).into_iter().map(of_change).collect()
}

/// Where a line of the base is in the document, or the change that it went in (`Diff.translateLine`).
pub fn translate_line(line: usize, changes: &[LineStatusRange]) -> Result<usize, LineStatusRange> {
    match changes.iter().rev().find(|change| change.vcs_line1 <= line) {
        Some(change) if line < change.vcs_line2 => Err(*change),
        Some(change) => Ok(change.line2 + line - change.vcs_line2),
        None => Ok(line),
    }
}

/// Where a line of one text is in another, whatever white space is around the lines; a changed one is where its change starts
/// (`Diff.translateLine` with `approximate`).
pub fn approximate_line(before: &str, after: &str, line: usize) -> usize {
    let trimmed = |text: &str| text.lines().map(|line| line.trim_matches(|char| char <= ' ')).collect::<Vec<_>>().join("\n");
    translate_line(line, &compute(&trimmed(before), &trimmed(after))).unwrap_or_else(|change| change.line1)
}

/// The ranges for the gutter, with the parts of the modified ones (`isDetectWhitespaceChangedLines`, on by default).
pub fn compute_marked(base: &str, current: &str) -> Vec<MarkedRange> {
    let (base, current) = (normalized(base), normalized(current));
    let changes = jolt_diff::line_status_ranges(&current, &base);
    let parts = jolt_diff::line_status_inner_ranges(&current, &base, &changes);
    let marked = changes.into_iter().zip(parts).map(|(change, parts)| {
        let inner = parts.map(|parts| parts.into_iter().map(|(part, is_equal)| inner_range(part, is_equal)).collect());
        MarkedRange { inner, ..of_change(change).into() }
    });
    marked.collect()
}

fn normalized(text: &str) -> Vec<u16> {
    crate::document::convert_line_separators(text).encode_utf16().collect()
}

fn of_change(change: jolt_diff::Range) -> LineStatusRange {
    LineStatusRange { line1: change.start2, line2: change.end2, vcs_line1: change.start1, vcs_line2: change.end1 }
}

/// `RangesBuilder.getChangeType`.
fn inner_range(part: jolt_diff::Range, is_equal: bool) -> InnerRange {
    let kind = if is_equal { RangeType::Equal } else { of_change(part).kind() };
    InnerRange { line1: part.start2, line2: part.end2, kind }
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
    fn lines_in_another_text() {
        let (before, after) = ("a\nb\nc\nd\n", "x\n  a\nB\nB2\nc \nd\n");
        assert_eq!([0, 1, 2, 3].map(|line| approximate_line(before, after, line)), [1, 2, 4, 5]);
        let changes = compute(before, "a\nc\nd\n");
        assert_eq!([0, 1, 2].map(|line| translate_line(line, &changes).ok()), [Some(0), None, Some(1)]);
    }

    #[test]
    fn touching_changes_are_one_block() {
        use RangeType::*;
        let range = |line1, line2, vcs_line1, vcs_line2| LineStatusRange { line1, line2, vcs_line1, vcs_line2 };
        let blocks = |ranges: &[LineStatusRange], rows: &dyn Fn(usize) -> LineRows| -> Vec<Vec<(Range<usize>, RangeType)>> {
            let ranges: Vec<_> = ranges.iter().copied().map(MarkedRange::from).collect();
            let blocks = visible_blocks(&ranges, (0, 100), rows).into_iter();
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
        let deleted = ChangedRows { rows: 2..2, kind: RangeType::Deleted, flags: RowFlags::Default { is_ignored: false } };
        let block = ChangesBlock { changes: vec![deleted], ranges: Vec::new() };
        let under = |y| block.is_under(y, 22.);
        assert_eq!([36., 37., 50., 51.].map(under), [false, true, true, false]);
    }

    #[test]
    fn staged_rows_are_told_apart() {
        let marked = |line1, line2, has_staged, has_unstaged| MarkedRange {
            staged: Some(StagedLines { line1, line2, has_staged, has_unstaged }),
            ..LineStatusRange { line1, line2, vcs_line1: line1, vcs_line2: line2 }.into()
        };
        let blocks = |ranges: &[MarkedRange], rows: &dyn Fn(usize) -> LineRows| -> Vec<_> {
            let changes = visible_blocks(ranges, (0, 100), rows).into_iter().flat_map(|block| block.changes);
            changes.map(|change| (change.rows, change.flags.staging())).collect()
        };
        // Lines 2 to 4 are folded into row 2, which has both ranges.
        let folded = |line: usize| match line {
            0..=1 => LineRows { all: line..line + 1, own: Some(line..line + 1) },
            2..=4 => LineRows { all: 2..3, own: None },
            _ => LineRows { all: line - 2..line - 1, own: Some(line - 2..line - 1) },
        };
        let ranges = [marked(1, 3, true, false), marked(4, 6, false, true)];
        assert_eq!(blocks(&ranges, &folded), [(1..2, (true, false)), (2..3, (true, true)), (3..4, (false, true))]);
        // Two of a kind stay apart too.
        let ranges = [marked(1, 3, true, false), marked(4, 6, true, false)];
        assert_eq!(blocks(&ranges, &folded), [(1..2, (true, false)), (2..3, (true, false)), (3..4, (true, false))]);
    }

    #[test]
    fn ranges_follow_an_edit() {
        let range = |line1, line2, vcs_line1, vcs_line2| -> MarkedRange { LineStatusRange { line1, line2, vcs_line1, vcs_line2 }.into() };
        // The last line, which had been inserted, is taken back: lines 1 and 2 become one.
        assert_eq!(follow_edit(&[range(2, 3, 2, 2)], 1, 2, 0), []);
        // Two line breaks typed before a change, and after it.
        assert_eq!(follow_edit(&[range(4, 6, 4, 5)], 1, 1, 2), [range(6, 8, 4, 5)]);
        assert_eq!(follow_edit(&[range(4, 6, 4, 5)], 8, 8, 2), [range(4, 6, 4, 5)]);
        // Lines 3 to 7 are replaced by one line: what was changed among them ends with it.
        assert_eq!(follow_edit(&[range(2, 5, 2, 3), range(7, 9, 5, 5)], 3, 7, 0), [range(2, 4, 2, 3), range(4, 5, 5, 5)]);
        // A range keeps its parts while the text changes elsewhere.
        let parts = |at| MarkedRange { inner: Some([InnerRange { line1: 0, line2: 1, kind: RangeType::Equal }].into()), ..at };
        assert_eq!(follow_edit(&[parts(range(4, 5, 4, 5))], 1, 1, 2), [parts(range(6, 7, 4, 5))]);
        assert_eq!(follow_edit(&[parts(range(4, 5, 4, 5))], 4, 4, 0), [range(4, 5, 4, 5)]);
    }

    #[test]
    fn white_space_changes_are_told_apart() {
        use RangeType::*;
        let parts = |base: &str, current: &str| -> Vec<_> {
            let marked = compute_marked(base, current).into_iter();
            marked
                .map(|marked| marked.inner.map(|parts| parts.iter().map(|it| (it.line1..it.line2, it.kind)).collect::<Vec<_>>()))
                .collect()
        };
        assert_eq!(parts("a\nb\nc\n", "a\n  b\nc\n"), [Some(vec![(0..1, Equal)])]);
        assert_eq!(parts("a\nb\nx\nc\n", "a\nnew\n  b\nc\n"), [Some(vec![(0..1, Inserted), (1..2, Equal), (2..2, Deleted)])]);
        assert_eq!(parts("a\nc\n", "a\nb\nc\n"), [None]);
        let blocks = |marked: &[MarkedRange]| -> Vec<_> {
            let blocks = visible_blocks(marked, (0, 100), |line| LineRows { all: line..line + 1, own: Some(line..line + 1) });
            blocks.into_iter().flat_map(|block| block.changes).map(|change| (change.rows, change.kind)).collect()
        };
        let marked = compute_marked("a\nb\nx\nc\n", "a\nnew\n  b\nc\n");
        assert_eq!(blocks(&marked), [(1..2, Inserted), (2..3, Equal), (3..3, Deleted)]);
        let ignored = MarkedRange { is_ignored: true, ..marked[0].clone() };
        assert_eq!(blocks(&[ignored]), [(1..3, Modified)]);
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
