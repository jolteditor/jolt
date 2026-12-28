// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/tests/testSrc/com/intellij/diff/comparison/ComparisonTestUtil.kt
// - platform/diff-impl/tests/testFramework/src/com/intellij/diff/DiffTestUtil.kt (parseSource, parseMatching, parseLineMatching)

//! IntelliJ's comparison tests (`ComparisonTestUtil`), run against the port: each case's text,
//! its expected changes or changed characters for each policy, and the checks of its kind.

mod cases;
mod random;

use crate::by_char;
use crate::by_word::{self, DiffFragment};
use crate::manager::{self, InnerFragmentsPolicy, LineFragment, LineOffsets};
use crate::trim::ComparisonPolicy;

/// `TestType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Line,
    LineInner,
    Word,
    Char,
    CharRaw,
    CharSmart,
    Splitter,
}

/// Which policies a run checks (`testAll`, `testDefault`, …).
#[derive(Debug, Clone, Copy)]
pub(super) enum Run {
    All,
    Default,
    Trim,
    Ignore,
}

/// An expected change: its start and end on each side, as lines or offsets.
type Change = (usize, usize, usize, usize);

pub(super) struct Case {
    pub test: &'static str,
    pub kind: Kind,
    pub before: &'static str,
    pub after: &'static str,
    /// `plainSource`: `_` stays `_` rather than becoming a newline.
    pub plain: bool,
    /// The changed characters (or lines) for the default, trim and ignore policies.
    pub matchings: [Option<(&'static str, &'static str)>; 3],
    /// The expected changes, as line or offset ranges.
    pub changes: [Option<&'static [Change]>; 3],
    pub run: Run,
    pub squash: bool,
    pub trim: bool,
}

const POLICIES: [ComparisonPolicy; 3] = [ComparisonPolicy::Default, ComparisonPolicy::TrimWhitespaces, ComparisonPolicy::IgnoreWhitespaces];

/// `PolicyData.get`: ignore falls back to trim, which falls back to default.
fn for_policy<T: Copy>(data: &[Option<T>; 3], policy: usize) -> Option<T> {
    match policy {
        2 => data[2].or(data[1]).or(data[0]),
        1 => data[1].or(data[0]),
        _ => data[0],
    }
}

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `parseSource`.
fn parse_source(s: &str) -> Vec<u16> {
    u16s(&s.replace('_', "\n"))
}

/// `parseMatching`: each character but a space changed, `.` skipped.
fn parse_matching(matching: &str, text: &[u16]) -> Vec<bool> {
    let pattern: Vec<u16> = matching.encode_utf16().filter(|&c| c != '.' as u16).collect();
    assert_eq!(pattern.len(), text.len(), "matching length");
    pattern.iter().map(|&c| c != ' ' as u16).collect()
}

/// `parseLineMatching`: a line changed when its pattern has anything but spaces and `_`.
fn parse_line_matching(matching: &str, text: &[u16]) -> Vec<bool> {
    let matching: Vec<u16> = matching.encode_utf16().collect();
    assert_eq!(matching.len(), text.len(), "line matching length");
    let mut set = Vec::new();
    let mut index = 0;
    while index < matching.len() {
        let end = matching[index..].iter().position(|&c| c == '_' as u16 || c == '*' as u16).map_or(matching.len(), |i| index + i + 1);
        let line = &matching[index..end];
        set.push(line.iter().any(|&c| c != ' ' as u16 && c != '_' as u16));
        index = end;
    }
    set
}

fn trimmed(mut set: Vec<bool>) -> Vec<bool> {
    while set.last() == Some(&false) {
        set.pop();
    }
    set
}

fn set_of(ranges: impl Iterator<Item = (usize, usize)>) -> Vec<bool> {
    let mut set = Vec::new();
    for (start, end) in ranges {
        if end > set.len() {
            set.resize(end, false);
        }
        set[start..end].fill(true);
    }
    trimmed(set)
}

fn check_line_offsets(text: &[u16], offsets: &LineOffsets, start_line: usize, end_line: usize, start: usize, end: usize) {
    if start_line != end_line {
        assert_eq!(offsets.line_start(start_line), start);
        let mut offset = offsets.line_end(end_line - 1);
        if offset < text.len() {
            offset += 1;
        }
        assert_eq!(offset, end);
    } else {
        let offset = if start_line == offsets.line_count() { text.len() } else { offsets.line_start(start_line) };
        assert_eq!((offset, offset), (start, end));
    }
}

fn check_line_consistency(fragments: &[LineFragment], before: &[u16], after: &[u16]) {
    let (offsets1, offsets2) = (LineOffsets::new(before), LineOffsets::new(after));
    for f in fragments {
        assert!(f.start_line1 <= f.end_line1 && f.start_line2 <= f.end_line2);
        assert!(f.start_line1 != f.end_line1 || f.start_line2 != f.end_line2);
        assert!(f.end_line1 <= offsets1.line_count() && f.end_line2 <= offsets2.line_count());
        check_line_offsets(before, &offsets1, f.start_line1, f.end_line1, f.start_offset1, f.end_offset1);
        check_line_offsets(after, &offsets2, f.start_line2, f.end_line2, f.start_offset2, f.end_offset2);
        if let Some(inner) = &f.inner_fragments {
            check_consistency(inner);
        }
    }
}

fn check_consistency(fragments: &[DiffFragment]) {
    for f in fragments {
        assert!(f.start_offset1 <= f.end_offset1 && f.start_offset2 <= f.end_offset2);
        assert!(f.start_offset1 != f.end_offset1 || f.start_offset2 != f.end_offset2);
    }
}

fn check_diff(fragments: &[DiffFragment], case: &Case, policy: usize, before: &[u16], after: &[u16], context: &str) {
    check_consistency(fragments);
    if let Some((m1, m2)) = for_policy(&case.matchings, policy) {
        let expected1 = trimmed(parse_matching(m1, before));
        let expected2 = trimmed(parse_matching(m2, after));
        assert_eq!(set_of(fragments.iter().map(|f| (f.start_offset1, f.end_offset1))), expected1, "{context}: before");
        assert_eq!(set_of(fragments.iter().map(|f| (f.start_offset2, f.end_offset2))), expected2, "{context}: after");
    }
    if let Some(changes) = for_policy(&case.changes, policy) {
        let actual: Vec<_> = fragments.iter().map(|f| (f.start_offset1, f.end_offset1, f.start_offset2, f.end_offset2)).collect();
        assert_eq!(actual, changes, "{context}: changes");
    }
}

fn check_lines(fragments: &[LineFragment], case: &Case, policy: usize, before: &[u16], after: &[u16], context: &str) {
    if let Some((m1, m2)) = for_policy(&case.matchings, policy) {
        let expected1 = trimmed(parse_line_matching(m1, before));
        let expected2 = trimmed(parse_line_matching(m2, after));
        assert_eq!(set_of(fragments.iter().map(|f| (f.start_line1, f.end_line1))), expected1, "{context}: before lines");
        assert_eq!(set_of(fragments.iter().map(|f| (f.start_line2, f.end_line2))), expected2, "{context}: after lines");
    }
    if let Some(changes) = for_policy(&case.changes, policy) {
        let actual: Vec<_> = fragments.iter().map(|f| (f.start_line1, f.end_line1, f.start_line2, f.end_line2)).collect();
        assert_eq!(actual, changes, "{context}: line changes");
    }
}

fn run_case(case: &Case, policy: usize) {
    let (before, after) =
        if case.plain { (u16s(case.before), u16s(case.after)) } else { (parse_source(case.before), parse_source(case.after)) };
    let p = POLICIES[policy];
    let context = format!("{} ({:?}, {:?}) {:?} - {:?}", case.test, case.kind, p, case.before, case.after);
    assert!(for_policy(&case.changes, policy).is_some() || for_policy(&case.matchings, policy).is_some(), "{context}: nothing to check");
    match case.kind {
        Kind::Line => {
            let fragments = manager::compare_lines(&before, &after, p).unwrap();
            check_line_consistency(&fragments, &before, &after);
            check_lines(&fragments, case, policy, &before, &after, &context);
        }
        Kind::LineInner => {
            let raw = manager::compare_lines_inner(&before, &after, p, InnerFragmentsPolicy::Words).unwrap();
            let fragments = manager::squash(&raw);
            assert_eq!(fragments.len(), 1, "{context}: one block");
            let fragment = &fragments[0];
            assert!(fragment.start_offset1 == 0 && fragment.start_offset2 == 0);
            assert!(fragment.end_offset1 == before.len() && fragment.end_offset2 == after.len());
            check_diff(fragment.inner_fragments.as_ref().expect("inner fragments"), case, policy, &before, &after, &context);
            let words = manager::compare_words(&before, &after, p).unwrap();
            check_diff(&words, case, policy, &before, &after, &format!("{context} words"));
        }
        Kind::Word => {
            let words = manager::compare_words(&before, &after, p).unwrap();
            check_diff(&words, case, policy, &before, &after, &context);
        }
        Kind::Char | Kind::CharSmart | Kind::CharRaw => {
            if case.kind != Kind::CharRaw {
                let chars = manager::compare_chars(&before, &after, p).unwrap();
                check_diff(&chars, case, policy, &before, &after, &context);
            }
            if case.kind != Kind::CharSmart && p == ComparisonPolicy::Default {
                let raw = by_word::convert_into_diff_fragments(&by_char::compare(&before, &after).unwrap());
                check_diff(&raw, case, policy, &before, &after, &format!("{context} raw"));
            }
        }
        Kind::Splitter => {
            let fragments = manager::compare_lines_inner(&before, &after, p, InnerFragmentsPolicy::Words).unwrap();
            check_line_consistency(&fragments, &before, &after);
            let fragments = manager::process_blocks(&fragments, &before, &after, p, case.squash, case.trim);
            check_line_consistency(&fragments, &before, &after);
            if let Some(changes) = for_policy(&case.changes, policy) {
                let actual: Vec<_> = fragments.iter().map(|f| (f.start_line1, f.end_line1, f.start_line2, f.end_line2)).collect();
                assert_eq!(actual, changes, "{context}: split changes");
            }
        }
    }
}

#[test]
fn intellij_comparison_cases() {
    let mut failures = Vec::new();
    for case in cases::CASES {
        let policies: &[usize] = match case.run {
            Run::All => &[0, 1, 2],
            Run::Default => &[0],
            Run::Trim => &[1],
            Run::Ignore => &[2],
        };
        for &policy in policies {
            let result = std::panic::catch_unwind(|| run_case(case, policy));
            if let Err(error) = result {
                let message = error.downcast_ref::<String>().cloned().or_else(|| error.downcast_ref::<&str>().map(|s| s.to_string()));
                failures.push(message.unwrap_or_default());
            }
        }
    }
    assert!(failures.is_empty(), "{} of IntelliJ's cases failed:\n{}", failures.len(), failures.join("\n\n"));
}
