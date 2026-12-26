// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/comparison/ComparisonManagerImpl.java
// - platform/util/diff/src/com/intellij/diff/fragments/LineFragmentImpl.kt
// - platform/util/diff/src/com/intellij/diff/tools/util/text/LineOffsetsImpl.kt
// - platform/util/diff/src/com/intellij/diff/util/DiffRangeUtil.kt

//! The comparisons a diff viewer asks for (`ComparisonManagerImpl`): changed lines, with the
//! changed words within them, by UTF-16 offsets.

use crate::by_char;
use crate::by_line;
use crate::by_word::{self, DiffFragment};
use crate::iterable::{DiffIterable, DiffTooBig, Range};
use crate::trim::{ComparisonPolicy, is_equal_texts, is_equals};

/// `DiffConfig.MAX_BAD_LINES`: no word comparison for a block after that many failed.
const MAX_BAD_LINES: usize = 3;

/// The ends of a text's lines (`LineOffsetsImpl`), each at its `\n` or the text's end.
#[derive(Debug, Clone)]
pub struct LineOffsets {
    line_ends: Vec<usize>,
    text_length: usize,
}

impl LineOffsets {
    pub fn new(text: &[u16]) -> Self {
        let mut line_ends: Vec<usize> = text.iter().enumerate().filter(|&(_, &c)| c == b'\n' as u16).map(|(i, _)| i).collect();
        line_ends.push(text.len());
        Self { line_ends, text_length: text.len() }
    }

    pub fn line_count(&self) -> usize {
        self.line_ends.len()
    }

    pub fn text_length(&self) -> usize {
        self.text_length
    }

    pub fn line_start(&self, line: usize) -> usize {
        if line == 0 { 0 } else { self.line_ends[line - 1] + 1 }
    }

    pub fn line_end(&self, line: usize) -> usize {
        self.line_ends[line]
    }

    /// `getLineEnd(line, includeNewline)`: past the `\n`, but for the last line.
    pub fn line_end_with_newline(&self, line: usize) -> usize {
        self.line_ends[line] + usize::from(line != self.line_ends.len() - 1)
    }

    pub fn line_number(&self, offset: usize) -> usize {
        assert!(offset <= self.text_length, "Wrong offset: {offset}. Available text length: {}", self.text_length);
        if offset == 0 {
            return 0;
        }
        if offset == self.text_length {
            return self.line_count() - 1;
        }
        match self.line_ends.binary_search(&offset) {
            Ok(i) | Err(i) => i,
        }
    }
}

/// A block of changed lines (`LineFragment`): its lines and offsets on each side, and the changed
/// words within it (none when it is changed as a whole or wasn't compared by words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineFragment {
    pub start_line1: usize,
    pub end_line1: usize,
    pub start_line2: usize,
    pub end_line2: usize,
    pub start_offset1: usize,
    pub end_offset1: usize,
    pub start_offset2: usize,
    pub end_offset2: usize,
    pub inner_fragments: Option<Vec<DiffFragment>>,
}

impl LineFragment {
    #[allow(clippy::too_many_arguments)]
    fn new(
        start_line1: usize,
        end_line1: usize,
        start_line2: usize,
        end_line2: usize,
        start_offset1: usize,
        end_offset1: usize,
        start_offset2: usize,
        end_offset2: usize,
        inner_fragments: Option<Vec<DiffFragment>>,
    ) -> Self {
        assert!(start_line1 != end_line1 || start_line2 != end_line2, "LineFragment should not be empty");
        // `dropWholeChangedFragments`: one inner fragment over the whole block says nothing.
        let inner_fragments = inner_fragments.filter(|fragments| {
            !(fragments.len() == 1
                && fragments[0].start_offset1 == 0
                && fragments[0].start_offset2 == 0
                && fragments[0].end_offset1 == end_offset1 - start_offset1
                && fragments[0].end_offset2 == end_offset2 - start_offset2)
        });
        Self { start_line1, end_line1, start_line2, end_line2, start_offset1, end_offset1, start_offset2, end_offset2, inner_fragments }
    }

    fn with_inner(&self, inner_fragments: Vec<DiffFragment>) -> Self {
        Self::new(
            self.start_line1,
            self.end_line1,
            self.start_line2,
            self.end_line2,
            self.start_offset1,
            self.end_offset1,
            self.start_offset2,
            self.end_offset2,
            Some(inner_fragments),
        )
    }
}

/// How changed blocks are compared within (`InnerFragmentsPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InnerFragmentsPolicy {
    None,
    Words,
    Chars,
}

/// `compareLines`: the changed lines.
pub fn compare_lines(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> Result<Vec<LineFragment>, DiffTooBig> {
    let (offsets1, offsets2) = (LineOffsets::new(text1), LineOffsets::new(text2));
    let all = Range::new(0, offsets1.line_count(), 0, offsets2.line_count());
    compare_lines_in(all, text1, text2, &offsets1, &offsets2, policy)
}

fn compare_lines_in(
    range: Range,
    text1: &[u16],
    text2: &[u16],
    offsets1: &LineOffsets,
    offsets2: &LineOffsets,
    policy: ComparisonPolicy,
) -> Result<Vec<LineFragment>, DiffTooBig> {
    let lines1 = line_contents(text1, offsets1, range.start1..range.end1);
    let lines2 = line_contents(text2, offsets2, range.start2..range.end2);
    let iterable = by_line::compare(&lines1, &lines2, policy)?;
    Ok(convert_into_line_fragments(range, offsets1, offsets2, &iterable))
}

/// `SimpleTextDiffProvider.compareRange` with ranges: `compareLinesInner` for the lines of each of the `ranges`.
pub fn compare_ranges_inner(
    ranges: &[Range],
    text1: &[u16],
    text2: &[u16],
    policy: ComparisonPolicy,
    fragments_policy: InnerFragmentsPolicy,
) -> Result<Vec<Vec<LineFragment>>, DiffTooBig> {
    let (offsets1, offsets2) = (LineOffsets::new(text1), LineOffsets::new(text2));
    let compare = |range: &Range| {
        let fragments = compare_lines_in(*range, text1, text2, &offsets1, &offsets2, policy)?;
        Ok(match fragments_policy {
            InnerFragmentsPolicy::None => fragments,
            _ => create_inner_fragments(&fragments, text1, text2, policy, fragments_policy),
        })
    };
    ranges.iter().map(compare).collect()
}

/// `compareLinesInner`: the changed lines, each block split by its changed words.
pub fn compare_lines_inner(
    text1: &[u16],
    text2: &[u16],
    policy: ComparisonPolicy,
    fragments_policy: InnerFragmentsPolicy,
) -> Result<Vec<LineFragment>, DiffTooBig> {
    let line_fragments = compare_lines(text1, text2, policy)?;
    if fragments_policy == InnerFragmentsPolicy::None {
        return Ok(line_fragments);
    }
    Ok(create_inner_fragments(&line_fragments, text1, text2, policy, fragments_policy))
}

/// `compareWords`.
pub fn compare_words(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> Result<Vec<DiffFragment>, DiffTooBig> {
    by_word::compare(text1, text2, policy)
}

/// `compareChars` (`doCompareChars`).
pub fn compare_chars(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> Result<Vec<DiffFragment>, DiffTooBig> {
    let iterable = match policy {
        ComparisonPolicy::Default => by_char::compare_two_step(text1, text2)?,
        ComparisonPolicy::TrimWhitespaces => {
            let iterable = by_char::compare_two_step(text1, text2)?;
            by_word::trim_spaces_corrector(&iterable, text1, text2)
        }
        ComparisonPolicy::IgnoreWhitespaces => by_char::compare_ignore_whitespaces(text1, text2)?,
    };
    Ok(by_word::convert_into_diff_fragments(&iterable))
}

/// `isEquals`.
pub fn texts_equal(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> bool {
    is_equal_texts(text1, text2, policy)
}

fn create_inner_fragments(
    line_fragments: &[LineFragment],
    text1: &[u16],
    text2: &[u16],
    policy: ComparisonPolicy,
    fragments_policy: InnerFragmentsPolicy,
) -> Vec<LineFragment> {
    let mut result = Vec::with_capacity(line_fragments.len());
    let mut too_big_chunks = 0;
    for fragment in line_fragments {
        assert!(fragment.inner_fragments.is_none());
        // Do not try to build fine blocks after a few fails.
        let try_compute = too_big_chunks < MAX_BAD_LINES;
        match create_inner_fragments_of(fragment, text1, text2, policy, fragments_policy, try_compute) {
            Ok(fragments) => result.extend(fragments),
            Err(DiffTooBig) => {
                result.push(fragment.clone());
                too_big_chunks += 1;
            }
        }
    }
    result
}

fn create_inner_fragments_of(
    fragment: &LineFragment,
    text1: &[u16],
    text2: &[u16],
    policy: ComparisonPolicy,
    fragments_policy: InnerFragmentsPolicy,
    try_compute: bool,
) -> Result<Vec<LineFragment>, DiffTooBig> {
    let sub1 = &text1[fragment.start_offset1..fragment.end_offset1];
    let sub2 = &text2[fragment.start_offset2..fragment.end_offset2];
    if fragment.start_line1 == fragment.end_line1 || fragment.start_line2 == fragment.end_line2 {
        // Insertion / Deletion
        return Ok(vec![if is_equal_texts(sub1, sub2, policy) { fragment.with_inner(Vec::new()) } else { fragment.clone() }]);
    }
    if !try_compute {
        return Ok(vec![fragment.clone()]);
    }
    match fragments_policy {
        InnerFragmentsPolicy::Words => create_inner_word_fragments(fragment, sub1, sub2, policy),
        InnerFragmentsPolicy::Chars => Ok(vec![fragment.with_inner(compare_chars(sub1, sub2, policy)?)]),
        InnerFragmentsPolicy::None => Ok(vec![fragment.clone()]),
    }
}

/// `createInnerWordFragments`: the block split into the word comparison's line blocks.
fn create_inner_word_fragments(
    fragment: &LineFragment,
    sub1: &[u16],
    sub2: &[u16],
    policy: ComparisonPolicy,
) -> Result<Vec<LineFragment>, DiffTooBig> {
    let blocks = by_word::compare_and_split(sub1, sub2, policy)?;
    assert!(!blocks.is_empty());
    let (start_offset1, start_offset2) = (fragment.start_offset1, fragment.start_offset2);
    let (mut line1, mut line2) = (fragment.start_line1, fragment.start_line2);
    let mut chunks = Vec::with_capacity(blocks.len());
    let last = blocks.len() - 1;
    for (i, block) in blocks.into_iter().enumerate() {
        let offsets: Range = block.offsets;
        // special case for the last line, to avoid problems with an empty last line
        let end1 = if i != last { line1 + block.newlines1 } else { fragment.end_line1 };
        let end2 = if i != last { line2 + block.newlines2 } else { fragment.end_line2 };
        chunks.push(LineFragment::new(
            line1,
            end1,
            line2,
            end2,
            offsets.start1 + start_offset1,
            offsets.end1 + start_offset1,
            offsets.start2 + start_offset2,
            offsets.end2 + start_offset2,
            Some(block.fragments),
        ));
        line1 = end1;
        line2 = end2;
    }
    Ok(chunks)
}

/// `squash`: adjoining blocks merged, with their inner fragments.
pub fn squash(old: &[LineFragment]) -> Vec<LineFragment> {
    adjoining_groups(old).into_iter().map(do_squash).collect()
}

/// `processBlocks`: adjoining blocks squashed, and, ignoring whitespace, the whitespace-only ones
/// at a run's ends trimmed off.
pub fn process_blocks(
    old: &[LineFragment],
    text1: &[u16],
    text2: &[u16],
    policy: ComparisonPolicy,
    squash: bool,
    trim: bool,
) -> Vec<LineFragment> {
    if !squash && !trim {
        return old.to_vec();
    }
    let mut result = Vec::new();
    for group in adjoining_groups(old) {
        let ignorable = |fragment: &LineFragment| {
            let s1 = &text1[fragment.start_offset1..fragment.end_offset1];
            let s2 = &text2[fragment.start_offset2..fragment.end_offset2];
            !((fragment.inner_fragments.is_none() || fragment.inner_fragments.as_ref().is_some_and(|f| !f.is_empty()))
                && !is_equals(s1, s2, ComparisonPolicy::IgnoreWhitespaces))
        };
        let (mut start, mut end) = (0, group.len());
        if trim && policy == ComparisonPolicy::IgnoreWhitespaces {
            while start < end && ignorable(&group[start]) {
                start += 1;
            }
            while start < end && ignorable(&group[end - 1]) {
                end -= 1;
            }
        }
        if start == end {
            continue;
        }
        if squash {
            result.push(do_squash(&group[start..end]));
        } else {
            result.extend_from_slice(&group[start..end]);
        }
    }
    result
}

/// `processAdjoining`: the runs of fragments each starting where the one before ended.
fn adjoining_groups(fragments: &[LineFragment]) -> Vec<&[LineFragment]> {
    let mut groups = Vec::new();
    let mut start = 0;
    for i in 1..fragments.len() {
        let (before, after) = (&fragments[i - 1], &fragments[i]);
        let adjoining = before.end_line1 == after.start_line1
            && before.end_line2 == after.start_line2
            && before.end_offset1 == after.start_offset1
            && before.end_offset2 == after.start_offset2;
        if !adjoining {
            groups.push(&fragments[start..i]);
            start = i;
        }
    }
    if start < fragments.len() {
        groups.push(&fragments[start..]);
    }
    groups
}

fn do_squash(old: &[LineFragment]) -> LineFragment {
    assert!(!old.is_empty());
    if old.len() == 1 {
        return old[0].clone();
    }
    let (first, last) = (&old[0], &old[old.len() - 1]);
    let mut inner: Vec<DiffFragment> = Vec::new();
    for fragment in old {
        let whole;
        let extracted = match &fragment.inner_fragments {
            Some(fragments) => fragments.as_slice(),
            None => {
                whole = [DiffFragment {
                    start_offset1: 0,
                    end_offset1: fragment.end_offset1 - fragment.start_offset1,
                    start_offset2: 0,
                    end_offset2: fragment.end_offset2 - fragment.start_offset2,
                }];
                &whole
            }
        };
        let shift1 = fragment.start_offset1 - first.start_offset1;
        let shift2 = fragment.start_offset2 - first.start_offset2;
        for inner_fragment in extracted {
            let adjoining = inner.last().is_some_and(|previous| {
                previous.end_offset1 == inner_fragment.start_offset1 + shift1
                    && previous.end_offset2 == inner_fragment.start_offset2 + shift2
            });
            if adjoining {
                let previous = inner.pop().unwrap();
                inner.push(DiffFragment {
                    start_offset1: previous.start_offset1,
                    end_offset1: inner_fragment.end_offset1 + shift1,
                    start_offset2: previous.start_offset2,
                    end_offset2: inner_fragment.end_offset2 + shift2,
                });
            } else {
                inner.push(DiffFragment {
                    start_offset1: inner_fragment.start_offset1 + shift1,
                    end_offset1: inner_fragment.end_offset1 + shift1,
                    start_offset2: inner_fragment.start_offset2 + shift2,
                    end_offset2: inner_fragment.end_offset2 + shift2,
                });
            }
        }
    }
    LineFragment::new(
        first.start_line1,
        last.end_line1,
        first.start_line2,
        last.end_line2,
        first.start_offset1,
        last.end_offset1,
        first.start_offset2,
        last.end_offset2,
        Some(inner),
    )
}

fn line_contents<'a>(text: &'a [u16], offsets: &LineOffsets, lines: std::ops::Range<usize>) -> Vec<&'a [u16]> {
    lines.map(|line| &text[offsets.line_start(line)..offsets.line_end(line)]).collect()
}

/// `convertIntoLineFragments`: the line ranges, counted from the start of `within`, with their offsets, the newline included
/// but after the last line.
fn convert_into_line_fragments(within: Range, offsets1: &LineOffsets, offsets2: &LineOffsets, changes: &DiffIterable) -> Vec<LineFragment> {
    let (first1, first2) = (within.start1, within.start2);
    changes
        .changes()
        .iter()
        .map(|range| {
            let range = Range::new(range.start1 + first1, range.end1 + first1, range.start2 + first2, range.end2 + first2);
            let (start1, end1) = fragment_offsets(offsets1, range.start1, range.end1);
            let (start2, end2) = fragment_offsets(offsets2, range.start2, range.end2);
            LineFragment::new(range.start1, range.end1, range.start2, range.end2, start1, end1, start2, end2, None)
        })
        .collect()
}

fn fragment_offsets(offsets: &LineOffsets, start: usize, end: usize) -> (usize, usize) {
    if start == end {
        let offset =
            if start < offsets.line_count() { offsets.line_start(start) } else { offsets.line_end_with_newline(offsets.line_count() - 1) };
        (offset, offset)
    } else {
        (offsets.line_start(start), offsets.line_end_with_newline(end - 1))
    }
}
