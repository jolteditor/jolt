// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/diff/comparison/ByLineRt.kt
// - platform/util/diff/src/com/intellij/diff/comparison/ChunkOptimizer.kt (LineChunkOptimizer)
// - platform/util/diff/src/com/intellij/diff/comparison/ChangeCorrector.kt (SmartLineChangeCorrector)

//! Comparing texts line by line (`ByLineRt`): the lines with more than a few non-space characters
//! first, whitespace ignored, then the rest, and the matches corrected by the policy.

use std::hash::{Hash, Hasher};

use crate::chunk_optimizer::{Side, optimize};
use crate::iterable::{ChangeBuilder, DiffIterable, DiffTooBig, ExpandChangeBuilder, Range, diff};
use crate::trim::{ComparisonPolicy, expand_by, is_equals, is_space_enter_or_tab, policy_key};

/// `DiffConfig.UNIMPORTANT_LINE_CHAR_COUNT`: a line with no more non-space characters is
/// "unimportant".
const UNIMPORTANT_LINE_CHAR_COUNT: usize = 3;

/// `ByLineRt.Line`: a line's content, equal to another by the policy.
#[derive(Debug, Clone)]
pub(crate) struct Line<'a> {
    pub content: &'a [u16],
    pub policy: ComparisonPolicy,
    key: Vec<u16>,
    pub non_space_chars: usize,
}

impl<'a> Line<'a> {
    fn new(content: &'a [u16], policy: ComparisonPolicy) -> Self {
        Self {
            content,
            policy,
            key: policy_key(content, policy),
            non_space_chars: content.iter().filter(|&&c| !is_space_enter_or_tab(c)).count(),
        }
    }
}

impl PartialEq for Line<'_> {
    fn eq(&self, other: &Self) -> bool {
        assert_eq!(self.policy, other.policy);
        self.key == other.key
    }
}

impl Eq for Line<'_> {}

impl Hash for Line<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

/// `ByLineRt.compare`: the lines' changes by the policy.
pub fn compare(lines1: &[&[u16]], lines2: &[&[u16]], policy: ComparisonPolicy) -> Result<DiffIterable, DiffTooBig> {
    let lines1: Vec<Line> = lines1.iter().map(|line| Line::new(line, policy)).collect();
    let lines2: Vec<Line> = lines2.iter().map(|line| Line::new(line, policy)).collect();
    do_compare(&lines1, &lines2, policy)
}

fn do_compare(lines1: &[Line], lines2: &[Line], policy: ComparisonPolicy) -> Result<DiffIterable, DiffTooBig> {
    if policy == ComparisonPolicy::IgnoreWhitespaces {
        let changes = compare_smart(lines1, lines2)?;
        let changes = optimize_line_chunks(lines1, lines2, &changes);
        return Ok(expand_ranges(lines1, lines2, &changes));
    }
    let iw_lines1 = convert_mode(lines1, ComparisonPolicy::IgnoreWhitespaces);
    let iw_lines2 = convert_mode(lines2, ComparisonPolicy::IgnoreWhitespaces);
    let iw_changes = compare_smart(&iw_lines1, &iw_lines2)?;
    let iw_changes = optimize_line_chunks(lines1, lines2, &iw_changes);
    Ok(correct_changes_second_step(lines1, lines2, &iw_changes))
}

/// `correctChangesSecondStep`: lines matched ignoring whitespace and equal by the policy stay
/// matched; of a run of lines matched but unequal, the equal ones are matched up again,
/// maximising the equal pairs.
fn correct_changes_second_step(lines1: &[Line], lines2: &[Line], changes: &DiffIterable) -> DiffIterable {
    struct State<'b, 'a> {
        lines1: &'b [Line<'a>],
        lines2: &'b [Line<'a>],
        builder: ExpandChangeBuilder<'b, Line<'a>>,
        sample: Option<&'a [u16]>,
        last1: usize,
        last2: usize,
    }

    impl State<'_, '_> {
        fn flush(&mut self, line1: usize, line2: usize) {
            let Some(sample) = self.sample else { return };
            let start1 = self.last1.max(self.builder.index1());
            let start2 = self.last2.max(self.builder.index2());
            let mut sub_lines1 = Vec::new();
            let mut sub_lines2 = Vec::new();
            for i in start1..line1 {
                if is_equals(sample, self.lines1[i].content, ComparisonPolicy::IgnoreWhitespaces) {
                    sub_lines1.push(i);
                    self.last1 = i + 1;
                }
            }
            for i in start2..line2 {
                if is_equals(sample, self.lines2[i].content, ComparisonPolicy::IgnoreWhitespaces) {
                    sub_lines2.push(i);
                    self.last2 = i + 1;
                }
            }
            assert!(!sub_lines1.is_empty() && !sub_lines2.is_empty());
            self.align_exact_matching(&sub_lines1, &sub_lines2);
            self.sample = None;
        }

        fn align_exact_matching(&mut self, sub_lines1: &[usize], sub_lines2: &[usize]) {
            let n = sub_lines1.len().max(sub_lines2.len());
            // A brute-force search (C_n_k), limited to ~250 cases; nothing to do for equal counts.
            let skip_aligning = n > 10 || sub_lines1.len() == sub_lines2.len();
            if skip_aligning {
                for i in 0..sub_lines1.len().min(sub_lines2.len()) {
                    let (index1, index2) = (sub_lines1[i], sub_lines2[i]);
                    if self.lines1[index1] == self.lines2[index2] {
                        self.builder.mark_equal_one(index1, index2);
                    }
                }
                return;
            }
            if sub_lines1.len() < sub_lines2.len() {
                let matching = best_matching_alignment(sub_lines1, sub_lines2, self.lines1, self.lines2);
                for i in 0..sub_lines1.len() {
                    let (index1, index2) = (sub_lines1[i], sub_lines2[matching[i]]);
                    if self.lines1[index1] == self.lines2[index2] {
                        self.builder.mark_equal_one(index1, index2);
                    }
                }
            } else {
                let matching = best_matching_alignment(sub_lines2, sub_lines1, self.lines2, self.lines1);
                for i in 0..sub_lines2.len() {
                    let (index1, index2) = (sub_lines1[matching[i]], sub_lines2[i]);
                    if self.lines1[index1] == self.lines2[index2] {
                        self.builder.mark_equal_one(index1, index2);
                    }
                }
            }
        }
    }

    let mut state = State { lines1, lines2, builder: ExpandChangeBuilder::new(lines1, lines2), sample: None, last1: 0, last2: 0 };
    for range in changes.unchanged() {
        for i in 0..range.end1 - range.start1 {
            let (index1, index2) = (range.start1 + i, range.start2 + i);
            let (line1, line2) = (&lines1[index1], &lines2[index2]);
            let same_sample = state.sample.is_some_and(|sample| is_equals(sample, line1.content, ComparisonPolicy::IgnoreWhitespaces));
            if !same_sample {
                state.flush(index1, index2);
                if line1 == line2 {
                    state.builder.mark_equal_one(index1, index2);
                } else {
                    state.sample = Some(line1.content);
                }
            }
        }
    }
    state.flush(changes.length1, changes.length2);
    state.builder.finish()
}

/// `getBestMatchingAlignment`: of the ways to pair each of `sub_lines1` with a distinct later
/// line of `sub_lines2`, in order, the first with the most equal pairs.
fn best_matching_alignment(sub_lines1: &[usize], sub_lines2: &[usize], lines1: &[Line], lines2: &[Line]) -> Vec<usize> {
    assert!(sub_lines1.len() < sub_lines2.len());
    let size = sub_lines1.len();
    let mut comb = vec![0; size];
    let mut best: Vec<usize> = (0..size).collect();
    let mut best_weight = 0;

    fn combinations(start: usize, n: usize, k: usize, size: usize, comb: &mut Vec<usize>, visit: &mut dyn FnMut(&[usize])) {
        if k == size {
            visit(comb);
            return;
        }
        for i in start..=n {
            comb[k] = i;
            combinations(i + 1, n, k + 1, size, comb, visit);
        }
    }

    combinations(0, sub_lines2.len() - 1, 0, size, &mut comb, &mut |comb| {
        let weight = (0..size).filter(|&i| lines1[sub_lines1[i]] == lines2[sub_lines2[comb[i]]]).count();
        if weight > best_weight {
            best_weight = weight;
            best.copy_from_slice(comb);
        }
    });
    best
}

/// `LineChunkOptimizer`: insertions and deletions moved to sit against an empty (or
/// "unimportant") line, in the unchanged lines or at the change's own edge.
fn optimize_line_chunks(lines1: &[Line], lines2: &[Line], iterable: &DiffIterable) -> DiffIterable {
    let get_shift = |touch_side: Side, equal_forward: usize, equal_backward: usize, range1: Range, range2: Range| -> isize {
        [0, UNIMPORTANT_LINE_CHAR_COUNT]
            .into_iter()
            .find_map(|threshold| {
                unchanged_boundary_shift(lines1, lines2, touch_side, equal_forward, equal_backward, range2, threshold).or_else(|| {
                    changed_boundary_shift(lines1, lines2, touch_side, equal_forward, equal_backward, range1, range2, threshold)
                })
            })
            .unwrap_or(0)
    };
    optimize(lines1.len(), lines2.len(), iterable, |i1, i2| lines1[i1] == lines2[i2], get_shift)
}

/// `getUnchangedBoundaryShift`: an empty line in the unchanged lines, which the insertion or
/// deletion should go right before or after.
fn unchanged_boundary_shift(
    lines1: &[Line],
    lines2: &[Line],
    touch_side: Side,
    equal_forward: usize,
    equal_backward: usize,
    range2: Range,
    threshold: usize,
) -> Option<isize> {
    let touch_lines = touch_side.select(lines1, lines2);
    let touch_start = touch_side.select(range2.start1, range2.start2);
    let forward = next_unimportant_line(touch_lines, touch_start as isize, equal_forward + 1, threshold);
    let backward = prev_unimportant_line(touch_lines, touch_start as isize - 1, equal_backward + 1, threshold);
    shift_of(forward, backward)
}

/// `getChangedBoundaryShift`: an empty line in the changed lines, which the insertion or
/// deletion should start or end with.
#[allow(clippy::too_many_arguments)]
fn changed_boundary_shift(
    lines1: &[Line],
    lines2: &[Line],
    touch_side: Side,
    equal_forward: usize,
    equal_backward: usize,
    range1: Range,
    range2: Range,
    threshold: usize,
) -> Option<isize> {
    let non_touch = touch_side.other();
    let non_touch_lines = non_touch.select(lines1, lines2);
    let change_start = non_touch.select(range1.end1, range1.end2);
    let change_end = non_touch.select(range2.start1, range2.start2);
    let forward = next_unimportant_line(non_touch_lines, change_start as isize, equal_forward + 1, threshold);
    let backward = prev_unimportant_line(non_touch_lines, change_end as isize - 1, equal_backward + 1, threshold);
    shift_of(forward, backward)
}

fn next_unimportant_line(lines: &[Line], offset: isize, count: usize, threshold: usize) -> isize {
    (0..count).find(|&i| lines[(offset + i as isize) as usize].non_space_chars <= threshold).map_or(-1, |i| i as isize)
}

fn prev_unimportant_line(lines: &[Line], offset: isize, count: usize, threshold: usize) -> isize {
    (0..count).find(|&i| lines[(offset - i as isize) as usize].non_space_chars <= threshold).map_or(-1, |i| i as isize)
}

fn shift_of(forward: isize, backward: isize) -> Option<isize> {
    if forward == -1 && backward == -1 {
        return None;
    }
    if forward == 0 || backward == 0 {
        return Some(0);
    }
    Some(if forward != -1 { forward } else { -backward })
}

/// `compareSmart`: the lines with more than a few non-space characters compared first, then the
/// gaps between their matches (`SmartLineChangeCorrector`).
fn compare_smart(lines1: &[Line], lines2: &[Line]) -> Result<DiffIterable, DiffTooBig> {
    let (big1, indexes1) = big_lines(lines1);
    let (big2, indexes2) = big_lines(lines2);
    let changes = diff(&big1, &big2)?;

    let mut builder = ChangeBuilder::new(lines1.len(), lines2.len());
    let match_gap = |builder: &mut ChangeBuilder, start1: usize, end1: usize, start2: usize, end2: usize| -> Result<(), DiffTooBig> {
        let expand = expand_by(start1, start2, end1, end2, |i1, i2| lines1[i1] == lines2[i2]);
        let inner = diff(&lines1[expand.start1..expand.end1], &lines2[expand.start2..expand.end2])?;
        builder.mark_equal(start1, start2, expand.start1, expand.start2);
        for chunk in inner.unchanged() {
            builder.mark_equal_count(expand.start1 + chunk.start1, expand.start2 + chunk.start2, chunk.end1 - chunk.start1);
        }
        builder.mark_equal(expand.end1, expand.end2, end1, end2);
        Ok(())
    };
    let (mut last1, mut last2) = (0, 0);
    for ch in changes.unchanged() {
        for i in 0..ch.end1 - ch.start1 {
            let (start1, start2) = (indexes1[ch.start1 + i], indexes2[ch.start2 + i]);
            match_gap(&mut builder, last1, start1, last2, start2)?;
            builder.mark_equal(start1, start2, start1 + 1, start2 + 1);
            last1 = start1 + 1;
            last2 = start2 + 1;
        }
    }
    match_gap(&mut builder, last1, lines1.len(), last2, lines2.len())?;
    Ok(builder.finish())
}

fn big_lines<'a>(lines: &[Line<'a>]) -> (Vec<Line<'a>>, Vec<usize>) {
    let mut big = Vec::new();
    let mut indexes = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.non_space_chars > UNIMPORTANT_LINE_CHAR_COUNT {
            big.push(line.clone());
            indexes.push(i);
        }
    }
    (big, indexes)
}

fn expand_ranges(lines1: &[Line], lines2: &[Line], iterable: &DiffIterable) -> DiffIterable {
    let changes = iterable
        .changes()
        .iter()
        .map(|ch| expand_by(ch.start1, ch.start2, ch.end1, ch.end2, |i1, i2| lines1[i1] == lines2[i2]))
        .filter(|range| !range.is_empty())
        .collect();
    DiffIterable::create(changes, lines1.len(), lines2.len())
}

fn convert_mode<'a>(original: &[Line<'a>], policy: ComparisonPolicy) -> Vec<Line<'a>> {
    original.iter().map(|line| if line.policy != policy { Line::new(line.content, policy) } else { line.clone() }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Vec<u16>> {
        text.split('\n').map(|line| line.encode_utf16().collect()).collect()
    }

    fn changes(a: &str, b: &str, policy: ComparisonPolicy) -> Vec<Range> {
        let (l1, l2) = (lines(a), lines(b));
        let r1: Vec<&[u16]> = l1.iter().map(Vec::as_slice).collect();
        let r2: Vec<&[u16]> = l2.iter().map(Vec::as_slice).collect();
        compare(&r1, &r2, policy).unwrap().changes().to_vec()
    }

    #[test]
    fn compares_lines() {
        assert_eq!(changes("a\nb\nc", "a\nx\nc", ComparisonPolicy::Default), vec![Range::new(1, 2, 1, 2)]);
        assert_eq!(changes("a\n b\nc", "a\nb\nc", ComparisonPolicy::Default), vec![Range::new(1, 2, 1, 2)]);
        assert!(changes("a\n b\nc", "a\nb\nc", ComparisonPolicy::IgnoreWhitespaces).is_empty());
        assert!(changes("a\n b \nc", "a\nb\nc", ComparisonPolicy::TrimWhitespaces).is_empty());
    }

    #[test]
    fn puts_an_insertion_against_an_empty_line() {
        // "ABooYZ [ABuuYZ ]ABzzYZ" - "ABooYZ []ABzzYZ": the block with its empty line goes whole.
        let a = "fun a() {\n}\n\nfun b() {\n}\n\nfun c() {\n}";
        let b = "fun a() {\n}\n\nfun c() {\n}";
        assert_eq!(changes(a, b, ComparisonPolicy::Default), vec![Range::new(3, 6, 3, 3)]);
    }
}
