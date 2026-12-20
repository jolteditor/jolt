// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/diff/comparison/ByWordRt.kt (the two-side comparison)
// - platform/util/diff/src/com/intellij/diff/comparison/ChunkOptimizer.kt (WordChunkOptimizer)
// - platform/util/diff/src/com/intellij/diff/comparison/LineFragmentSplitter.kt

//! Comparing texts word by word (`ByWordRt`): words and newlines matched first, then the
//! punctuation between them, then the whitespace around the changes by the policy.

use crate::by_char::compare_punctuation;
use crate::character::{char_count, code_point_at};
use crate::chunk_optimizer::{Side, optimize};
use crate::iterable::{ChangeBuilder, DiffIterable, DiffTooBig, Range, diff};
use crate::trim::{
    ComparisonPolicy, expand_whitespaces, expand_whitespaces_backward, expand_whitespaces_forward, is_alpha, is_continuous_script,
    is_equals_ignore_whitespaces_range, is_equals_range, is_space_enter_or_tab, trim_end, trim_range, trim_start,
};

/// A word or a newline of the text (`InlineChunk`), by its UTF-16 offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineChunk {
    Word { start: usize, end: usize },
    Newline { offset: usize },
}

impl InlineChunk {
    pub fn offset1(&self) -> usize {
        match *self {
            InlineChunk::Word { start, .. } => start,
            InlineChunk::Newline { offset } => offset,
        }
    }

    pub fn offset2(&self) -> usize {
        match *self {
            InlineChunk::Word { end, .. } => end,
            InlineChunk::Newline { offset } => offset + 1,
        }
    }

    fn is_newline(&self) -> bool {
        matches!(self, InlineChunk::Newline { .. })
    }
}

/// What makes two chunks equal (`WordChunk.equals`, `NewlineChunk.equals`): a word's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ChunkKey<'a> {
    Word(&'a [u16]),
    Newline,
}

fn keys<'a>(text: &'a [u16], chunks: &[InlineChunk]) -> Vec<ChunkKey<'a>> {
    chunks
        .iter()
        .map(|chunk| match *chunk {
            InlineChunk::Word { start, end } => ChunkKey::Word(&text[start..end]),
            InlineChunk::Newline { .. } => ChunkKey::Newline,
        })
        .collect()
}

/// A changed fragment within the two texts (`DiffFragment`), by UTF-16 offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DiffFragment {
    pub start_offset1: usize,
    pub end_offset1: usize,
    pub start_offset2: usize,
    pub end_offset2: usize,
}

/// A run of lines the word comparison split a changed block into (`LineBlock`): its inner
/// fragments, its offsets within the block, and the newlines it covers on each side.
pub(crate) struct LineBlock {
    pub fragments: Vec<DiffFragment>,
    pub offsets: Range,
    pub newlines1: usize,
    pub newlines2: usize,
}

/// `getInlineChunks`: words (runs of letters, digits and other non-punctuation, a character of a
/// continuous script on its own) and newlines.
pub(crate) fn inline_chunks(text: &[u16]) -> Vec<InlineChunk> {
    let mut chunks = Vec::new();
    let mut offset = 0;
    let mut word_start: Option<usize> = None;
    while offset < text.len() {
        let ch = code_point_at(text, offset);
        let count = char_count(ch);
        let alpha = is_alpha(ch);
        let word_part = alpha && !is_continuous_script(ch);
        if word_part {
            word_start.get_or_insert(offset);
        } else {
            if let Some(start) = word_start.take() {
                chunks.push(InlineChunk::Word { start, end: offset });
            }
            if alpha {
                // continuous script
                chunks.push(InlineChunk::Word { start: offset, end: offset + count });
            } else if ch == b'\n' as u32 {
                chunks.push(InlineChunk::Newline { offset });
            }
        }
        offset += count;
    }
    if let Some(start) = word_start {
        chunks.push(InlineChunk::Word { start, end: text.len() });
    }
    chunks
}

/// `compare(text1, text2, policy)`: the changed fragments.
pub fn compare(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> Result<Vec<DiffFragment>, DiffTooBig> {
    let words1 = inline_chunks(text1);
    let words2 = inline_chunks(text2);
    let word_changes = diff(&keys(text1, &words1), &keys(text2, &words2))?;
    let word_changes = optimize_word_chunks(text1, text2, &words1, &words2, &word_changes);
    let delimiters = match_adjustment_delimiters(text1, text2, &words1, &words2, &word_changes, 0, 0)?;
    let iterable = match_adjustment_whitespaces(text1, text2, &delimiters, policy);
    Ok(convert_into_diff_fragments(&iterable))
}

/// `compareAndSplit`: the word changes, split into blocks of lines that changed apart.
pub(crate) fn compare_and_split(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> Result<Vec<LineBlock>, DiffTooBig> {
    let words1 = inline_chunks(text1);
    let words2 = inline_chunks(text2);
    let word_changes = diff(&keys(text1, &words1), &keys(text2, &words2))?;
    let word_changes = optimize_word_chunks(text1, text2, &words1, &words2, &word_changes);

    let word_blocks = split_line_fragments(text1, text2, &words1, &words2, &word_changes);
    let sub_iterables = collect_word_block_sub_iterables(&word_changes, &word_blocks);

    let mut line_blocks = Vec::with_capacity(word_blocks.len());
    for (block, sub_iterable) in word_blocks.iter().zip(sub_iterables) {
        let offsets = block.offsets;
        let words = block.words;
        let subtext1 = &text1[offsets.start1..offsets.end1];
        let subtext2 = &text2[offsets.start2..offsets.end2];
        let subwords1 = &words1[words.start1..words.end1];
        let subwords2 = &words2[words.start2..words.end2];
        let delimiters =
            match_adjustment_delimiters(subtext1, subtext2, subwords1, subwords2, &sub_iterable, offsets.start1, offsets.start2)?;
        let iterable = match_adjustment_whitespaces(subtext1, subtext2, &delimiters, policy);
        line_blocks.push(LineBlock {
            fragments: convert_into_diff_fragments(&iterable),
            offsets,
            newlines1: subwords1.iter().filter(|word| word.is_newline()).count(),
            newlines2: subwords2.iter().filter(|word| word.is_newline()).count(),
        });
    }
    Ok(line_blocks)
}

fn collect_word_block_sub_iterables(word_changes: &DiffIterable, word_blocks: &[WordBlock]) -> Vec<DiffIterable> {
    let changed = word_changes.changes();
    let mut index = 0;
    let mut result = Vec::with_capacity(word_blocks.len());
    for block in word_blocks {
        let words = block.words;
        while index < changed.len() {
            let range = changed[index];
            if range.end1 < words.start1 || range.end2 < words.start2 {
                index += 1;
                continue;
            }
            break;
        }
        result.push(DiffIterable::subiterable(changed, words.start1, words.end1, words.start2, words.end2, index));
    }
    result
}

/// `convertIntoDiffFragments`.
pub(crate) fn convert_into_diff_fragments(changes: &DiffIterable) -> Vec<DiffFragment> {
    changes
        .changes()
        .iter()
        .map(|ch| DiffFragment { start_offset1: ch.start1, end_offset1: ch.end1, start_offset2: ch.start2, end_offset2: ch.end2 })
        .collect()
}

/// `WordChunkOptimizer`: fewer chunks, and fewer changed "sentences" (words not separated by
/// whitespace), shifting touching changes to whitespace.
fn optimize_word_chunks(
    text1: &[u16],
    text2: &[u16],
    words1: &[InlineChunk],
    words2: &[InlineChunk],
    iterable: &DiffIterable,
) -> DiffIterable {
    let (keys1, keys2) = (keys(text1, words1), keys(text2, words2));
    let get_shift = |touch_side: Side, equal_forward: usize, equal_backward: usize, _range1: Range, range2: Range| -> isize {
        let touch_words = touch_side.select(words1, words2);
        let touch_text = touch_side.select(text1, text2);
        let touch_start = touch_side.select(range2.start1, range2.start2);
        // check if chunks are already separated by whitespaces
        if is_separated_with_whitespace(touch_text, touch_words[touch_start - 1], touch_words[touch_start]) {
            return 0;
        }
        // shift chunks left [X]A Y[A ZA] -> [XA] YA [ZA]
        let left = find_sequence_edge_shift(touch_text, touch_words, touch_start as isize, equal_forward, true);
        if left > 0 {
            return left;
        }
        // shift chunks right [AX A]Y A[Z] -> [AX] AY [AZ]
        let right = find_sequence_edge_shift(touch_text, touch_words, touch_start as isize - 1, equal_backward, false);
        if right > 0 {
            return -right;
        }
        0
    };
    optimize(words1.len(), words2.len(), iterable, |i1, i2| keys1[i1] == keys2[i2], get_shift)
}

fn find_sequence_edge_shift(text: &[u16], words: &[InlineChunk], offset: isize, count: usize, left_to_right: bool) -> isize {
    for i in 0..count as isize {
        let (word1, word2) = if left_to_right {
            (words[(offset + i) as usize], words[(offset + i + 1) as usize])
        } else {
            (words[(offset - i - 1) as usize], words[(offset - i) as usize])
        };
        if is_separated_with_whitespace(text, word1, word2) {
            return i + 1;
        }
    }
    -1
}

fn is_separated_with_whitespace(text: &[u16], word1: InlineChunk, word2: InlineChunk) -> bool {
    if word1.is_newline() || word2.is_newline() {
        return true;
    }
    (word1.offset2()..word2.offset1()).any(|i| is_space_enter_or_tab(text[i]))
}

/// `matchAdjustmentDelimiters` (`AdjustmentPunctuationMatcher`): the punctuation between matched
/// words compared, so "[ X { A ! B } Y ]" and "( X ... Y )" compare "[" with "(", "{" + "}" with
/// "..." and "]" with ")".
fn match_adjustment_delimiters(
    text1: &[u16],
    text2: &[u16],
    words1: &[InlineChunk],
    words2: &[InlineChunk],
    changes: &DiffIterable,
    start_shift1: usize,
    start_shift2: usize,
) -> Result<DiffIterable, DiffTooBig> {
    let mut matcher = PunctuationMatcher {
        text1,
        text2,
        words1,
        words2,
        start_shift1,
        start_shift2,
        builder: ChangeBuilder::new(text1.len(), text2.len()),
        last: None,
    };
    matcher.execute(changes)?;
    Ok(matcher.builder.finish())
}

struct PunctuationMatcher<'a> {
    text1: &'a [u16],
    text2: &'a [u16],
    words1: &'a [InlineChunk],
    words2: &'a [InlineChunk],
    start_shift1: usize,
    start_shift2: usize,
    builder: ChangeBuilder,
    /// The gap after the last matched words (`lastStart1` … `lastEnd2`).
    last: Option<(usize, usize, usize, usize)>,
}

impl PunctuationMatcher<'_> {
    fn execute(&mut self, changes: &DiffIterable) -> Result<(), DiffTooBig> {
        self.last = None;
        self.match_forward_words(-1, -1);
        for ch in changes.unchanged() {
            for i in 0..ch.end1 - ch.start1 {
                let (index1, index2) = (ch.start1 + i, ch.start2 + i);
                let (start1, start2) = (self.start_offset1(index1), self.start_offset2(index2));
                let (end1, end2) = (self.end_offset1(index1), self.end_offset2(index2));
                self.match_backward_words(index1, index2)?;
                self.builder.mark_equal(start1, start2, end1, end2);
                self.match_forward_words(index1 as isize, index2 as isize);
            }
        }
        self.match_backward_words(self.words1.len(), self.words2.len())
    }

    fn match_backward_words(&mut self, index1: usize, index2: usize) -> Result<(), DiffTooBig> {
        let start1 = if index1 == 0 { 0 } else { self.end_offset1(index1 - 1) };
        let start2 = if index2 == 0 { 0 } else { self.end_offset2(index2 - 1) };
        let end1 = if index1 == self.words1.len() { self.text1.len() } else { self.start_offset1(index1) };
        let end2 = if index2 == self.words2.len() { self.text2.len() } else { self.start_offset2(index2) };
        self.match_backward(start1, start2, end1, end2)?;
        self.last = None;
        Ok(())
    }

    fn match_forward_words(&mut self, index1: isize, index2: isize) {
        let start1 = if index1 == -1 { 0 } else { self.end_offset1(index1 as usize) };
        let start2 = if index2 == -1 { 0 } else { self.end_offset2(index2 as usize) };
        let end1 = if index1 + 1 == self.words1.len() as isize { self.text1.len() } else { self.start_offset1((index1 + 1) as usize) };
        let end2 = if index2 + 1 == self.words2.len() as isize { self.text2.len() } else { self.start_offset2((index2 + 1) as usize) };
        assert!(self.last.is_none());
        self.last = Some((start1, start2, end1, end2));
    }

    fn match_backward(&mut self, start1: usize, start2: usize, end1: usize, end2: usize) -> Result<(), DiffTooBig> {
        let (last_start1, last_start2, last_end1, last_end2) = self.last.expect("a forward match");
        if last_start1 == start1 && last_start2 == start2 {
            // pair of adjustment matched words, match gap between ("A B" - "A B")
            assert!(last_end1 == end1 && last_end2 == end2);
            return self.match_range(start1, start2, end1, end2);
        }
        if last_start1 < start1 && last_start2 < start2 {
            // pair of matched words, with few unmatched ones between ("A X B" - "A Y B")
            assert!(last_end1 <= start1 && last_end2 <= start2);
            self.match_range(last_start1, last_start2, last_end1, last_end2)?;
            return self.match_range(start1, start2, end1, end2);
        }
        // one side adjustment, and other has non-matched words between ("A B" - "A Y B")
        self.match_complex_range(last_start1, last_start2, last_end1, last_end2, start1, start2, end1, end2)
    }

    fn match_range(&mut self, start1: usize, start2: usize, end1: usize, end2: usize) -> Result<(), DiffTooBig> {
        if start1 == end1 && start2 == end2 {
            return Ok(());
        }
        let changes = compare_punctuation(&self.text1[start1..end1], &self.text2[start2..end2])?;
        for ch in changes.unchanged() {
            self.builder.mark_equal(start1 + ch.start1, start2 + ch.start2, start1 + ch.end1, start2 + ch.end2);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn match_complex_range(
        &mut self,
        start11: usize,
        start12: usize,
        end11: usize,
        end12: usize,
        start21: usize,
        start22: usize,
        end21: usize,
        end22: usize,
    ) -> Result<(), DiffTooBig> {
        if start11 == start21 && end11 == end21 {
            self.match_complex_range_left(start11, end11, start12, end12, start22, end22)
        } else if start12 == start22 && end12 == end22 {
            self.match_complex_range_right(start12, end12, start11, end11, start21, end21)
        } else {
            panic!("unmatched punctuation ranges");
        }
    }

    fn match_complex_range_left(
        &mut self,
        start1: usize,
        end1: usize,
        start12: usize,
        end12: usize,
        start22: usize,
        end22: usize,
    ) -> Result<(), DiffTooBig> {
        let (first, second) =
            compare_punctuation_2_side(&self.text1[start1..end1], &self.text2[start12..end12], &self.text2[start22..end22])?;
        for ch in first.unchanged() {
            self.builder.mark_equal(start1 + ch.start1, start12 + ch.start2, start1 + ch.end1, start12 + ch.end2);
        }
        for ch in second.unchanged() {
            self.builder.mark_equal(start1 + ch.start1, start22 + ch.start2, start1 + ch.end1, start22 + ch.end2);
        }
        Ok(())
    }

    fn match_complex_range_right(
        &mut self,
        start2: usize,
        end2: usize,
        start11: usize,
        end11: usize,
        start21: usize,
        end21: usize,
    ) -> Result<(), DiffTooBig> {
        let (first, second) =
            compare_punctuation_2_side(&self.text2[start2..end2], &self.text1[start11..end11], &self.text1[start21..end21])?;
        // Mirrored: the two-side comparison works with two right sides, while there are two left.
        for ch in first.unchanged() {
            self.builder.mark_equal(start11 + ch.start2, start2 + ch.start1, start11 + ch.end2, start2 + ch.end1);
        }
        for ch in second.unchanged() {
            self.builder.mark_equal(start21 + ch.start2, start2 + ch.start1, start21 + ch.end2, start2 + ch.end1);
        }
        Ok(())
    }

    fn start_offset1(&self, index: usize) -> usize {
        self.words1[index].offset1() - self.start_shift1
    }

    fn start_offset2(&self, index: usize) -> usize {
        self.words2[index].offset1() - self.start_shift2
    }

    fn end_offset1(&self, index: usize) -> usize {
        self.words1[index].offset2() - self.start_shift1
    }

    fn end_offset2(&self, index: usize) -> usize {
        self.words2[index].offset2() - self.start_shift2
    }
}

/// `comparePunctuation2Side`: one text compared with two others as if they were one.
fn compare_punctuation_2_side(text1: &[u16], text21: &[u16], text22: &[u16]) -> Result<(DiffIterable, DiffIterable), DiffTooBig> {
    let text2: Vec<u16> = text21.iter().chain(text22).copied().collect();
    let changes = compare_punctuation(text1, &text2)?;
    let offset = text21.len();
    let (mut ranges1, mut ranges2) = (Vec::new(), Vec::new());
    for ch in changes.unchanged() {
        if ch.end2 <= offset {
            ranges1.push(*ch);
        } else if ch.start2 >= offset {
            ranges2.push(Range::new(ch.start1, ch.end1, ch.start2 - offset, ch.end2 - offset));
        } else {
            let len2 = offset - ch.start2;
            ranges1.push(Range::new(ch.start1, ch.start1 + len2, ch.start2, offset));
            ranges2.push(Range::new(ch.start1 + len2, ch.end1, 0, ch.end2 - offset));
        }
    }
    Ok((
        DiffIterable::create_unchanged(ranges1, text1.len(), text21.len()),
        DiffIterable::create_unchanged(ranges2, text1.len(), text22.len()),
    ))
}

/// `matchAdjustmentWhitespaces`: the whitespace around each change matched where it can be, or,
/// trimming or ignoring whitespace, left out.
fn match_adjustment_whitespaces(text1: &[u16], text2: &[u16], iterable: &DiffIterable, policy: ComparisonPolicy) -> DiffIterable {
    match policy {
        ComparisonPolicy::Default => default_corrector(iterable, text1, text2),
        ComparisonPolicy::TrimWhitespaces => {
            let default = default_corrector(iterable, text1, text2);
            trim_spaces_corrector(&default, text1, text2)
        }
        ComparisonPolicy::IgnoreWhitespaces => ignore_spaces_corrector(iterable, text1, text2),
    }
}

/// `DefaultCorrector`.
fn default_corrector(iterable: &DiffIterable, text1: &[u16], text2: &[u16]) -> DiffIterable {
    let mut changes = Vec::new();
    for range in iterable.changes() {
        let end_cut = expand_whitespaces_backward(text1, text2, range.start1, range.start2, range.end1, range.end2);
        let start_cut = expand_whitespaces_forward(text1, text2, range.start1, range.start2, range.end1 - end_cut, range.end2 - end_cut);
        let expand = Range::new(range.start1 + start_cut, range.end1 - end_cut, range.start2 + start_cut, range.end2 - end_cut);
        if !expand.is_empty() {
            changes.push(expand);
        }
    }
    DiffIterable::create(changes, text1.len(), text2.len())
}

/// `IgnoreSpacesCorrector`: whitespace matched where it can be, ignored where it can't.
fn ignore_spaces_corrector(iterable: &DiffIterable, text1: &[u16], text2: &[u16]) -> DiffIterable {
    let mut changes = Vec::new();
    for range in iterable.changes() {
        let expanded = expand_whitespaces(text1, text2, *range);
        let trimmed = trim_range(text1, text2, expanded);
        if !trimmed.is_empty() && !is_equals_ignore_whitespaces_range(text1, text2, trimmed) {
            changes.push(trimmed);
        }
    }
    DiffIterable::create(changes, text1.len(), text2.len())
}

/// `TrimSpacesCorrector`: whitespace at a line's start or end left out of the changes.
pub(crate) fn trim_spaces_corrector(iterable: &DiffIterable, text1: &[u16], text2: &[u16]) -> DiffIterable {
    let mut changes = Vec::new();
    for range in iterable.changes() {
        let (mut start1, mut start2, mut end1, mut end2) = (range.start1, range.start2, range.end1, range.end2);
        if is_leading_trailing_space(text1, start1 as isize) {
            start1 = trim_start(text1, start1, end1);
        }
        if is_leading_trailing_space(text1, end1 as isize - 1) {
            end1 = trim_end(text1, start1, end1);
        }
        if is_leading_trailing_space(text2, start2 as isize) {
            start2 = trim_start(text2, start2, end2);
        }
        if is_leading_trailing_space(text2, end2 as isize - 1) {
            end2 = trim_end(text2, start2, end2);
        }
        let trimmed = Range::new(start1, end1, start2, end2);
        if !trimmed.is_empty() && !is_equals_range(text1, text2, trimmed) {
            changes.push(trimmed);
        }
    }
    DiffIterable::create(changes, text1.len(), text2.len())
}

fn is_leading_trailing_space(text: &[u16], start: isize) -> bool {
    is_leading_space(text, start) || is_trailing_space(text, start)
}

fn is_leading_space(text: &[u16], start: isize) -> bool {
    if start < 0 || start as usize == text.len() || !is_space_enter_or_tab(text[start as usize]) {
        return false;
    }
    let mut start = start - 1;
    while start >= 0 {
        let c = text[start as usize];
        if c == b'\n' as u16 {
            return true;
        }
        if !is_space_enter_or_tab(c) {
            return false;
        }
        start -= 1;
    }
    true
}

fn is_trailing_space(text: &[u16], end: isize) -> bool {
    if end < 0 || end as usize == text.len() || !is_space_enter_or_tab(text[end as usize]) {
        return false;
    }
    for &c in &text[end as usize..] {
        if c == b'\n' as u16 {
            return true;
        }
        if !is_space_enter_or_tab(c) {
            return false;
        }
    }
    true
}

/// `LineFragmentSplitter.WordBlock`: words and offsets of a block.
#[derive(Debug, Clone, Copy)]
struct WordBlock {
    words: Range,
    offsets: Range,
}

struct PendingChunk {
    block: WordBlock,
    has_equal_words: bool,
    has_words_inside: bool,
    is_equal_ignore_whitespaces: bool,
}

/// `LineFragmentSplitter`: a changed block split at matched newlines and at matched first words of
/// lines, its parts merged back where they changed together. Indexes are -1 for the text's start
/// and `words.len()` for its end.
fn split_line_fragments(
    text1: &[u16],
    text2: &[u16],
    words1: &[InlineChunk],
    words2: &[InlineChunk],
    iterable: &DiffIterable,
) -> Vec<WordBlock> {
    struct Splitter<'a> {
        text1: &'a [u16],
        text2: &'a [u16],
        words1: &'a [InlineChunk],
        words2: &'a [InlineChunk],
        result: Vec<WordBlock>,
        last1: isize,
        last2: isize,
        pending: Option<PendingChunk>,
    }

    impl Splitter<'_> {
        fn add_line_chunk(&mut self, end1: isize, end2: isize, has_equal_words: bool) {
            if self.last1 > end1 || self.last2 > end2 {
                return;
            }
            let chunk = self.create_chunk(self.last1, self.last2, end1, end2, has_equal_words);
            if chunk.block.offsets.is_empty() {
                return;
            }
            self.pending = Some(match self.pending.take() {
                Some(pending) if should_merge_chunks(&pending, &chunk) => merge_chunks(&pending, &chunk),
                Some(pending) => {
                    self.result.push(pending.block);
                    chunk
                }
                None => chunk,
            });
            self.last1 = end1;
            self.last2 = end2;
        }

        fn create_chunk(&self, start1: isize, start2: isize, end1: isize, end2: isize, has_equal_words: bool) -> PendingChunk {
            let offsets = Range::new(
                offset(self.words1, self.text1, start1),
                offset(self.words1, self.text1, end1),
                offset(self.words2, self.text2, start2),
                offset(self.words2, self.text2, end2),
            );
            let words = Range::new(
                (start1 + 1).max(0) as usize,
                ((end1 + 1) as usize).min(self.words1.len()),
                (start2 + 1).max(0) as usize,
                ((end2 + 1) as usize).min(self.words2.len()),
            );
            let block = WordBlock { words, offsets };
            let has_words_inside = (words.start1..words.end1).any(|i| !self.words1[i].is_newline())
                || (words.start2..words.end2).any(|i| !self.words2[i].is_newline());
            let is_equal_ignore_whitespaces = crate::trim::is_equals(
                &self.text1[offsets.start1..offsets.end1],
                &self.text2[offsets.start2..offsets.end2],
                ComparisonPolicy::IgnoreWhitespaces,
            );
            PendingChunk { block, has_equal_words, has_words_inside, is_equal_ignore_whitespaces }
        }
    }

    let mut splitter = Splitter { text1, text2, words1, words2, result: Vec::new(), last1: -1, last2: -1, pending: None };
    let mut has_equal_words = false;
    for range in iterable.unchanged() {
        for i in 0..range.end1 - range.start1 {
            let (index1, index2) = (range.start1 + i, range.start2 + i);
            if words1[index1].is_newline() && words2[index2].is_newline() {
                // split by matched newlines
                splitter.add_line_chunk(index1 as isize, index2 as isize, has_equal_words);
                has_equal_words = false;
            } else {
                if is_first_in_line(words1, index1) && is_first_in_line(words2, index2) {
                    // split by matched first word in line
                    splitter.add_line_chunk(index1 as isize - 1, index2 as isize - 1, has_equal_words);
                }
                has_equal_words = true;
            }
        }
    }
    splitter.add_line_chunk(words1.len() as isize, words2.len() as isize, has_equal_words);
    if let Some(pending) = splitter.pending.take() {
        splitter.result.push(pending.block);
    }
    splitter.result
}

fn should_merge_chunks(chunk1: &PendingChunk, chunk2: &PendingChunk) -> bool {
    // combine lines that matched only by '\n'
    if !chunk1.has_equal_words && !chunk2.has_equal_words {
        return true;
    }
    // combine whitespace-only changed lines
    if chunk1.is_equal_ignore_whitespaces && chunk2.is_equal_ignore_whitespaces {
        return true;
    }
    // squash block without words in it
    !chunk1.has_words_inside || !chunk2.has_words_inside
}

fn merge_chunks(chunk1: &PendingChunk, chunk2: &PendingChunk) -> PendingChunk {
    let (b1, b2) = (chunk1.block, chunk2.block);
    PendingChunk {
        block: WordBlock {
            words: Range::new(b1.words.start1, b2.words.end1, b1.words.start2, b2.words.end2),
            offsets: Range::new(b1.offsets.start1, b2.offsets.end1, b1.offsets.start2, b2.offsets.end2),
        },
        has_equal_words: chunk1.has_equal_words || chunk2.has_equal_words,
        has_words_inside: chunk1.has_words_inside || chunk2.has_words_inside,
        is_equal_ignore_whitespaces: chunk1.is_equal_ignore_whitespaces && chunk2.is_equal_ignore_whitespaces,
    }
}

fn offset(words: &[InlineChunk], text: &[u16], index: isize) -> usize {
    if index == -1 {
        return 0;
    }
    if index as usize == words.len() {
        return text.len();
    }
    let chunk = words[index as usize];
    assert!(chunk.is_newline());
    chunk.offset2()
}

fn is_first_in_line(words: &[InlineChunk], index: usize) -> bool {
    index == 0 || words[index - 1].is_newline()
}
