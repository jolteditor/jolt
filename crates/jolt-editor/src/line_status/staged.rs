// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt.

//! The changes of a document with git's staging area: what is staged, against the last commit, and what isn't, against the
//! staged text.

use super::{LineStatusRange, MarkedRange, compute};

/// What the index has where a document's lines changed (`StagedRange`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedLines {
    pub line1: usize,
    pub line2: usize,
    pub has_staged: bool,
    pub has_unstaged: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StagedChanges {
    /// The staged text's lines against the last commit's.
    staged: Vec<LineStatusRange>,
    /// The document's lines against the staged text's.
    unstaged: Vec<LineStatusRange>,
}

impl StagedChanges {
    pub fn compute(base: &str, staged: &str, current: &str) -> Self {
        Self { staged: compute(base, staged), unstaged: compute(staged, current) }
    }

    pub fn has_staged(&self) -> bool {
        !self.staged.is_empty()
    }

    pub fn has_unstaged(&self) -> bool {
        !self.unstaged.is_empty()
    }

    /// The document's lines against the last commit's, both kinds of changes where they touch in one (`BlockMerger`).
    pub fn ranges(&self) -> Vec<MarkedRange> {
        let mut merger = BlockMerger::default();
        let (mut staged, mut unstaged) = (self.staged.iter().peekable(), self.unstaged.iter().peekable());
        loop {
            match (staged.peek(), unstaged.peek()) {
                (Some(first), Some(second)) if first.line1 > second.vcs_line1 => merger.add_unstaged(second),
                (Some(first), _) => {
                    merger.add_staged(first);
                    staged.next();
                    continue;
                }
                (None, Some(second)) => merger.add_unstaged(second),
                (None, None) => break,
            }
            unstaged.next();
        }
        merger.flush(usize::MAX);
        merger.ranges
    }

    /// What isn't staged of `ranges`: the document's lines and the staged text's.
    pub fn unstaged_in(&self, ranges: &[MarkedRange]) -> Vec<LineStatusRange> {
        changes_in(&self.unstaged, ranges, |range, staged| ((range.line1, range.line2), (staged.line1, staged.line2)))
    }

    /// What is staged of `ranges`: the staged text's lines and the last commit's.
    pub fn staged_in(&self, ranges: &[MarkedRange]) -> Vec<LineStatusRange> {
        changes_in(&self.staged, ranges, |range, staged| ((staged.line1, staged.line2), (range.vcs_line1, range.vcs_line2)))
    }
}

/// `BlockFilter`: the changes with lines in one of the ranges, whose lines in the two texts `sides` says.
fn changes_in(
    changes: &[LineStatusRange],
    ranges: &[MarkedRange],
    sides: impl Fn(&LineStatusRange, &StagedLines) -> ((usize, usize), (usize, usize)),
) -> Vec<LineStatusRange> {
    let overlap = |(start, end): (usize, usize), (from, to): (usize, usize)| start.max(from) < end.min(to);
    let is_in = |change: &&LineStatusRange| {
        ranges.iter().filter_map(|marked| Some(sides(&marked.range, marked.staged.as_ref()?))).any(|(lines, vcs_lines)| {
            overlap((change.line1, change.line2), lines) || overlap((change.vcs_line1, change.vcs_line2), vcs_lines)
        })
    };
    changes.iter().filter(is_in).copied().collect()
}

/// Goes through the changes by their lines in the staged text.
#[derive(Default)]
struct BlockMerger {
    ranges: Vec<MarkedRange>,
    dirty: Option<StagedLines>,
    /// How many lines the last commit's and the document's lines are further than the staged ones, before the dirty lines and after.
    vcs_shift: isize,
    shift: isize,
    dirty_vcs_shift: isize,
    dirty_shift: isize,
}

impl BlockMerger {
    fn add_staged(&mut self, change: &LineStatusRange) {
        self.flush(change.line1);
        self.dirty_vcs_shift -= added_lines(change);
        self.mark(change.line1, change.line2).has_staged = true;
    }

    fn add_unstaged(&mut self, change: &LineStatusRange) {
        self.flush(change.vcs_line1);
        self.dirty_shift += added_lines(change);
        self.mark(change.vcs_line1, change.vcs_line2).has_unstaged = true;
    }

    fn mark(&mut self, line1: usize, line2: usize) -> &mut StagedLines {
        let dirty = self.dirty.get_or_insert(StagedLines { line1, line2, has_staged: false, has_unstaged: false });
        dirty.line2 = dirty.line2.max(line2);
        dirty
    }

    /// Ends the dirty lines if they are before `next_line`.
    fn flush(&mut self, next_line: usize) {
        let Some(dirty) = self.dirty.take_if(|dirty| dirty.line2 < next_line) else { return };
        let range = LineStatusRange {
            line1: dirty.line1.saturating_add_signed(self.shift),
            line2: dirty.line2.saturating_add_signed(self.shift + self.dirty_shift),
            vcs_line1: dirty.line1.saturating_add_signed(self.vcs_shift),
            vcs_line2: dirty.line2.saturating_add_signed(self.vcs_shift + self.dirty_vcs_shift),
        };
        self.ranges.push(MarkedRange { staged: Some(dirty), ..range.into() });
        self.vcs_shift += std::mem::take(&mut self.dirty_vcs_shift);
        self.shift += std::mem::take(&mut self.dirty_shift);
    }
}

fn added_lines(change: &LineStatusRange) -> isize {
    (change.line2 - change.line1) as isize - (change.vcs_line2 - change.vcs_line1) as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(marked: &MarkedRange) -> ([usize; 6], bool, bool) {
        let (range, staged) = (marked.range, marked.staged.unwrap());
        let lines = [range.line1, range.line2, staged.line1, staged.line2, range.vcs_line1, range.vcs_line2];
        (lines, staged.has_staged, staged.has_unstaged)
    }

    #[test]
    fn staged_and_other_changes_are_told_apart() {
        let head = "a\nb\nc\nd\ne\nf\n";
        // A staged line before "b", "d" changed twice, and "f" gone from the document only.
        let changes = StagedChanges::compute(head, "a\nnew\nb\nc\nD\ne\nf\n", "a\nnew\nb\nc\nDD\nD2\ne\n");
        let ranges = changes.ranges();
        assert_eq!(
            ranges.iter().map(lines).collect::<Vec<_>>(),
            [([1, 2, 1, 2, 1, 1], true, false), ([4, 6, 4, 5, 3, 4], true, true), ([7, 7, 6, 7, 5, 6], false, true)]
        );
        let range = |line1, line2, vcs_line1, vcs_line2| LineStatusRange { line1, line2, vcs_line1, vcs_line2 };
        assert_eq!(changes.unstaged_in(&ranges[..1]), []);
        assert_eq!(changes.staged_in(&ranges[..1]), [range(1, 2, 1, 1)]);
        assert_eq!(changes.unstaged_in(&ranges[1..2]), [range(4, 6, 4, 5)]);
        assert_eq!(changes.staged_in(&ranges[1..2]), [range(4, 5, 3, 4)]);
        assert_eq!(changes.unstaged_in(&ranges[1..]), [range(4, 6, 4, 5), range(7, 7, 6, 7)]);
    }

    #[test]
    fn touching_changes_are_one_range() {
        // "b" is staged as "B", and a line after it is not.
        let changes = StagedChanges::compute("a\nb\nc\n", "a\nB\nc\n", "a\nB\nnew\nc\n");
        assert_eq!(changes.ranges().iter().map(lines).collect::<Vec<_>>(), [([1, 3, 1, 2, 1, 2], true, true)]);
        // What was staged is taken back in the document.
        let changes = StagedChanges::compute("a\nb\nc\n", "a\nB\nc\n", "a\nb\nc\n");
        assert_eq!(changes.ranges().iter().map(lines).collect::<Vec<_>>(), [([1, 2, 1, 2, 1, 2], true, true)]);
        assert_eq!(StagedChanges::compute("a\n", "a\n", "a\n").ranges(), []);
    }
}
