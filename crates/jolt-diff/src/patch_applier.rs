// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/GenericPatchApplier.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/PlainSimplePatchApplier.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/ApplyPatchStatus.java
// - platform/platform-tests/testSrc/com/intellij/openapi/diff/impl/patch/GenericApplyPatchTest.java
// - platform/platform-tests/testSrc/com/intellij/openapi/diff/impl/patch/ApplyPatchStatusTest.kt

//! Applies a patch to a text that may have changed since: each part of it goes where its lines are now.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use crate::patch::{LineKind, PatchHunk, PatchLine, lines};

/// How far from its place a part is looked for (`ourMaxWalk`).
const MAX_WALK: isize = 1000;

/// What came of a patch, or of several, in the order of `ORDERED_TYPES`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApplyStatus {
    Skipped,
    Success,
    /// The text has all of it.
    AlreadyApplied,
    /// The text had some of it.
    Partial,
    Failure,
    Aborted,
}

impl ApplyStatus {
    /// `ApplyPatchStatus.and`.
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Success, Self::AlreadyApplied) | (Self::AlreadyApplied, Self::Success) => Self::Partial,
            _ => self.max(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub text: String,
    pub status: ApplyStatus,
}

/// Applies the hunks to a text whose lines end with `\n`; none if a part of them has no place in it.
pub fn apply(text: &str, hunks: &[PatchHunk]) -> Option<Applied> {
    if let Some(text) = apply_exactly(text, hunks) {
        return Some(Applied { text, status: ApplyStatus::Success });
    }
    let mut applier = Applier::new(text, hunks);
    applier.execute().then(|| applier.result())
}

/// The same with every part put somewhere, for someone to look at. The second value is whether there was one without a place.
pub fn apply_somehow(text: &str, hunks: &[PatchHunk]) -> (Applied, bool) {
    if let Some(text) = apply_exactly(text, hunks) {
        return (Applied { text, status: ApplyStatus::Success }, false);
    }
    let mut applier = Applier::new(text, hunks);
    let is_forced = !applier.execute();
    if is_forced {
        applier.solve_somehow();
    }
    (applier.result(), is_forced)
}

/// `PlainSimplePatchApplier`: for a text that is as it was when the patch was made.
fn apply_exactly(text: &str, hunks: &[PatchHunk]) -> Option<String> {
    let Some(last) = hunks.last() else { return Some(text.to_owned()) };
    let base: Vec<&str> = text.split('\n').collect();
    let mut patched: Vec<&str> = Vec::new();
    let mut done = 0;
    for hunk in hunks {
        let (before, after) = (hunk.before.clone().unwrap_or(0..0), hunk.after.clone().unwrap_or(0..0));
        patched.extend(base.get(done..before.start)?);
        let without = |kind| hunk.lines.iter().filter(move |line| line.kind != kind).map(|line| line.text.as_str());
        let is_same = patched.len() == after.start
            && base.get(before.clone())?.iter().copied().eq(without(LineKind::Added))
            && without(LineKind::Removed).count() == after.len();
        if !is_same {
            return None;
        }
        patched.extend(without(LineKind::Removed));
        done = before.end;
    }
    // `handleLastLine`.
    let last_without = |kind| last.lines.iter().rfind(|line| line.kind != kind);
    let last_base = last_without(LineKind::Added);
    let is_at_end = match last_base {
        Some(PatchLine { no_newline: true, .. }) => done == base.len(),
        Some(_) => done + 1 == base.len() && base[done].is_empty(),
        None => done == 0 && text.is_empty(),
    };
    if !is_at_end {
        patched.extend(base.get(done..)?);
    } else if !last_without(LineKind::Removed).or(last_base).is_some_and(|line| line.no_newline) {
        patched.push("");
    }
    Some(patched.join("\n"))
}

/// Lines that change together (`BeforeAfter<List<String>>`).
#[derive(Clone, Debug, Default)]
struct Step<'a> {
    before: Vec<&'a str>,
    after: Vec<&'a str>,
}

/// The lines of a hunk that change without unchanged ones among them (`SplitHunk`).
#[derive(Clone, Debug)]
struct SplitHunk<'a> {
    /// The first line before the change, of its context.
    start: isize,
    steps: Vec<Step<'a>>,
    context_before: Vec<&'a str>,
    context_after: Vec<&'a str>,
}

impl<'a> SplitHunk<'a> {
    fn read(hunk: &'a PatchHunk) -> Vec<Self> {
        let first = hunk.before.as_ref().map_or(0, |before| before.start);
        let mut result = Vec::new();
        let mut context_before = Vec::new();
        let (mut index, mut added) = (0, 0);
        while index < hunk.lines.len() {
            let inherited = context_before.len();
            let start = (first + index) as isize - (inherited + added) as isize;
            let (steps, context_after, end) = Self::read_one(&hunk.lines, &mut context_before, index);
            added += steps.iter().map(|step| step.after.len()).sum::<usize>();
            let context_before = std::mem::replace(&mut context_before, context_after.clone());
            if !steps.is_empty() {
                result.push(Self { start, steps, context_before, context_after });
            }
            index = end;
        }
        result
    }

    /// `readOne`: the changes and the context after them, and where that ends.
    fn read_one(lines: &'a [PatchLine], context_before: &mut Vec<&'a str>, start: usize) -> (Vec<Step<'a>>, Vec<&'a str>, usize) {
        let mut rest = lines[start..].iter().peekable();
        while let Some(line) = rest.next_if(|line| line.kind == LineKind::Context) {
            context_before.push(&line.text);
        }
        let adds_first = rest.peek().is_some_and(|line| line.kind == LineKind::Added);
        let mut steps = Vec::new();
        let mut step = Step::default();
        while let Some(line) = rest.next_if(|line| line.kind != LineKind::Context) {
            let adds = line.kind == LineKind::Added;
            let is_new_piece = adds == adds_first && !(if adds { &step.before } else { &step.after }).is_empty();
            if is_new_piece {
                steps.push(std::mem::take(&mut step));
            }
            if adds { &mut step.after } else { &mut step.before }.push(line.text.as_str());
        }
        if !step.before.is_empty() || !step.after.is_empty() {
            steps.push(step);
        }
        let mut context_after = Vec::new();
        while let Some(line) = rest.next_if(|line| line.kind == LineKind::Context) {
            context_after.push(line.text.as_str());
        }
        (steps, context_after, lines.len() - rest.len())
    }

    fn is_insertion(&self) -> bool {
        matches!(self.steps.as_slice(), [step] if step.before.is_empty())
    }

    /// `getAfterAll`.
    fn after(&self) -> Vec<&'a str> {
        self.steps.iter().flat_map(|step| step.after.iter().copied()).collect()
    }

    /// `createWithAllContextCopy`: with the context as a part of what changes.
    fn with_all_context(&self) -> Self {
        let mut steps = self.steps.clone();
        if let Some(first) = steps.first_mut() {
            first.before.splice(0..0, self.context_before.iter().copied());
            first.after.splice(0..0, self.context_before.iter().copied());
        }
        if let Some(last) = steps.last_mut() {
            last.before.extend(&self.context_after);
            last.after.extend(&self.context_after);
        }
        Self { start: self.start, steps, context_before: Vec::new(), context_after: Vec::new() }
    }

    /// Takes the last line of the context before into the first step.
    fn take_line_before(&mut self) -> bool {
        let (Some(line), Some(first)) = (self.context_before.pop(), self.steps.first_mut()) else { return false };
        first.before.insert(0, line);
        first.after.insert(0, line);
        true
    }

    /// Takes the first line of the context after into the last step.
    fn take_line_after(&mut self) -> bool {
        if self.context_after.is_empty() {
            return false;
        }
        let line = self.context_after.remove(0);
        if let Some(last) = self.steps.last_mut() {
            last.before.push(line);
            last.after.push(line);
        }
        true
    }

    /// `complementInsertAndDelete`: a line of context goes with lines that are only added or only removed.
    fn complement_insert_and_delete(&mut self) {
        let is_one_sided = |step: Option<&Step>| step.is_some_and(|step| step.before.is_empty() || step.after.is_empty());
        let (first, last) = (is_one_sided(self.steps.first()), is_one_sided(self.steps.last()));
        if first {
            self.take_line_before();
        }
        if last {
            self.take_line_after();
        }
    }

    /// `complementIfShort`.
    fn complement_if_short(&mut self) -> bool {
        let is_short = matches!(self.steps.as_slice(), [step] if step.before.len() < 2 || step.after.len() < 2);
        is_short && (self.take_line_before() || self.take_line_after())
    }

    /// `cutSameTail`.
    fn cut_same_tail(&mut self) {
        let Some(last) = self.steps.last_mut() else { return };
        // The first line after stays.
        let same = last.before.iter().rev().zip(last.after.iter().skip(1).rev()).take_while(|(before, after)| before == after);
        let same = same.count();
        last.before.truncate(last.before.len() - same);
        last.after.truncate(last.after.len() - same);
    }
}

/// Where to begin looking for a hunk (`FirstLineDescriptor`).
struct FirstLine<'a> {
    line: &'a str,
    /// From the hunk's start.
    offset: usize,
    step: usize,
    offset_in_step: usize,
    is_before: bool,
}

/// `ExactMatchSolver`.
fn exact_first_lines<'a>(hunk: &SplitHunk<'a>) -> Vec<FirstLine<'a>> {
    let Some(first) = hunk.steps.first() else { return Vec::new() };
    let line = |side: &[&'a str], is_before| side.first().map(|line| FirstLine { line, offset: 0, step: 0, offset_in_step: 0, is_before });
    line(&first.before, true).into_iter().chain(line(&first.after, false)).collect()
}

/// `LongTryMismatchSolver`: two lines of each of the first three steps.
fn many_first_lines<'a>(hunk: &SplitHunk<'a>) -> Vec<FirstLine<'a>> {
    let mut result = Vec::new();
    let mut offsets = [0, 0];
    for (step, Step { before, after }) in hunk.steps.iter().enumerate().take(3) {
        for (side, lines) in [before, after].into_iter().enumerate() {
            let first = lines.iter().enumerate().take(2);
            result.extend(first.map(|(index, line)| FirstLine {
                line,
                offset: offsets[side] + index,
                step,
                offset_in_step: index,
                is_before: side == 0,
            }));
            offsets[side] += lines.len();
        }
    }
    result
}

/// A place for a hunk (`Point`), and how well it fits.
#[derive(Clone, Copy)]
struct Place {
    /// The lines from the first to the last one.
    start: isize,
    end: isize,
    /// How many lines are other ones than the hunk's.
    distance: usize,
    context_distance: usize,
    has_applied: bool,
}

impl Place {
    fn common(&self) -> isize {
        self.end - self.start + 1
    }

    /// `idealFound`.
    fn is_ideal(&self) -> bool {
        self.distance == 0 && self.context_distance == 0
    }

    /// `meBetter`.
    fn is_better(&self, other: &Self) -> bool {
        match (self.common() > 1, other.common() > 1) {
            (false, true) => false,
            (true, false) => true,
            _ => {
                self.distance < other.distance
                    || self.distance == 0 && other.distance == 0 && self.context_distance < other.context_distance
            }
        }
    }
}

/// What steps next to each other match (`SequentialStepsChecker`).
struct Checked {
    distance: usize,
    /// How far they reach.
    length: isize,
    has_applied: bool,
}

/// Lines to put in the place of others (`MyAppliedData`).
struct Replacement<'a> {
    /// The last line replaced, the one before the first if there is none.
    end: isize,
    lines: Vec<&'a str>,
    /// Whether the text has had them.
    is_applied: bool,
}

/// `GenericPatchApplier`.
struct Applier<'a> {
    lines: Vec<&'a str>,
    ends_with_newline: bool,
    hunks: &'a [PatchHunk],
    /// By the first line replaced (`myTransformations`).
    replaced: BTreeMap<isize, Replacement<'a>>,
    had_applied: bool,
    /// The hunks without a place (`myNotExact`), and those put before everything (`myNotBound`).
    left: Vec<SplitHunk<'a>>,
    unbound: Vec<SplitHunk<'a>>,
    /// `mySuppressNewLineInEnd`.
    ends_without_newline: bool,
}

impl<'a> Applier<'a> {
    fn new(text: &'a str, hunks: &'a [PatchHunk]) -> Self {
        let (lines, no_newline) = lines(text);
        Self {
            ends_with_newline: !lines.is_empty() && !no_newline,
            lines,
            hunks,
            replaced: BTreeMap::new(),
            had_applied: false,
            left: Vec::new(),
            unbound: Vec::new(),
            ends_without_newline: hunks.last().and_then(|hunk| hunk.lines.last()).is_some_and(|line| line.no_newline),
        }
    }

    fn result(&self) -> Applied {
        Applied { text: self.text(), status: self.status() }
    }

    fn line(&self, index: isize) -> Option<&'a str> {
        self.lines.get(usize::try_from(index).ok()?).copied()
    }

    fn last_line(&self) -> isize {
        self.lines.len() as isize - 1
    }

    /// Finds a place for each hunk: where it was, then wherever its context is, then without all of that.
    fn execute(&mut self) -> bool {
        for hunk in self.hunks.iter().flat_map(SplitHunk::read) {
            if !self.fits_exactly(&hunk) {
                self.left.push(hunk);
            }
        }
        for hunk in std::mem::take(&mut self.left) {
            let copy = hunk.with_all_context();
            if copy.is_insertion() || !self.find_place(&copy, &exact_first_lines(&copy), false, Some(&hunk)) {
                self.left.push(hunk);
            }
        }
        for original in std::mem::take(&mut self.left) {
            let mut hunk = original.clone();
            hunk.complement_insert_and_delete();
            if hunk.is_insertion() || !self.find_place(&hunk, &exact_first_lines(&hunk), false, Some(&original)) {
                self.left.push(hunk);
            }
        }
        self.left.is_empty()
    }

    /// `trySolveSomehow`: puts the rest where a part of it fits, or before everything.
    fn solve_somehow(&mut self) {
        for mut hunk in std::mem::take(&mut self.left) {
            hunk.cut_same_tail();
            let is_placed = self.find_place(&hunk, &many_first_lines(&hunk), true, None)
                || hunk.complement_if_short() && self.find_place(&hunk, &many_first_lines(&hunk), true, None);
            if !is_placed {
                self.unbound.push(hunk);
            }
        }
        self.unbound.sort_by_key(|hunk| hunk.start);
    }

    /// `testForExactMatch`: whether the hunk with its context is where it was.
    fn fits_exactly(&mut self, original: &SplitHunk<'a>) -> bool {
        let hunk = original.with_all_context();
        if hunk.is_insertion() {
            let is_empty = matches!(self.lines.as_slice(), [] | [_]) && self.lines.iter().all(|line| line.trim().is_empty());
            if is_empty {
                self.unbound.push(hunk);
            }
            return is_empty;
        }
        let (mut length, mut has_applied) = (0, false);
        for step in &hunk.steps {
            if self.line(hunk.start).is_none() {
                return false;
            }
            // Only the last one can be so.
            if step.before.is_empty() {
                continue;
            }
            let at = hunk.start + length;
            length += if self.distance(at, &step.before) == 0 {
                step.before.len() as isize
            } else if self.distance(at, &step.after) == 0 {
                has_applied = true;
                step.after.len() as isize
            } else {
                return false;
            };
        }
        self.replace(hunk.start, hunk.start + length - 1, Some(original), hunk.after(), has_applied);
        true
    }

    /// `testForPartialContextMatch`: looks for the best place, near where the hunk was first.
    fn find_place(
        &mut self,
        hunk: &SplitHunk<'a>,
        first_lines: &[FirstLine],
        may_mismatch: bool,
        original: Option<&SplitHunk<'a>>,
    ) -> bool {
        if hunk.is_insertion() {
            return false;
        }
        let mut best: Option<Place> = None;
        'search: for first in first_lines {
            for line in self.matching_lines(first.line, hunk.start + first.offset as isize) {
                if best.is_some_and(|best| best.is_ideal()) {
                    break 'search;
                }
                let place = self.place_at(line, first, hunk);
                // `pointCanBeUsed`.
                let is_free = !self.replaced.range(place.start..).next().is_some_and(|(start, next)| *start <= next.end.min(place.end));
                if is_free && best.is_none_or(|best| place.is_better(&best)) {
                    best = Some(place);
                }
            }
        }
        let Some(place) = best else { return false };
        if !may_mismatch {
            let context = hunk.context_before.len() + hunk.context_after.len();
            if place.distance > 0 || place.common() < 2 && context == place.context_distance {
                return false;
            }
        }
        self.replace(place.start, place.end, original, hunk.after(), place.has_applied);
        true
    }

    /// What of the hunk fits if one of its lines is `line`.
    fn place_at(&self, line: isize, first: &FirstLine, hunk: &SplitHunk) -> Place {
        // `checkFragmented`.
        let step = &hunk.steps[first.step];
        let (start, end) = (if first.is_before { &step.before } else { &step.after }).split_at(first.offset_in_step);
        let (distance_before, distance_after) = (self.distance_back(line - 1, start), self.distance(line, end));
        let mut place = Place {
            start: line - (start.len() - distance_before) as isize,
            end: line + (end.len() - distance_after) as isize - 1,
            distance: distance_before + distance_after,
            context_distance: 0,
            has_applied: !first.is_before,
        };
        if first.step > 0 && distance_before == 0 {
            let checked = self.check_steps(line - first.offset_in_step as isize - 1, hunk.steps[..first.step].iter().rev());
            place.has_applied |= checked.has_applied;
            // It looks forward from there too: IntelliJ's slip.
            place.start += checked.length;
            place.distance += checked.distance;
        }
        if first.step + 1 < hunk.steps.len() && distance_after == 0 {
            let checked = self.check_steps(place.end + 1, hunk.steps[first.step + 1..].iter());
            place.has_applied |= checked.has_applied;
            place.end += checked.length;
            place.distance += checked.distance;
        }
        if place.distance == 0 || place.common() < 2 {
            place.context_distance =
                self.distance_back(place.start - 1, &hunk.context_before) + self.distance(place.end + 1, &hunk.context_after);
        }
        place
    }

    /// `SequentialStepsChecker.go`.
    fn check_steps<'s>(&self, start: isize, steps: impl Iterator<Item = &'s Step<'s>>) -> Checked {
        let mut checked = Checked { distance: 0, length: 0, has_applied: false };
        for step in steps {
            if checked.distance > 0 {
                checked.distance += step.before.len();
            } else if !step.before.is_empty() {
                let (distance, is_before) = self.closer_side(start + checked.length, step);
                let side = if is_before { &step.before } else { &step.after };
                checked.distance = distance;
                checked.length += (side.len() - distance) as isize;
                checked.has_applied = !is_before;
            }
        }
        checked
    }

    /// `FragmentMatcher.find`: how much of the lines differ from the side that is closer, and whether that is the one before.
    fn closer_side(&self, at: isize, step: &Step) -> (usize, bool) {
        let (before, after) = (self.distance(at, &step.before), self.distance(at, &step.after));
        let (common_before, common_after) = (step.before.len() - before, step.after.len() - after);
        let is_before = if common_before > 0 && common_after > 0 {
            // One line tells little.
            if common_before == 1 && step.before.len() == 1 && common_after > 1 {
                false
            } else if common_after == 1 && step.after.len() == 1 && common_before > 1 {
                true
            } else {
                common_before >= common_after
            }
        } else {
            common_after == 0
        };
        if is_before { (before, true) } else { (after, false) }
    }

    /// How many of the lines aren't those from `start` on, from the first other one.
    fn distance(&self, start: isize, lines: &[&str]) -> usize {
        lines.len() - lines.iter().zip(start..).take_while(|(line, index)| self.line(*index) == Some(**line)).count()
    }

    /// The same up to `end`, back from there.
    fn distance_back(&self, end: isize, lines: &[&str]) -> usize {
        let own = (0..=end).rev().map(|index| self.line(index));
        lines.len() - lines.iter().rev().zip(own).take_while(|(line, own)| *own == Some(**line)).count()
    }

    /// `getMatchingIterator`: where the line is that nothing replaces yet, from `start` down, then up.
    fn matching_lines(&self, line: &str, start: isize) -> impl Iterator<Item = isize> {
        let count = self.lines.len() as isize;
        let down = start.max(0)..count.min(start + MAX_WALK);
        // Nothing is looked at if the text ends before the place.
        let up = if start <= count { (start - MAX_WALK).max(0)..start.max(0) } else { 0..0 };
        down.chain(up.rev()).filter(move |index| self.line(*index) == Some(line) && !self.is_replaced(*index))
    }

    /// `isSeized`.
    fn is_replaced(&self, line: isize) -> bool {
        self.replaced.range(..=line).next_back().is_some_and(|(_, replaced)| line <= replaced.end)
    }

    /// `putCutIntoTransformations`: has `lines` replace those from `start` to `end`, without what stays the same at both ends.
    fn replace(&mut self, start: isize, end: isize, original: Option<&SplitHunk>, lines: Vec<&'a str>, is_applied: bool) {
        // The last line can differ by its line break only.
        let changes_last =
            end == self.last_line() && original.is_some_and(|hunk| hunk.context_after.is_empty() && !hunk.after().is_empty());
        // `i` and `endSize`: what is left without the same lines at the end, but the first.
        let (mut last, mut kept) = (end, lines.len());
        while !changes_last && last > start && kept > 0 && self.line(last) == Some(lines[kept - 1]) {
            last -= 1;
            kept -= 1;
        }
        // `j` and `cntStart`.
        let (mut first, mut skipped) = (start, 0);
        let most = lines.len() - usize::from(changes_last);
        while kept > 0 && first < end && skipped < most && self.line(first) == Some(lines[skipped]) {
            first += 1;
            skipped += 1;
        }
        let (range, lines) = if first == start && last == end {
            ((start, end), lines)
        } else if skipped >= kept {
            if lines.len() as isize == end - start + 1 {
                self.had_applied = is_applied;
                return;
            }
            ((first, last + (skipped - kept) as isize), Vec::new())
        } else if last < first {
            ((last, last), lines[skipped - (first - last) as usize..kept].to_vec())
        } else {
            ((first, last), lines[skipped..kept].to_vec())
        };
        match self.replaced.entry(range.0) {
            // The key of a `TreeMap` stays.
            Entry::Occupied(mut entry) => *entry.get_mut() = Replacement { end: entry.get().end, lines, is_applied },
            Entry::Vacant(entry) => {
                entry.insert(Replacement { end: range.1, lines, is_applied });
            }
        }
    }

    /// `getStatus`.
    fn status(&self) -> ApplyStatus {
        if !self.left.is_empty() {
            return ApplyStatus::Failure;
        }
        let has_applied = self.had_applied || self.replaced.values().any(|replaced| replaced.is_applied);
        let has_new = self.replaced.values().any(|replaced| !replaced.is_applied);
        match (has_applied, has_new) {
            (true, false) => ApplyStatus::AlreadyApplied,
            (true, true) => ApplyStatus::Partial,
            (false, _) => ApplyStatus::Success,
        }
    }

    /// `getAfter`.
    fn text(&self) -> String {
        let mut text = String::new();
        let mut put = |lines: &[&str], has_newline: bool| {
            text.push_str(&lines.join("\n"));
            if !lines.is_empty() && has_newline {
                text.push('\n');
            }
        };
        for hunk in &self.unbound {
            put(&hunk.after(), true);
        }
        let kept = |start: isize, end: isize| self.lines.get(start as usize..(end + 1).max(0) as usize).unwrap_or_default();
        let mut done = 0;
        for (index, (start, replaced)) in self.replaced.iter().enumerate() {
            if index > 0 && done > self.last_line() {
                break;
            }
            put(kept(done, start - 1), start - 1 != self.last_line() || self.ends_with_newline);
            put(&replaced.lines, replaced.end != self.last_line() || !self.ends_without_newline);
            done = replaced.end + 1;
        }
        put(kept(done, self.last_line()), self.ends_with_newline);
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hunk of lines that begin with a blank, `-` or `+`; `\` after them is for no line break.
    fn hunk(before: std::ops::Range<usize>, after: std::ops::Range<usize>, lines: &str) -> PatchHunk {
        let line = |line: &str| {
            let kind = match line.as_bytes()[0] {
                b'-' => LineKind::Removed,
                b'+' => LineKind::Added,
                _ => LineKind::Context,
            };
            let text = line[1..].trim_end_matches('\\');
            PatchLine { kind, text: text.to_owned(), no_newline: line.ends_with('\\') }
        };
        PatchHunk { before: Some(before), after: Some(after), lines: lines.split('|').map(line).collect() }
    }

    #[track_caller]
    fn check(text: &str, lines: &str, patched: &str, status: ApplyStatus) {
        check_hunk(text, hunk(1..8, 1..8, lines), patched, status);
    }

    #[track_caller]
    fn check_hunk(text: &str, hunk: PatchHunk, patched: &str, status: ApplyStatus) {
        assert_eq!(apply(text, &[hunk]), Some(Applied { text: patched.to_owned(), status }));
    }

    #[track_caller]
    fn check_somehow(text: &str, lines: &str, patched: &str, status: ApplyStatus) {
        let hunks = [hunk(1..8, 1..8, lines)];
        assert_eq!(apply(text, &hunks), None);
        assert_eq!(apply_somehow(text, &hunks), (Applied { text: patched.to_owned(), status }, true));
    }

    use ApplyStatus::{AlreadyApplied, Failure, Partial, Success};

    #[test]
    fn finds_the_places_of_hunks() {
        check("0\nmmm\n2\n3\n4\n7\n8\n11\naaa", " 1| 2|-3|-4|+5|+6|-7|-8|+9|+10| 11| 12", "0\nmmm\n2\n5\n6\n9\n10\n11\naaa", Success);
        let exchanged = " 1|-2|-3|+2a|+3a| 4| 5|-6|-7|+6a|+7a| 8| 9| 10";
        check("5\n6\n7\n8\n1\n2\n3\n4\n9\nextra line", exchanged, "5\n6a\n7a\n8\n1\n2a\n3a\n4\n9\nextra line", Success);
        // The one with the better context.
        let lines = " 1| 2|-3|-4|-5|+a|+b| 11| 12";
        let text = "0\n0\n0\n3\n4\n5\n\n\n5454\n5345\n2\n3\n4\n5\n543543";
        check(text, lines, "0\n0\n0\n3\n4\n5\n\n\n5454\n5345\n2\na\nb\n543543", Success);
        let text = "0\n0\n0\n3\n4\n5\n\n\n5454\n5345\n3\n4\n5\n11\n543543";
        check(text, " 1| 2|-3|-4|-5|+a|+b| 11| 543543", "0\n0\n0\n3\n4\n5\n\n\n5454\n5345\na\nb\n11\n543543", Success);
        let text = "0\n0\n0\n2\n3\n4\n5\n\n\n5454\n5345\n2\n3\n4\n5\n11\n543543";
        check(text, lines, "0\n0\n0\n2\n3\n4\n5\n\n\n5454\n5345\n2\na\nb\n11\n543543", Success);
        let (short, long) = ("sdsad\nsdsad\n1c\n2c\n3c\n2r\n8\n9\n10\n", "sdsad\nsdsad\n1c\n2c\n3c\n2r\n3a\n3c\n2r\n8\n9\n10\n");
        check(short, " 1c| 2c| 3c|-2r|+2r|+3a|+3c|+2r| 8| 9| 10", long, Success);
        check(long, " 1c| 2c| 3c|+2r|-2r|-3a|-3c|-2r| 8| 9| 10", short, Success);
        // Before where it was.
        let moved = hunk(2..9, 2..12, " c2| c2| c3|+a1| c4|+a2|+a3| | c5| c6");
        let text = "c2\nc2\nc3\nc4\n\nc5\nc6\nw\nw\n\nAn\nw\n\n\n";
        check_hunk(text, moved, "c2\nc2\nc3\na1\nc4\na2\na3\n\nc5\nc6\nw\nw\n\nAn\nw\n\n\n", Success);
    }

    #[test]
    fn keeps_or_changes_the_last_line_break() {
        check_hunk("1\n2\n", hunk(1..2, 1..3, "+| 1| 2"), "\n1\n2\n", Success);
        check_hunk("1\n2\n", hunk(0..2, 0..2, " 1|-2|+2\\"), "1\n2", Success);
        check_hunk("1\n2", hunk(0..2, 0..2, " 1|+2|-2\\"), "1\n2\n", Success);
        check_hunk("x\n", hunk(0..1, 0..3, "+y| x|+z\\"), "y\nx\nz", Success);
        check_hunk("X\n\nY\nZ\n", hunk(0..4, 0..7, " X| |+| Y|+a|+b| Z"), "X\n\n\nY\na\nb\nZ\n", Success);
        check_hunk("0\n1\n2\n", hunk(1..3, 1..4, " 0|+| 1| 2"), "0\n\n1\n2\n", Success);
        // It is put before everything, where there is no last line.
        check("", "+5\\", "5\n", Success);
    }

    #[test]
    fn puts_what_has_no_place_somewhere() {
        let text = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\n3\n4\n9\n8\n11\naaa";
        let without = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\n9\n8\n11\naaa";
        let with = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\n3\n4\n5\n9\n8\n11\naaa";
        check_somehow(text, " 1| 2|-3|-4|-5| 11| 12", without, Success);
        check_somehow(without, " 1| 2|+3|+4|+5| 11| 12", with, Success);
        check_somehow(text, " 1| 2|+3|+4|+5| 11| 12", with, AlreadyApplied);
        let changed = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\na\nb\n9\n8\n11\naaa";
        check_somehow(text, " 1| 2|-3|-4|-5|+a|+b| 11| 12", changed, Success);
        let has_all = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\na\nb\nc\n9\n8\n11\naaa";
        check_somehow(&has_all.replace("b\nc\n", ""), " 1| 2|-3|-4|-5|+a|+b|+c| 11| 12", has_all, AlreadyApplied);

        let steps = " 1| 2|--1|+-1a|--2|+-2a|--3|+-3a|+-3b|--4|+-4a|+-4b| 11| 12";
        let start = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\n-1\n4\n9\n8\n11\naaa\n2\n";
        let patched = format!("{start}-1a\n-2a\n-3a\n-3b\n-4a\n-4b\n");
        check_somehow(&format!("{start}-1\n-2\n-3"), steps, &patched, Success);
        check_somehow(&format!("{start}-2\n-3"), steps, &patched, Success);
        let steps = " 1| 2|--1|--1*|+-1a|+-1a*|--2|--2|+-2a|--3|+-3a|+-3b|--4|+-4a|+-4b| 11| 12";
        let start = "0\nmmm\nfjsfsd\nqwhduhqwude\n\n2\n-1\n-1*\n4\n9\n8\n11\naaa\n2\n";
        let patched = format!("{start}-1a\n-1a*\n-2a\n-3a\n-3b\n-4a\n-4b\n");
        check_somehow(&format!("{start}-2\n-3\n-4"), steps, &patched, Success);

        let lines = " 1| 2|-3|-3|-3|-3|-3|+5|+6| 11| 12";
        check_somehow("0\nmmm\n2\n4\n7\n8\n11\naaa\n3\n3", lines, "0\nmmm\n2\n4\n7\n8\n11\naaa\n5\n6\n", Success);
        let lines = " 1| 2|-3=|-3-|-3|-3|-3|+5|+6| 11| 12";
        check_somehow("3-\n0\nmmm\n2\n4\n7\n8\n11\naaa", lines, "5\n6\n0\nmmm\n2\n4\n7\n8\n11\naaa", Success);
        check_somehow("7\n8\n5\n", "+5\\", "5\n7\n8\n5\n", Success);
        check_somehow("1\n2\n3=*7\n11\n12", " 1| 2|-3=|+5| 11| 12", "1\n2\n5\n3=*7\n11\n12", Success);
    }

    #[test]
    fn replaces_only_the_lines_that_differ() {
        let text: String = (1..=20).map(|line| format!("{line}\n")).collect();
        let replaced = |start, end, lines: &[&'static str]| {
            let mut applier = Applier::new(&text, &[]);
            applier.replace(start, end, None, lines.to_vec(), true);
            assert_eq!(applier.status(), AlreadyApplied);
            applier.replaced.iter().map(|(start, replaced)| (*start, replaced.end, replaced.lines.join(" "))).collect::<Vec<_>>()
        };
        assert_eq!(replaced(4, 6, &["5", "6", "7"]), []);
        assert_eq!(replaced(4, 6, &["5", "6", "ins", "7"]), [(5, 5, "6 ins".to_owned())]);
        assert_eq!(replaced(4, 6, &["ins", "5", "6", "7"]), [(4, 4, "ins 5".to_owned())]);
        assert_eq!(replaced(4, 6, &["5", "6", "7", "ins"]), [(6, 6, "7 ins".to_owned())]);
        assert_eq!(replaced(4, 6, &["5", "7"]), [(5, 5, String::new())]);
        assert_eq!(replaced(4, 7, &["5", "6"]), [(6, 7, String::new())]);
        assert_eq!(replaced(3, 6, &["6", "7"]), [(3, 4, String::new())]);
    }

    #[test]
    fn splits_hunks_at_unchanged_lines() {
        let starts = |hunk: &PatchHunk| SplitHunk::read(hunk).iter().map(|hunk| hunk.start).collect::<Vec<_>>();
        assert_eq!(starts(&hunk(1..4, 1..5, "+5| 7|-8|+11| 9| 12")), [1, 1]);
        assert_eq!(starts(&hunk(1..2, 1..1, " 1|-2")), [1]);
        assert_eq!(starts(&hunk(3..12, 2..11, " 1| 2|-3|-4|+5|+6| 7|-8| 9|-10|+11| 12|+13| 14| 15")), [3, 7, 9, 11]);
    }

    #[test]
    fn tells_what_the_text_has() {
        let hunks = hunk(2..12, 2..12, " 1| 2|-3|-4|+5|+6| 7|-8| 9|-10|+11| 12|+13|+13| 14| 15");
        for text in ["1\n2\n5\n6\n7\n9\n11\n12\n13\n13\n14\n", "f\nd\n1768678\n2\n5\n6\n7\n9\n11\n12\n13\n13\n14\n"] {
            check_hunk(text, hunks.clone(), text, AlreadyApplied);
        }
        // Its first change only.
        let partly = "1\n2\n5\n6\n7\n8\n9\n10\n12\n14\n";
        check_hunk(partly, hunks.clone(), "1\n2\n5\n6\n7\n9\n11\n12\n13\n13\n14\n", Partial);
        assert_eq!(apply("other\nlines\n", &[hunks]), None);
    }

    #[test]
    fn joins_what_came_of_several() {
        use ApplyStatus::{Aborted, Skipped};
        let ordered = [Skipped, Success, AlreadyApplied, Partial, Failure, Aborted];
        for (index, first) in ordered.into_iter().enumerate() {
            for (other, second) in ordered.into_iter().enumerate() {
                let mixes = [index.min(other), index.max(other)] == [1, 2];
                assert_eq!(first.and(second), if mixes { Partial } else { ordered[index.max(other)] });
            }
        }
    }
}
