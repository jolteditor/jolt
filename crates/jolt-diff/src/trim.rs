// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/diff/src/com/intellij/diff/comparison/TrimUtil.kt
// - platform/util/base/multiplatform/src/com/intellij/openapi/util/text/StringsKmp.kt (the whitespace comparisons)

//! Trimming and expanding ranges (`TrimUtil`), and comparing texts by a policy, over UTF-16 text.

use crate::character::{
    is_alphabetic, is_bmp_code_point, is_decimal_digit, is_hiragana_script, is_ideographic, is_javanese_script, is_katakana_script,
    is_thai_script,
};
use crate::iterable::Range;

/// How whitespace counts when comparing (`ComparisonPolicy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ComparisonPolicy {
    #[default]
    Default,
    TrimWhitespaces,
    IgnoreWhitespaces,
}

/// `isSpaceEnterOrTab`: a space, tab or newline.
pub(crate) fn is_space_enter_or_tab(c: u16) -> bool {
    c == b'\n' as u16 || c == b'\t' as u16 || c == b' ' as u16
}

/// `isPunctuation`: ASCII punctuation but `_`.
pub(crate) fn is_punctuation(b: u32) -> bool {
    if b == 95 {
        return false;
    }
    (33..=47).contains(&b) || (58..=64).contains(&b) || (91..=96).contains(&b) || (123..=126).contains(&b)
}

/// `isAlpha`: neither whitespace nor punctuation.
pub(crate) fn is_alpha(c: u32) -> bool {
    !is_white_space_code_point(c) && !is_punctuation(c)
}

/// `isWhiteSpaceCodePoint`.
pub(crate) fn is_white_space_code_point(c: u32) -> bool {
    c < 128 && is_space_enter_or_tab(c as u16)
}

/// `isContinuousScript`: a script written without spaces between words, each character a word.
pub(crate) fn is_continuous_script(c: u32) -> bool {
    if c < 128 || is_decimal_digit(c) {
        return false;
    }
    if !is_bmp_code_point(c) || is_ideographic(c) || !is_alphabetic(c) {
        return true;
    }
    is_hiragana_script(c) || is_katakana_script(c) || is_thai_script(c) || is_javanese_script(c)
}

pub(crate) fn trim_start(text: &[u16], start: usize, end: usize) -> usize {
    trim_start_by(start, end, |i| is_space_enter_or_tab(text[i]))
}

pub(crate) fn trim_end(text: &[u16], start: usize, end: usize) -> usize {
    trim_end_by(start, end, |i| is_space_enter_or_tab(text[i]))
}

/// `trim(text1, text2, range)`: each side's whitespace at both ends dropped.
pub(crate) fn trim_range(text1: &[u16], text2: &[u16], range: Range) -> Range {
    let start1 = trim_start(text1, range.start1, range.end1);
    let end1 = trim_end(text1, start1, range.end1);
    let start2 = trim_start(text2, range.start2, range.end2);
    let end2 = trim_end(text2, start2, range.end2);
    Range::new(start1, end1, start2, end2)
}

/// `expandWhitespaces(text1, text2, range)`: narrowed past equal whitespace at both ends.
pub(crate) fn expand_whitespaces(text1: &[u16], text2: &[u16], range: Range) -> Range {
    let equals = |i1: usize, i2: usize| text1[i1] == text2[i2];
    let ignored = |i: usize| is_space_enter_or_tab(text1[i]);
    let count1 = expand_ignored_forward(range.start1, range.start2, range.end1, range.end2, equals, ignored);
    let (start1, start2) = (range.start1 + count1, range.start2 + count1);
    let count2 = expand_ignored_backward(start1, start2, range.end1, range.end2, equals, ignored);
    Range::new(start1, range.end1 - count2, start2, range.end2 - count2)
}

/// `expandWhitespacesForward`.
pub(crate) fn expand_whitespaces_forward(text1: &[u16], text2: &[u16], start1: usize, start2: usize, end1: usize, end2: usize) -> usize {
    expand_ignored_forward(start1, start2, end1, end2, |i1, i2| text1[i1] == text2[i2], |i| is_space_enter_or_tab(text1[i]))
}

/// `expandWhitespacesBackward`.
pub(crate) fn expand_whitespaces_backward(text1: &[u16], text2: &[u16], start1: usize, start2: usize, end1: usize, end2: usize) -> usize {
    expand_ignored_backward(start1, start2, end1, end2, |i1, i2| text1[i1] == text2[i2], |i| is_space_enter_or_tab(text1[i]))
}

/// `isEquals(text1, text2, range)`.
pub(crate) fn is_equals_range(text1: &[u16], text2: &[u16], range: Range) -> bool {
    text1[range.start1..range.end1] == text2[range.start2..range.end2]
}

/// `isEqualsIgnoreWhitespaces(text1, text2, range)`.
pub(crate) fn is_equals_ignore_whitespaces_range(text1: &[u16], text2: &[u16], range: Range) -> bool {
    equals_ignore_whitespaces(&text1[range.start1..range.end1], &text2[range.start2..range.end2])
}

pub(crate) fn trim_start_by(mut start: usize, end: usize, ignored: impl Fn(usize) -> bool) -> usize {
    while start < end && ignored(start) {
        start += 1;
    }
    start
}

pub(crate) fn trim_end_by(start: usize, mut end: usize, ignored: impl Fn(usize) -> bool) -> usize {
    while start < end && ignored(end - 1) {
        end -= 1;
    }
    end
}

pub(crate) fn expand_by(start1: usize, start2: usize, end1: usize, end2: usize, equals: impl Fn(usize, usize) -> bool) -> Range {
    let count1 = expand_forward_by(start1, start2, end1, end2, &equals);
    let (start1, start2) = (start1 + count1, start2 + count1);
    let count2 = expand_backward_by(start1, start2, end1, end2, &equals);
    Range::new(start1, end1 - count2, start2, end2 - count2)
}

pub(crate) fn expand_forward_by(
    mut start1: usize,
    mut start2: usize,
    end1: usize,
    end2: usize,
    equals: impl Fn(usize, usize) -> bool,
) -> usize {
    let old = start1;
    while start1 < end1 && start2 < end2 && equals(start1, start2) {
        start1 += 1;
        start2 += 1;
    }
    start1 - old
}

pub(crate) fn expand_backward_by(
    start1: usize,
    start2: usize,
    mut end1: usize,
    mut end2: usize,
    equals: impl Fn(usize, usize) -> bool,
) -> usize {
    let old = end1;
    while start1 < end1 && start2 < end2 && equals(end1 - 1, end2 - 1) {
        end1 -= 1;
        end2 -= 1;
    }
    old - end1
}

fn expand_ignored_forward(
    mut start1: usize,
    mut start2: usize,
    end1: usize,
    end2: usize,
    equals: impl Fn(usize, usize) -> bool,
    ignored1: impl Fn(usize) -> bool,
) -> usize {
    let old = start1;
    while start1 < end1 && start2 < end2 && equals(start1, start2) && ignored1(start1) {
        start1 += 1;
        start2 += 1;
    }
    start1 - old
}

fn expand_ignored_backward(
    start1: usize,
    start2: usize,
    mut end1: usize,
    mut end2: usize,
    equals: impl Fn(usize, usize) -> bool,
    ignored1: impl Fn(usize) -> bool,
) -> usize {
    let old = end1;
    while start1 < end1 && start2 < end2 && equals(end1 - 1, end2 - 1) && ignored1(end1 - 1) {
        end1 -= 1;
        end2 -= 1;
    }
    old - end1
}

/// `ComparisonUtil.isEqualTexts`.
pub(crate) fn is_equal_texts(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> bool {
    match policy {
        ComparisonPolicy::Default => text1 == text2,
        ComparisonPolicy::TrimWhitespaces => equals_trim_whitespaces_lines(text1, text2),
        ComparisonPolicy::IgnoreWhitespaces => equals_ignore_whitespaces(text1, text2),
    }
}

/// `ComparisonUtil.isEquals`: `equalsTrimWhitespaces` trims the whole texts, not each line.
pub(crate) fn is_equals(text1: &[u16], text2: &[u16], policy: ComparisonPolicy) -> bool {
    match policy {
        ComparisonPolicy::Default => text1 == text2,
        ComparisonPolicy::TrimWhitespaces => trim_whitespace(text1) == trim_whitespace(text2),
        ComparisonPolicy::IgnoreWhitespaces => equals_ignore_whitespaces(text1, text2),
    }
}

/// The text an equality by `policy` compares: itself, trimmed, or without whitespace (which is
/// what `equalsIgnoreWhitespaces` amounts to).
pub(crate) fn policy_key(text: &[u16], policy: ComparisonPolicy) -> Vec<u16> {
    match policy {
        ComparisonPolicy::Default => text.to_vec(),
        ComparisonPolicy::TrimWhitespaces => trim_whitespace(text).to_vec(),
        ComparisonPolicy::IgnoreWhitespaces => text.iter().copied().filter(|&c| !is_space_enter_or_tab(c)).collect(),
    }
}

fn trim_whitespace(text: &[u16]) -> &[u16] {
    let start = trim_start(text, 0, text.len());
    let end = trim_end(text, start, text.len());
    &text[start..end]
}

/// `CharSequence.equalsIgnoreWhitespaces`.
pub(crate) fn equals_ignore_whitespaces(text1: &[u16], text2: &[u16]) -> bool {
    let (len1, len2) = (text1.len(), text2.len());
    let (mut index1, mut index2) = (0, 0);
    while index1 < len1 && index2 < len2 {
        if text1[index1] == text2[index2] {
            index1 += 1;
            index2 += 1;
            continue;
        }
        let mut skipped = false;
        while index1 != len1 && is_space_enter_or_tab(text1[index1]) {
            skipped = true;
            index1 += 1;
        }
        while index2 != len2 && is_space_enter_or_tab(text2[index2]) {
            skipped = true;
            index2 += 1;
        }
        if !skipped {
            return false;
        }
    }
    text1[index1..].iter().all(|&c| is_space_enter_or_tab(c)) && text2[index2..].iter().all(|&c| is_space_enter_or_tab(c))
}

/// `ComparisonUtil.equalsTrimWhitespaces`: line by line, each trimmed.
fn equals_trim_whitespaces_lines(s1: &[u16], s2: &[u16]) -> bool {
    let newline = b'\n' as u16;
    let (mut index1, mut index2) = (0, 0);
    loop {
        let (end1, last1) = match s1[index1..].iter().position(|&c| c == newline) {
            Some(i) => (index1 + i + 1, false),
            None => (s1.len(), true),
        };
        let (end2, last2) = match s2[index2..].iter().position(|&c| c == newline) {
            Some(i) => (index2 + i + 1, false),
            None => (s2.len(), true),
        };
        if last1 != last2 {
            return false;
        }
        if trim_whitespace(&s1[index1..end1]) != trim_whitespace(&s2[index2..end2]) {
            return false;
        }
        index1 = end1;
        index2 = end2;
        if last1 {
            return true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn compares_by_policy() {
        assert!(equals_ignore_whitespaces(&u("a b\n c"), &u("ab c")));
        assert!(!equals_ignore_whitespaces(&u("ab"), &u("a c")));
        assert!(is_equal_texts(&u(" a \nb"), &u("a\n b "), ComparisonPolicy::TrimWhitespaces));
        assert!(!is_equal_texts(&u("a\n"), &u("a"), ComparisonPolicy::TrimWhitespaces));
        assert_eq!(policy_key(&u(" a b "), ComparisonPolicy::IgnoreWhitespaces), u("ab"));
    }

    #[test]
    fn classifies_words() {
        assert!(is_alpha('x' as u32) && !is_alpha('.' as u32) && is_alpha('_' as u32));
        assert!(is_continuous_script('中' as u32) && !is_continuous_script('é' as u32));
    }
}
