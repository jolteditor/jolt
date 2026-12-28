// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/tests/testSrc/com/intellij/diff/comparison/ComparisonUtilAutoTest.kt
// - platform/diff-impl/tests/testFramework/src/com/intellij/diff/DiffTestFixture.kt (generateText)
// - platform/diff-impl/tests/testFramework/src/com/intellij/diff/DiffTestUtil.kt (assertEqualsCharSequences)

//! IntelliJ's comparison test with random texts (`ComparisonUtilAutoTest`), and the same for patches: what is told to be
//! unchanged must be the same on both sides, and a patch must make the changed text.

use std::cell::RefCell;

use rand::prelude::*;

use super::{POLICIES, check_line_consistency};
use crate::by_word::DiffFragment;
use crate::manager::{self, InnerFragmentsPolicy, LineFragment, LineOffsets};
use crate::patch::{self, FilePatch, PatchContent, PatchHunk, PatchStatus};
use crate::patch_applier::{self, ApplyStatus};
use crate::ranges_builder;
use crate::trim::ComparisonPolicy;

const MAX_LENGTH: usize = 300;
const INNER_POLICIES: [InnerFragmentsPolicy; 2] = [InnerFragmentsPolicy::Words, InnerFragmentsPolicy::Chars];

/// Runs a check on pairs of texts. `RUNS` and `SEED` pick others than the test does by itself.
fn try_texts(check: impl Fn(&str, &str)) {
    let number = |name: &str, default: u64| std::env::var(name).ok().and_then(|value| value.parse().ok()).unwrap_or(default);
    let first = number("SEED", 0);
    for seed in first..first + number("RUNS", 200) {
        let mut random = StdRng::seed_from_u64(seed);
        let has_pairs = random.random();
        let before = text(&mut random, MAX_LENGTH, has_pairs);
        // IntelliJ's test compares texts that have nothing to do with each other. Changed ones are what a user sees.
        let after = if random.random() { text(&mut random, MAX_LENGTH, has_pairs) } else { edited(&before, &mut random, has_pairs) };
        let texts = Texts(seed, &before, &after);
        check(&before, &after);
        drop(texts);
    }
}

/// Tells the texts if a check fails.
struct Texts<'a>(u64, &'a str, &'a str);

impl Drop for Texts<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("seed {}\nbefore: {:?}\nafter: {:?}", self.0, self.1, self.2);
        }
    }
}

/// `generateText`, with characters that take two units in UTF-16 if it `has_pairs`.
fn text(random: &mut StdRng, max_length: usize, has_pairs: bool) -> String {
    const CHARS: [char; 16] =
        ['\n', '\n', '\t', ' ', ' ', '.', '<', '!', 'i', 'j', 'k', 'l', '\u{1f600}', '\u{1f601}', '\u{1f52b}', '\u{1f468}'];
    let chars = if has_pairs { &CHARS[..] } else { &CHARS[..12] };
    (0..random.random_range(0..=max_length)).map(|_| *chars.choose(random).expect("a character")).collect()
}

/// The text with a few places changed.
fn edited(before: &str, random: &mut StdRng, has_pairs: bool) -> String {
    let mut chars: Vec<char> = before.chars().collect();
    for _ in 0..random.random_range(0..6) {
        let start = random.random_range(0..=chars.len());
        let end = (start + random.random_range(0..12)).min(chars.len());
        let new = text(random, 12, has_pairs);
        chars.splice(start..end, new.chars());
    }
    chars.into_iter().collect()
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn is_space(unit: u16) -> bool {
    [' ', '\t', '\n'].map(|c| c as u16).contains(&unit)
}

/// `isEqualsCharSequences`.
fn is_equal(a: &[u16], b: &[u16], ignores_spaces: bool) -> bool {
    let without = |text: &[u16]| text.iter().copied().filter(|unit| !ignores_spaces || !is_space(*unit)).collect::<Vec<_>>();
    without(a) == without(b)
}

/// `assertEqualsCharSequences`.
fn check_equal(a: &[u16], b: &[u16], ignores_spaces: bool, skips_newline: bool) {
    let stripped = |text: &[u16]| text.strip_suffix(&['\n' as u16]).unwrap_or(text).to_vec();
    let is_same = is_equal(a, b, ignores_spaces) || skips_newline && !ignores_spaces && (stripped(a) == b || a == stripped(b));
    assert!(is_same, "told unchanged: {:?} and {:?}", String::from_utf16_lossy(a), String::from_utf16_lossy(b));
}

/// `checkValidRanges`, for changes as offsets of both sides.
fn check_ranges(a: &[u16], b: &[u16], changes: &[[usize; 4]], policy: ComparisonPolicy, skips_newline: bool) {
    let ignores_unchanged = policy != ComparisonPolicy::Default;
    let mut changed = [vec![false; a.len()], vec![false; b.len()]];
    let mut last = (0, 0);
    for &[start1, end1, start2, end2] in changes {
        check_equal(&a[last.0..start1], &b[last.1..start2], ignores_unchanged, skips_newline);
        if !skips_newline {
            let is_same = is_equal(&a[start1..end1], &b[start2..end2], policy == ComparisonPolicy::IgnoreWhitespaces);
            assert!(!is_same, "told changed: {start1}..{end1} and {start2}..{end2}");
        }
        changed[0][start1..end1].fill(true);
        changed[1][start2..end2].fill(true);
        last = (end1, end2);
    }
    check_equal(&a[last.0..], &b[last.1..], ignores_unchanged, skips_newline);
    // `checkCodePoints`: the two units of a character go together.
    for (text, changed) in [a, b].into_iter().zip(&changed) {
        for index in 1..text.len() {
            if (0xd800..0xdc00).contains(&text[index - 1]) && (0xdc00..0xe000).contains(&text[index]) {
                assert_eq!(changed[index - 1], changed[index], "half a character at {index}");
            }
        }
    }
}

/// `checkResultWord` and `checkResultChar`.
fn check_fragments(a: &[u16], b: &[u16], fragments: &[DiffFragment], policy: ComparisonPolicy) {
    super::check_consistency(fragments);
    for pair in fragments.windows(2) {
        assert!(pair[0].end_offset1 != pair[1].start_offset1 || pair[0].end_offset2 != pair[1].start_offset2, "two changes that touch");
    }
    let changes: Vec<_> = fragments.iter().map(|f| [f.start_offset1, f.end_offset1, f.start_offset2, f.end_offset2]).collect();
    check_ranges(a, b, &changes, policy, false);
}

/// `checkResultLine`.
fn check_lines(a: &[u16], b: &[u16], fragments: &[LineFragment], policy: ComparisonPolicy, is_squashed: bool) {
    check_line_consistency(fragments, a, b);
    for pair in fragments.windows(2) {
        let touches = pair[0].end_line1 == pair[1].start_line1 && pair[0].end_line2 == pair[1].start_line2;
        assert!(!is_squashed || !touches, "two blocks that touch");
    }
    for fragment in fragments {
        if let Some(inner) = &fragment.inner_fragments {
            let (a, b) = (&a[fragment.start_offset1..fragment.end_offset1], &b[fragment.start_offset2..fragment.end_offset2]);
            check_fragments(a, b, inner, policy);
        }
    }
    let changes: Vec<_> = fragments.iter().map(|f| [f.start_offset1, f.end_offset1, f.start_offset2, f.end_offset2]).collect();
    check_ranges(a, b, &changes, policy, true);
    // `checkCantTrimLines`: the lines at a block's ends are changed ones.
    let (offsets1, offsets2) = (LineOffsets::new(a), LineOffsets::new(b));
    for f in fragments.iter().filter(|f| f.start_line1 != f.end_line1 && f.start_line2 != f.end_line2) {
        for (line1, line2) in [(f.start_line1, f.start_line2), (f.end_line1 - 1, f.end_line2 - 1)] {
            let line1 = &a[offsets1.line_start(line1)..offsets1.line_end(line1)];
            let line2 = &b[offsets2.line_start(line2)..offsets2.line_end(line2)];
            // `checkNonEqualsIfLongEnough`: blocks that touch may have such lines.
            let is_short = |line: &[u16]| line.iter().filter(|unit| !is_space(**unit)).count() <= 3;
            if !is_squashed && (policy != ComparisonPolicy::IgnoreWhitespaces || is_short(line1) || is_short(line2)) {
                continue;
            }
            assert!(
                !manager::texts_equal(line1, line2, policy),
                "a block ends with an unchanged line: {:?}",
                String::from_utf16_lossy(line1)
            );
        }
    }
}

/// `testChar`, `testWord`.
#[test]
fn characters_and_words() {
    try_texts(|before, after| {
        let (a, b) = (units(before), units(after));
        for policy in POLICIES {
            check_fragments(&a, &b, &manager::compare_chars(&a, &b, policy).unwrap(), policy);
            check_fragments(&a, &b, &manager::compare_words(&a, &b, policy).unwrap(), policy);
        }
    });
}

/// `testLine`, `testLineSquashed`, `testLineTrimSquashed`.
#[test]
fn lines() {
    try_texts(|before, after| {
        let (a, b) = (units(before), units(after));
        for policy in POLICIES {
            for inner in INNER_POLICIES {
                let fragments = manager::compare_lines_inner(&a, &b, policy, inner).unwrap();
                check_lines(&a, &b, &fragments, policy, false);
                check_lines(&a, &b, &manager::squash(&fragments), policy, true);
                check_lines(&a, &b, &manager::process_blocks(&fragments, &a, &b, policy, true, true), policy, true);
            }
        }
    });
}

/// The changes the gutter shows: with them, the base's lines become the document's.
#[test]
fn gutter_changes() {
    try_texts(|before, after| {
        let (a, b): (Vec<&str>, Vec<&str>) = (before.split('\n').collect(), after.split('\n').collect());
        let ranges = ranges_builder::create_ranges(&units(after), &units(before));
        let (mut made, mut done) = (Vec::<&str>::new(), 0);
        for range in &ranges {
            made.extend(&a[done..range.start1]);
            assert_eq!(made.len(), range.start2);
            made.extend(&b[range.start2..range.end2]);
            done = range.end1;
        }
        made.extend(&a[done..]);
        assert_eq!(made, b);
        ranges_builder::create_inner_ranges(&units(after), &units(before), &ranges);
    });
}

/// A patch makes the changed text, also where lines before its places came or went.
#[test]
fn patches() {
    try_texts(|before, after| {
        // Without any lines around, lines added at the end can't tell that the text has no line break there anymore.
        for context in [1, 2, patch::CONTEXT_LINES] {
            let hunks = patch::hunks(before, after, context);
            let applied = patch_applier::apply(before, &hunks).expect("its own text takes it");
            assert_eq!((applied.text.as_str(), applied.status), (after, ApplyStatus::Success), "{context} lines around");
            // To a text it wasn't made for, it may do what it finds best, but must end.
            patch_applier::apply_somehow(after, &hunks);
            patch_applier::apply_somehow(&before.replace('i', "j"), &hunks);
        }
        let whole = |content| match content {
            PatchContent::Text(hunks) => hunks,
            PatchContent::Binary { .. } => Vec::<PatchHunk>::new(),
        };
        assert_eq!(patch_applier::apply("", &whole(patch::added(after))).expect("nothing is in the way").text, after);
        assert_eq!(patch_applier::apply(before, &whole(patch::deleted(before))).expect("its own text").text, "");
    });
}

/// Git applies a written patch, and gets the changed texts too.
#[test]
fn patches_for_git() {
    let folder = std::env::temp_dir().join(format!("jolt-diff-patches-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder for the test");
    let files = RefCell::new(Vec::new());
    try_texts(|before, after| {
        let mut files = files.borrow_mut();
        let name = format!("{}.txt", files.len());
        let (status, content) = match files.len() % 8 {
            0 => (PatchStatus::Added { is_executable: false }, patch::added(after)),
            1 => (PatchStatus::Deleted, patch::deleted(before)),
            _ => (PatchStatus::Modified, PatchContent::Text(patch::hunks(before, after, patch::CONTEXT_LINES))),
        };
        if !matches!(status, PatchStatus::Added { .. }) {
            std::fs::write(folder.join(&name), before).expect("it can be written");
        }
        let expected = (status != PatchStatus::Deleted).then(|| after.to_owned());
        files.push((FilePatch { names: [name.clone(), name], versions: [None, None], status, content }, expected));
    });
    let (patches, expected): (Vec<_>, Vec<_>) = files.into_inner().into_iter().filter(|(file, _)| file.content != unchanged()).unzip();
    std::fs::write(folder.join("all.patch"), patch::write(&patches, Some("All of them"))).expect("it can be written");
    let mut git = std::process::Command::new("git");
    // Not a part of a repository around the folder.
    git.args(["-c", "core.autocrlf=false", "apply", "--whitespace=nowarn", "all.patch"])
        .env("GIT_CEILING_DIRECTORIES", std::env::temp_dir());
    let output = git.current_dir(&folder).output().expect("git is there");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    for (file, expected) in patches.iter().zip(expected) {
        assert_eq!(std::fs::read_to_string(folder.join(&file.names[1])).ok(), expected, "{}", file.names[1]);
    }
    std::fs::remove_dir_all(&folder).expect("it is ours");
}

fn unchanged() -> PatchContent {
    PatchContent::Text(Vec::new())
}
