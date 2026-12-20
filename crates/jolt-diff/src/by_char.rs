// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/diff/comparison/ByCharRt.kt
// - platform/util/diff/src/com/intellij/diff/comparison/ChangeCorrector.kt (DefaultCharChangeCorrector)

//! Comparing texts character by character (`ByCharRt`).

use crate::character::{char_count, code_point_at};
use crate::iterable::{ChangeBuilder, DiffIterable, DiffTooBig, Range, diff_ints};
use crate::trim::{expand_whitespaces_forward, is_punctuation, is_white_space_code_point};

/// Code points and the UTF-16 offset each starts at (`CodePointsOffsets`).
pub(crate) struct CodePointsOffsets {
    pub code_points: Vec<i32>,
    pub offsets: Vec<usize>,
}

impl CodePointsOffsets {
    fn char_offset(&self, index: usize) -> usize {
        self.offsets[index]
    }

    fn char_offset_after(&self, index: usize) -> usize {
        self.offsets[index] + char_count(self.code_points[index] as u32)
    }
}

/// `compare`: every code point compared.
pub fn compare(text1: &[u16], text2: &[u16]) -> Result<DiffIterable, DiffTooBig> {
    let code_points1 = all_code_points(text1);
    let code_points2 = all_code_points(text2);
    let iterable = diff_ints(&code_points1, &code_points2)?;
    let (mut offset1, mut offset2) = (0, 0);
    let mut builder = ChangeBuilder::new(text1.len(), text2.len());
    for (range, equal) in iterable.iterate_all() {
        let end1 = offset1 + count_chars(&code_points1, range.start1, range.end1);
        let end2 = offset2 + count_chars(&code_points2, range.start2, range.end2);
        if equal {
            builder.mark_equal(offset1, offset2, end1, end2);
        }
        offset1 = end1;
        offset2 = end2;
    }
    assert!(offset1 == text1.len() && offset2 == text2.len());
    Ok(builder.finish())
}

/// `compareTwoStep`: the non-space code points first, then the gaps between their matches.
pub fn compare_two_step(text1: &[u16], text2: &[u16]) -> Result<DiffIterable, DiffTooBig> {
    let code_points1 = non_space_code_points(text1);
    let code_points2 = non_space_code_points(text2);
    let changes = diff_ints(&code_points1.code_points, &code_points2.code_points)?;
    default_char_change_corrector(&code_points1, &code_points2, text1, text2, &changes)
}

/// `compareIgnoreWhitespaces`.
pub fn compare_ignore_whitespaces(text1: &[u16], text2: &[u16]) -> Result<DiffIterable, DiffTooBig> {
    let code_points1 = non_space_code_points(text1);
    let code_points2 = non_space_code_points(text2);
    let changes = diff_ints(&code_points1.code_points, &code_points2.code_points)?;
    Ok(match_adjustment_spaces_iw(&code_points1, &code_points2, text1, text2, &changes))
}

/// `comparePunctuation`: the punctuation alone compared, all else left unmatched.
pub fn compare_punctuation(text1: &[u16], text2: &[u16]) -> Result<DiffIterable, DiffTooBig> {
    let chars1 = punctuation_chars(text1);
    let chars2 = punctuation_chars(text2);
    let changes = diff_ints(&chars1.code_points, &chars2.code_points)?;
    let mut builder = ChangeBuilder::new(text1.len(), text2.len());
    for range in changes.unchanged() {
        for i in 0..range.end1 - range.start1 {
            // Punctuation code points are always 1 char.
            builder.mark_equal_one(chars1.offsets[range.start1 + i], chars2.offsets[range.start2 + i]);
        }
    }
    Ok(builder.finish())
}

/// `DefaultCharChangeCorrector`: each matched code point marked equal, the gaps between compared
/// code point by code point.
fn default_char_change_corrector(
    code_points1: &CodePointsOffsets,
    code_points2: &CodePointsOffsets,
    text1: &[u16],
    text2: &[u16],
    changes: &DiffIterable,
) -> Result<DiffIterable, DiffTooBig> {
    let mut builder = ChangeBuilder::new(text1.len(), text2.len());
    let match_gap = |builder: &mut ChangeBuilder, start1: usize, end1: usize, start2: usize, end2: usize| -> Result<(), DiffTooBig> {
        let inner = compare(&text1[start1..end1], &text2[start2..end2])?;
        for chunk in inner.unchanged() {
            builder.mark_equal_count(start1 + chunk.start1, start2 + chunk.start2, chunk.end1 - chunk.start1);
        }
        Ok(())
    };
    let (mut last1, mut last2) = (0, 0);
    for ch in changes.unchanged() {
        for i in 0..ch.end1 - ch.start1 {
            let (start1, end1) = (code_points1.char_offset(ch.start1 + i), code_points1.char_offset_after(ch.start1 + i));
            let (start2, end2) = (code_points2.char_offset(ch.start2 + i), code_points2.char_offset_after(ch.start2 + i));
            match_gap(&mut builder, last1, start1, last2, start2)?;
            builder.mark_equal(start1, start2, end1, end2);
            last1 = end1;
            last2 = end2;
        }
    }
    match_gap(&mut builder, last1, text1.len(), last2, text2.len())?;
    Ok(builder.finish())
}

/// `matchAdjustmentSpacesIW`: matched non-space code points, and the whitespace around them.
fn match_adjustment_spaces_iw(
    code_points1: &CodePointsOffsets,
    code_points2: &CodePointsOffsets,
    text1: &[u16],
    text2: &[u16],
    changes: &DiffIterable,
) -> DiffIterable {
    let mut ranges = Vec::new();
    for ch in changes.changes() {
        let (start1, end1) = if ch.start1 == ch.end1 {
            let end = expand_forward_w(code_points1, code_points2, text1, text2, ch, true);
            (end, end)
        } else {
            (code_points1.char_offset(ch.start1), code_points1.char_offset_after(ch.end1 - 1))
        };
        let (start2, end2) = if ch.start2 == ch.end2 {
            let end = expand_forward_w(code_points1, code_points2, text1, text2, ch, false);
            (end, end)
        } else {
            (code_points2.char_offset(ch.start2), code_points2.char_offset_after(ch.end2 - 1))
        };
        ranges.push(Range::new(start1, end1, start2, end2));
    }
    DiffIterable::create(ranges, text1.len(), text2.len())
}

/// `expandForwardW`: an insertion's place moved past whitespace it can match ("x y" -> "x zy").
fn expand_forward_w(
    code_points1: &CodePointsOffsets,
    code_points2: &CodePointsOffsets,
    text1: &[u16],
    text2: &[u16],
    ch: &Range,
    left: bool,
) -> usize {
    let offset1 = if ch.start1 == 0 { 0 } else { code_points1.char_offset_after(ch.start1 - 1) };
    let offset2 = if ch.start2 == 0 { 0 } else { code_points2.char_offset_after(ch.start2 - 1) };
    let start = if left { offset1 } else { offset2 };
    start + expand_whitespaces_forward(text1, text2, offset1, offset2, text1.len(), text2.len())
}

fn all_code_points(text: &[u16]) -> Vec<i32> {
    let mut list = Vec::with_capacity(text.len());
    let mut offset = 0;
    while offset < text.len() {
        let ch = code_point_at(text, offset);
        list.push(ch as i32);
        offset += char_count(ch);
    }
    list
}

fn non_space_code_points(text: &[u16]) -> CodePointsOffsets {
    let (mut code_points, mut offsets) = (Vec::new(), Vec::new());
    let mut offset = 0;
    while offset < text.len() {
        let ch = code_point_at(text, offset);
        if !is_white_space_code_point(ch) {
            code_points.push(ch as i32);
            offsets.push(offset);
        }
        offset += char_count(ch);
    }
    CodePointsOffsets { code_points, offsets }
}

fn punctuation_chars(text: &[u16]) -> CodePointsOffsets {
    let (mut code_points, mut offsets) = (Vec::new(), Vec::new());
    for (i, &c) in text.iter().enumerate() {
        if is_punctuation(c as u32) {
            code_points.push(c as i32);
            offsets.push(i);
        }
    }
    CodePointsOffsets { code_points, offsets }
}

fn count_chars(code_points: &[i32], start: usize, end: usize) -> usize {
    code_points[start..end].iter().map(|&c| char_count(c as u32)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn compares_characters() {
        let iterable = compare_two_step(&u("abc d"), &u("abd d")).unwrap();
        assert_eq!(iterable.changes(), &[Range::new(2, 3, 2, 3)]);
        let punctuation = compare_punctuation(&u("a.b,"), &u(",c.")).unwrap();
        assert!(punctuation.unchanged().iter().any(|r| r.end1 - r.start1 == 1));
    }
}
