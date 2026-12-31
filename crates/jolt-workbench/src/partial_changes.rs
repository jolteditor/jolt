// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/util/DiffUtil.java (applyModification)
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/DocumentTracker.kt (RangeExclusionState, getContentWithPartiallyAppliedBlocks)
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/ex/ExclusionState.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/PartiallyExcludedFilesStateHolder.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ex/PartialLocalLineStatusTracker.kt

//! Which of a file's changes the next commit takes, down to single lines.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use gpui::Context;
use jolt_editor::line_status::LineStatusRange;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use ropey::Rope;

/// What a commit takes of a change (`RangeExclusionState`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Taken {
    All,
    None,
    /// Which of the lines that are gone and of those that are new.
    Lines([Vec<bool>; 2]),
}

impl Taken {
    fn of(is_included: bool) -> Self {
        if is_included { Self::All } else { Self::None }
    }

    pub fn has_included(&self) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Lines(lines) => lines.iter().flatten().any(|is_included| *is_included),
        }
    }

    pub fn has_excluded(&self) -> bool {
        match self {
            Self::All => false,
            Self::None => true,
            Self::Lines(lines) => lines.iter().flatten().any(|is_included| !is_included),
        }
    }

    /// `countAffectedVisibleChanges`: how many changes it shows as, and how many of them are included.
    pub fn count(&self) -> (usize, usize) {
        match self {
            Self::All => (1, 1),
            Self::None => (1, 0),
            Self::Lines(lines) => {
                let lines = || lines.iter().flatten();
                (lines().count(), lines().filter(|is_included| **is_included).count())
            }
        }
    }
}

/// Lines next to each other that are all included, or none of them (`iterateOffsets`).
pub(crate) fn runs(lines: &[bool]) -> impl Iterator<Item = (Range<usize>, bool)> {
    let mut start = 0;
    lines.chunk_by(|a, b| a == b).map(move |run| {
        let lines = start..start + run.len();
        start = lines.end;
        (lines, run[0])
    })
}

/// A change with what the commit takes of it (`LocalRange`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LocalRange {
    pub range: LineStatusRange,
    pub taken: Taken,
}

/// What the commit takes of a file (`ExclusionState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileInclusion {
    NoChanges,
    All,
    None,
    Partly,
}

pub(crate) fn lines_of(range: &LineStatusRange, side: usize) -> Range<usize> {
    if side == 0 { range.vcs_line1..range.vcs_line2 } else { range.line1..range.line2 }
}

/// A file's changes (`ChangelistsLocalLineStatusTracker`, with the one change list there is).
#[derive(Clone, Debug)]
pub(crate) struct Tracker {
    /// The last commit's text and the file's.
    texts: [Rope; 2],
    ranges: Vec<LocalRange>,
    /// The ranges with earlier texts of the file, the last one's at the end, for when undoing brings such a text back
    /// (`MyUndoableAction`).
    earlier: Vec<(Rope, Vec<LocalRange>)>,
}

/// How many texts are remembered.
const EARLIER: usize = 100;

impl Tracker {
    /// The ranges are those between the texts. `is_included` says whether the file was so far.
    fn new(texts: [Rope; 2], ranges: &[LineStatusRange], is_included: bool) -> Self {
        let ranges = ranges.iter().map(|range| LocalRange { range: *range, taken: Taken::of(is_included) }).collect();
        Self { texts, ranges, earlier: Vec::new() }
    }

    /// Takes the texts as they are now, with the changes between them. Those that are the same stay as they were
    /// (`onRangeShifted`), others go by what they were made of (`onRangesChanged`).
    fn update(&mut self, texts: [Rope; 2], ranges: &[LineStatusRange]) {
        let is_same = [0, 1].map(|side| self.texts[side].is_instance(&texts[side]) || self.texts[side] == texts[side]);
        if is_same == [true, true] {
            return;
        }
        if is_same[0] {
            self.earlier.retain(|(text, _)| *text != self.texts[1]);
            if self.earlier.len() == EARLIER {
                self.earlier.remove(0);
            }
            self.earlier.push((self.texts[1].clone(), self.ranges.clone()));
            let known = self.earlier.iter().find(|(text, _)| *text == texts[1]);
            let is_known = |known: &&(Rope, Vec<LocalRange>)| known.1.iter().map(|known| &known.range).eq(ranges);
            if let Some((_, known)) = known.filter(is_known) {
                self.ranges = known.clone();
                self.texts = texts;
                return;
            }
        } else {
            self.earlier.clear();
        }
        // The changes are told apart by their lines in the text that is the same.
        let side = usize::from(!is_same[0] && is_same[1]);
        let other = 1 - side;
        let text = |text: &Rope, lines: Range<usize>| {
            let end = text.len_lines();
            text.slice(text.line_to_char(lines.start.min(end))..text.line_to_char(lines.end.min(end))).to_string()
        };
        let is_kept = |old: &LineStatusRange, new: &LineStatusRange| {
            let (before, after) = (lines_of(old, other), lines_of(new, other));
            lines_of(old, side) == lines_of(new, side)
                && before.len() == after.len()
                && text(&self.texts[other], before) == text(&texts[other], after)
        };
        let old = &self.ranges;
        let beginning_at = |line: usize| old.binary_search_by_key(&line, |old| lines_of(&old.range, side).start).ok();
        let kept: Vec<Option<usize>> =
            ranges.iter().map(|new| beginning_at(lines_of(new, side).start).filter(|index| is_kept(&old[*index].range, new))).collect();
        let is_gone: Vec<bool> = {
            let kept: HashSet<usize> = kept.iter().flatten().copied().collect();
            (0..old.len()).map(|index| !kept.contains(&index)).collect()
        };
        // A new one is included if all others are.
        let is_new_included = !old.is_empty() && old.iter().all(|old| old.taken == Taken::All);
        let changed = |new: &LineStatusRange| {
            let lines = lines_of(new, side);
            let first = old.partition_point(|old| lines_of(&old.range, side).end < lines.start);
            let touching = old[first..].iter().zip(&is_gone[first..]).take_while(|(old, _)| lines_of(&old.range, side).start <= lines.end);
            let mut touching = touching.filter(|(_, is_gone)| **is_gone).map(|(old, _)| old).peekable();
            match touching.peek() {
                None => Taken::of(is_new_included),
                Some(_) => Taken::of(!touching.all(|old| old.taken == Taken::None)),
            }
        };
        let states = ranges.iter().zip(&kept).map(|(new, kept)| match kept {
            Some(index) => LocalRange { range: *new, taken: old[*index].taken.clone() },
            None => LocalRange { range: *new, taken: changed(new) },
        });
        self.ranges = states.collect();
        self.texts = texts;
    }

    pub fn ranges(&self) -> &[LocalRange] {
        &self.ranges
    }

    /// How many changes there are, and how many of them are included (`countAllChanges`, `countIncludedChanges`).
    pub fn count(&self) -> (usize, usize) {
        let counts = self.ranges.iter().map(|range| range.taken.count());
        counts.fold((0, 0), |sum, count| (sum.0 + count.0, sum.1 + count.1))
    }

    /// `getExcludedFromCommitState`.
    pub fn inclusion(&self) -> FileInclusion {
        let has_included = self.ranges.iter().any(|range| range.taken.has_included());
        let has_excluded = self.ranges.iter().any(|range| range.taken.has_excluded());
        match (has_included, has_excluded) {
            (false, false) => FileInclusion::NoChanges,
            (true, false) => FileInclusion::All,
            (false, true) => FileInclusion::None,
            (true, true) => FileInclusion::Partly,
        }
    }

    fn include_all(&mut self, is_included: bool) {
        self.ranges.iter_mut().for_each(|range| range.taken = Taken::of(is_included));
    }

    /// `setExcludedFromCommit` for the changes with any of the lines.
    fn include_changes(&mut self, side: usize, lines: &[Range<usize>], is_included: bool) {
        for range in self.ranges.iter_mut().filter(|range| touches(&lines_of(&range.range, side), lines)) {
            range.taken = Taken::of(is_included);
        }
    }

    /// `setPartiallyExcludedFromCommit`.
    fn include_lines(&mut self, side: usize, lines: &[Range<usize>], is_included: bool) {
        for range in self.ranges.iter_mut().filter(|range| touches(&lines_of(&range.range, side), lines)) {
            let own = lines_of(&range.range, side);
            let covers = |lines: &Range<usize>| lines.start < own.end && own.start < lines.end;
            if !lines.iter().any(covers) {
                continue;
            }
            let count = [0, 1].map(|side| lines_of(&range.range, side).len());
            let mut included = match &range.taken {
                Taken::Lines(lines) => lines.clone(),
                // Only the side's own, so that the first line left out leaves out all of the other side, too.
                Taken::All if !is_included => [0, 1].map(|of| vec![of == side; count[of]]),
                Taken::All | Taken::None => count.map(|count| vec![false; count]),
            };
            for line in lines.iter().flat_map(|lines| lines.start.max(own.start)..lines.end.min(own.end)) {
                included[side][line - own.start] = is_included;
            }
            range.taken = Taken::Lines(included);
        }
    }

    /// `getChangesToBeCommitted`: the last commit's text with what is included, its lines ending with `\n`.
    pub fn content(&self) -> String {
        let mut content = Joined::default();
        let mut last = 0;
        let mut take = |lines: LineStatusRange| {
            content.append(&self.texts[0], last..lines.vcs_line1);
            content.append(&self.texts[1], lines.line1..lines.line2);
            last = lines.vcs_line2;
        };
        for LocalRange { range, taken } in &self.ranges {
            match taken {
                Taken::All => take(*range),
                Taken::None => {}
                Taken::Lines([gone, new]) => {
                    for (lines, _) in runs(gone).filter(|(_, is_included)| *is_included) {
                        let (vcs_line1, vcs_line2) = (range.vcs_line1 + lines.start, range.vcs_line1 + lines.end);
                        take(LineStatusRange { vcs_line1, vcs_line2, line1: range.line1, line2: range.line1 });
                    }
                    for (lines, _) in runs(new).filter(|(_, is_included)| *is_included) {
                        let (line1, line2) = (range.line1 + lines.start, range.line1 + lines.end);
                        take(LineStatusRange { vcs_line1: range.vcs_line2, vcs_line2: range.vcs_line2, line1, line2 });
                    }
                }
            }
        }
        content.append(&self.texts[0], last..self.texts[0].len_lines());
        content.text
    }
}

/// The last commit's text with this one of the changes that `text` has.
pub(crate) fn content_with(base: &str, text: &Rope, change: LineStatusRange) -> String {
    Tracker::new([Rope::from_str(base), text.clone()], &[change], true).content()
}

/// `DiffUtil.isSelectedByLine`: also for a change without lines on that side.
pub(crate) fn touches(change: &Range<usize>, lines: &[Range<usize>]) -> bool {
    lines.iter().any(|lines| lines.start < change.end.max(change.start + 1) && change.start < lines.end)
}

/// Lines put together with a break between them, not after each: the last one may have none.
#[derive(Default)]
struct Joined {
    text: String,
    /// The last line's own break, which goes before the next line. A file may have several kinds.
    line_break: Option<&'static str>,
}

impl Joined {
    fn append(&mut self, text: &Rope, lines: Range<usize>) {
        for line in lines {
            self.text.push_str(self.line_break.unwrap_or_default());
            let start = self.text.len();
            self.text.extend(text.line(line).chunks());
            let own = ["\r\n", "\n", "\r"].into_iter().find(|line_break| self.text[start..].ends_with(line_break));
            self.text.truncate(self.text.len() - own.map_or(0, str::len));
            self.line_break = Some(own.unwrap_or("\n"));
        }
    }
}

/// The trackers of the files that are open, or that the commit takes a part of (`LineStatusTrackerManager`).
#[derive(Default)]
pub(crate) struct PartialChanges {
    trackers: HashMap<MachinePathBuf, Tracker>,
    /// The files included that have no tracker.
    included: HashSet<MachinePathBuf>,
}

impl PartialChanges {
    pub fn tracker(&self, path: &MachinePath) -> Option<&Tracker> {
        self.trackers.get(path)
    }

    pub fn is_partly_included(&self, path: &MachinePath) -> bool {
        self.trackers.get(path).is_some_and(|tracker| tracker.inclusion() == FileInclusion::Partly)
    }

    /// A file's texts are these now.
    pub fn compared(&mut self, path: &MachinePath, base: &str, text: Rope, cx: &mut Context<Self>) {
        let ranges = jolt_editor::line_status::compute(base, &text.to_string());
        self.compared_as(path, base, text, ranges, cx);
    }

    /// A file's texts are these now, with the changes between them.
    pub fn compared_as(
        &mut self,
        path: &MachinePath,
        base: &str,
        text: Rope,
        ranges: impl IntoIterator<Item = LineStatusRange>,
        cx: &mut Context<Self>,
    ) {
        let texts = [Rope::from_str(base), text];
        let ranges = &ranges.into_iter().collect::<Vec<_>>();
        match self.trackers.get_mut(path) {
            Some(tracker) => tracker.update(texts, ranges),
            None => {
                let is_included = self.included.contains(path);
                self.trackers.insert(path.to_path_buf(), Tracker::new(texts, ranges, is_included));
            }
        }
        cx.notify();
    }

    /// The file can't be taken in part.
    pub fn remove(&mut self, path: &MachinePath, cx: &mut Context<Self>) {
        if self.trackers.remove(path).is_some() {
            cx.notify();
        }
    }

    /// Lets go of the files that aren't open any more, but for those taken in part (`checkIfTrackerCanBeReleased`).
    pub fn release(&mut self, is_open: impl Fn(&MachinePath) -> bool) {
        self.trackers.retain(|path, tracker| is_open(path) || tracker.inclusion() == FileInclusion::Partly);
    }

    /// The files that a new tracker takes all of.
    pub fn set_included(&mut self, included: HashSet<MachinePathBuf>) {
        self.included = included;
    }

    /// The files included were chosen in the tree; those in `partly` stay as they are.
    pub fn choose(&mut self, included: HashSet<MachinePathBuf>, partly: &HashSet<MachinePathBuf>, cx: &mut Context<Self>) {
        for (path, tracker) in self.trackers.iter_mut().filter(|(path, _)| !partly.contains(*path)) {
            tracker.include_all(included.contains(path));
        }
        self.included = included;
        cx.notify();
    }

    fn change(&mut self, path: &MachinePath, change: impl FnOnce(&mut Tracker), cx: &mut Context<Self>) {
        if let Some(tracker) = self.trackers.get_mut(path) {
            change(tracker);
            cx.notify();
        }
    }

    pub fn include_all(&mut self, path: &MachinePath, is_included: bool, cx: &mut Context<Self>) {
        self.change(path, |tracker| tracker.include_all(is_included), cx);
    }

    pub fn include_changes(&mut self, path: &MachinePath, side: usize, lines: &[Range<usize>], is_included: bool, cx: &mut Context<Self>) {
        self.change(path, |tracker| tracker.include_changes(side, lines, is_included), cx);
    }

    pub fn include_lines(&mut self, path: &MachinePath, side: usize, lines: &[Range<usize>], is_included: bool, cx: &mut Context<Self>) {
        self.change(path, |tracker| tracker.include_lines(side, lines, is_included), cx);
    }
}

#[cfg(test)]
mod tests {
    use rand::prelude::*;

    use super::*;

    const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    fn ranges(base: &str, text: &str) -> Vec<LineStatusRange> {
        jolt_editor::line_status::compute(base, text)
    }

    fn tracker(text: &str, is_included: bool) -> Tracker {
        Tracker::new([Rope::from_str(BASE), Rope::from_str(text)], &ranges(BASE, text), is_included)
    }

    fn typed(tracker: &mut Tracker, text: &str) {
        let base = tracker.texts[0].to_string();
        tracker.update([Rope::from_str(&base), Rope::from_str(text)], &ranges(&base, text));
    }

    fn states(tracker: &Tracker) -> String {
        let state = |range: &LocalRange| match range.taken {
            Taken::All => '+',
            Taken::None => '-',
            Taken::Lines(_) => '*',
        };
        tracker.ranges.iter().map(state).collect()
    }

    #[test]
    fn the_content_has_what_is_included() {
        let mut tracker = tracker("a\nB\nB2\nc\ne\nf\ng\nh\n", false);
        assert_eq!(tracker.inclusion(), FileInclusion::None);
        assert_eq!(tracker.content(), BASE);
        tracker.include_changes(1, &[1..2], true);
        assert_eq!((tracker.inclusion(), states(&tracker).as_str()), (FileInclusion::Partly, "+--"));
        assert_eq!(tracker.content(), "a\nB\nB2\nc\nd\ne\nf\ng\n");
        // A line that is gone, by the place where it was.
        tracker.include_changes(1, &[4..5], true);
        assert_eq!(tracker.content(), "a\nB\nB2\nc\ne\nf\ng\n");
        tracker.include_all(true);
        assert_eq!(tracker.inclusion(), FileInclusion::All);
        assert_eq!(tracker.content(), "a\nB\nB2\nc\ne\nf\ng\nh\n");
    }

    #[test]
    fn blank_lines_stay_in_the_content() {
        let content = |base: &str, text: &str, line: usize| {
            let mut tracker = Tracker::new([Rope::from_str(base), Rope::from_str(text)], &ranges(base, text), false);
            tracker.include_changes(1, &[line..line + 1], true);
            tracker.content()
        };
        assert_eq!(content("a\n\n\nb\nc\n\n", "a\n\n\nB\nc\n\nd\n", 3), "a\n\n\nB\nc\n\n");
        // Blank lines that are new, and a break at the end that only one of the texts has.
        assert_eq!(content("a\nb\nc", "a\n\n\nb\nC\n", 1), "a\n\n\nb\nc");
        assert_eq!(content("a\nb\nc", "A\nb\nc\n", 0), "A\nb\nc");
        assert_eq!(content("a\nb\nc", "A\nb\nc\n", 3), "a\nb\nc\n");
    }

    #[test]
    fn single_lines_can_be_included() {
        let mut tracker = tracker("a\nB\nB2\nc\nd\ne\nf\ng\n", false);
        tracker.include_lines(1, &[2..3], true);
        assert_eq!(tracker.ranges[0].taken, Taken::Lines([vec![false], vec![false, true]]));
        assert_eq!(tracker.ranges[0].taken.count(), (3, 1));
        assert_eq!(tracker.content(), "a\nb\nB2\nc\nd\ne\nf\ng\n");
        tracker.include_lines(0, &[1..2], true);
        assert_eq!(tracker.content(), "a\nB2\nc\nd\ne\nf\ng\n");
        // The first line that is left out takes the other side with it.
        tracker.include_all(true);
        tracker.include_lines(1, &[1..2], false);
        assert_eq!(tracker.ranges[0].taken, Taken::Lines([vec![false], vec![false, true]]));
    }

    #[test]
    fn the_last_line_may_have_no_break() {
        let changed = |base: &str, text: &str, lines: Range<usize>| {
            let mut tracker = Tracker::new([Rope::from_str(base), Rope::from_str(text)], &ranges(base, text), false);
            tracker.include_changes(1, &[lines], true);
            tracker.content()
        };
        assert_eq!(changed("a\nb\nc", "A\nb\nC", 0..1), "A\nb\nc");
        assert_eq!(changed("a\nb\nc", "A\nb\nC", 2..3), "a\nb\nC");
        assert_eq!(changed("a\nb\nc", "A\nb\nc\nd", 3..4), "a\nb\nc\nd");
        assert_eq!(changed("", "a\nb", 0..2), "a\nb");
    }

    #[test]
    fn changes_keep_their_state_while_typing() {
        let mut tracker = tracker("a\nB\nc\nd\nE\nf\ng\n", false);
        tracker.include_changes(1, &[1..2], true);
        // Above, in one of them, a new one, and one that is taken back.
        typed(&mut tracker, "0\na\nB\nc\nd\nE\nf\ng\n");
        assert_eq!(states(&tracker), "-+-");
        typed(&mut tracker, "0\na\nB\nc\nd\nEE\nf\ng\n");
        assert_eq!(states(&tracker), "-+-");
        typed(&mut tracker, "a\nB\nc\nd\nEE\nf\ng\n");
        assert_eq!(states(&tracker), "+-");
        // Included if any of those that became one is.
        typed(&mut tracker, "a\nB\nC\nD\nEE\nf\ng\n");
        assert_eq!(states(&tracker), "+");
        // With all others included, new ones are, too.
        typed(&mut tracker, "a\nB\nC\nD\nEE\nf\nG\n");
        assert_eq!(states(&tracker), "++");
        typed(&mut tracker, BASE);
        assert_eq!(tracker.inclusion(), FileInclusion::NoChanges);
        typed(&mut tracker, "A\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(states(&tracker), "-");
    }

    #[test]
    fn undoing_brings_the_states_back() {
        let text = "a\nB\nc\nD\ne\nf\ng\n";
        let mut tracker = tracker(text, false);
        tracker.include_changes(1, &[1..2], true);
        typed(&mut tracker, "a\nB\nC\nD\ne\nf\ng\n");
        assert_eq!(states(&tracker), "+");
        typed(&mut tracker, text);
        assert_eq!(states(&tracker), "+-");
        // Single lines, too, which typing in them doesn't keep.
        tracker.include_lines(1, &[3..4], true);
        typed(&mut tracker, "a\nB\nc\nDD\ne\nf\ng\n");
        assert_eq!(states(&tracker), "++");
        typed(&mut tracker, text);
        assert_eq!(states(&tracker), "+*");
    }

    #[test]
    fn what_is_left_after_a_commit_stays_as_it_was() {
        let text = "a\nB\nc\nd\nE\nE2\nf\nG\n";
        let mut tracker = tracker(text, false);
        tracker.include_changes(1, &[1..2], true);
        tracker.include_lines(1, &[5..6], true);
        let base = tracker.content();
        assert_eq!(base, "a\nB\nc\nd\ne\nE2\nf\ng\n");
        tracker.update([Rope::from_str(&base), Rope::from_str(text)], &ranges(&base, text));
        assert_eq!(states(&tracker), "+-");
    }

    #[test]
    fn one_change_alone() {
        let with = |base: &str, text: &str| {
            let changes = ranges(base, text);
            changes.iter().map(|change| content_with(base, &Rope::from_str(text), *change)).collect::<Vec<_>>()
        };
        assert_eq!(with("a\nb\nc\n", "A\nb\nc\nd\n"), ["A\nb\nc\n", "a\nb\nc\nd\n"]);
        // Without a break after the last line.
        assert_eq!(with("a\nb", "a\nb\nc"), ["a\nb\nc"]);
        assert_eq!(with("a\nb\nc", "a\nb"), ["a\nb"]);
        assert_eq!(with("a\nb\nc", "a\nB\nc"), ["a\nB\nc"]);
    }

    #[test]
    fn lines_keep_their_own_breaks() {
        let (base, text) = ("a\r\nb\nc\rd", "a\r\nB\r\nc\rd\r\ne");
        let changes = ranges(base, text);
        assert_eq!(content_with(base, &Rope::from_str(text), changes[0]), "a\r\nB\r\nc\rd");
        assert_eq!(content_with(base, &Rope::from_str(text), changes[1]), "a\r\nb\nc\rd\ne");
    }

    /// The content for a commit against what each line of both texts says, with any changes and lines included, and through edits.
    /// Rolling back what isn't included makes the same text in the editor.
    #[gpui::test(iterations = 300)]
    fn any_content(mut random: StdRng) {
        let random = &mut random;
        let mut base = any_text(random);
        let mut text = edited(&base, random);
        let mut tracker = Tracker::new([Rope::from_str(&base), Rope::from_str(&text)], &ranges(&base, &text), random.random());
        for _ in 0..12 {
            match random.random_range(0..6) {
                0 => tracker.include_all(random.random()),
                1 | 2 => {
                    let side = random.random_range(0..2);
                    let start = random.random_range(0..tracker.texts[side].len_lines());
                    let lines = [start..start + random.random_range(1..4)];
                    match random.random() {
                        true => tracker.include_changes(side, &lines, random.random()),
                        false => tracker.include_lines(side, &lines, random.random()),
                    }
                }
                3 => {
                    // A commit of it, after which the rest is still changed.
                    base = tracker.content();
                    tracker.update([Rope::from_str(&base), Rope::from_str(&text)], &ranges(&base, &text));
                }
                _ => {
                    let was = tracker.inclusion();
                    text = edited(&text, random);
                    // An earlier text brings its states back.
                    let is_known = tracker.earlier.iter().any(|(earlier, _)| *earlier == text);
                    // Typing in a change takes all of it once single lines were chosen, even if none of them is included.
                    let has_lines = tracker.ranges.iter().any(|range| matches!(range.taken, Taken::Lines(_)));
                    typed(&mut tracker, &text);
                    match was {
                        _ if is_known || has_lines => {}
                        FileInclusion::All => assert_eq!(tracker.content(), text, "all of it, still"),
                        FileInclusion::None => assert_eq!(tracker.content(), base, "none of it, still"),
                        FileInclusion::NoChanges | FileInclusion::Partly => {}
                    }
                }
            }
            let lines = [&base, &text].map(|text| text.split('\n').collect::<Vec<_>>());
            let mut expected: Vec<&str> = Vec::new();
            let mut done = 0;
            for LocalRange { range, taken } in tracker.ranges() {
                expected.extend(&lines[0][done..range.vcs_line1]);
                let is_taken = |side: usize, line: usize| match taken {
                    Taken::All => true,
                    Taken::None => false,
                    Taken::Lines(lines) => lines[side][line],
                };
                let of = |side: usize, is_shown: bool| {
                    let own = lines[side][lines_of(range, side)].iter().enumerate();
                    own.filter(move |(line, _)| is_taken(side, *line) == is_shown).map(|(_, line)| *line).collect::<Vec<_>>()
                };
                expected.extend(of(0, false));
                expected.extend(of(1, true));
                done = range.vcs_line2;
            }
            expected.extend(&lines[0][done..]);
            // Without any line, a text is as empty as with a blank one.
            assert_eq!(tracker.content(), expected.join("\n"), "{base:?} to {text:?}, {:?}", tracker.ranges);
            assert_eq!(
                match tracker.inclusion() {
                    FileInclusion::All | FileInclusion::NoChanges => Some(&text),
                    FileInclusion::None => Some(&base),
                    FileInclusion::Partly => None,
                }
                .filter(|whole| **whole != tracker.content()),
                None
            );
            check_replacing(&base, &text, &tracker);
        }
    }

    /// `roll_back_changes` and `stage_change` for whole changes.
    fn check_replacing(base: &str, text: &str, tracker: &Tracker) {
        if tracker.ranges.iter().any(|range| matches!(range.taken, Taken::Lines(_))) {
            return;
        }
        let documents = [base, text].map(jolt_editor::Document::from_text);
        // The changes that are included go into the last commit's text, or the others go from the file's.
        for target in [0, 1] {
            let is_applied = |range: &&LocalRange| (range.taken == Taken::All) == (target == 0);
            let edits = tracker.ranges.iter().filter(is_applied).filter_map(|LocalRange { range, .. }| {
                let source = 1 - target;
                crate::diff_viewer::apply_modification(
                    &documents[target],
                    lines_of(range, target),
                    &documents[source],
                    lines_of(range, source),
                )
            });
            let mut chars: Vec<char> = [base, text][target].chars().collect();
            for (start, end, new) in edits.collect::<Vec<_>>().into_iter().rev() {
                chars.splice(start..end, new.chars());
            }
            assert_eq!(chars.into_iter().collect::<String>(), tracker.content(), "{base:?} to {text:?} in {target}, {:?}", tracker.ranges);
        }
    }

    fn any_text(random: &mut StdRng) -> String {
        const LINES: [&str; 8] = ["", "", "a", "b", "c", "  d", "{", "}"];
        let lines: Vec<&str> = (0..random.random_range(1..14)).map(|_| *LINES.choose(random).expect("a line")).collect();
        lines.join("\n")
    }

    fn edited(text: &str, random: &mut StdRng) -> String {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        for _ in 0..random.random_range(1..4) {
            let start = random.random_range(0..=lines.len());
            let end = (start + random.random_range(0..3)).min(lines.len());
            let new = if random.random_bool(0.3) { Vec::new() } else { any_text(random).split('\n').take(3).map(str::to_owned).collect() };
            lines.splice(start..end, new);
        }
        lines.join("\n")
    }

    #[test]
    fn lines_come_in_runs() {
        assert_eq!(runs(&[true, true, false]).collect::<Vec<_>>(), [(0..2, true), (2..3, false)]);
        assert_eq!(runs(&[]).count(), 0);
    }
}
