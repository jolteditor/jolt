// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/core-impl/src/com/intellij/openapi/editor/impl/RangeMarkerImpl.java.

//! How a range of a document follows the document's changes.

use crate::editor::Position;
use std::ops::Range;
use std::sync::Arc;

/// A change of a document's text (`DocumentEvent`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentChange {
    /// The replaced text's ends, before the change.
    pub start: Position,
    pub end: Position,
    /// The line breaks in the new text.
    pub inserted_lines: usize,
    /// The replaced text's character offsets (`getOffset`, `getOldLength`).
    pub range: Range<usize>,
    /// The new text's length in characters (`getNewLength`).
    pub inserted: usize,
    /// The new text (`getNewFragment`).
    pub text: Arc<str>,
    /// What of it differs from the replaced text.
    pub parts: ChangeParts,
}

/// The smaller changes that one of several lines comes to. Editor actions change a text at once for undoing it, where IntelliJ's
/// make a change at each line or caret, or move lines, and the ranges in between stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeParts(Option<Arc<Parts>>);

#[derive(Debug, Default, PartialEq, Eq)]
struct Parts {
    /// The replaced text's lines up to here change places with those after them (`DocumentEx.moveText`).
    swapped_at: Option<usize>,
    /// The characters that are replaced then, in order, and how many are there instead.
    replaced: Vec<(Range<usize>, usize)>,
}

/// The longest texts that are compared: this is done while the user types.
const MOST_COMPARED: usize = 400_000;
/// The most lines among which moved ones are looked for.
const MOST_MOVED: usize = 1_000;

impl ChangeParts {
    /// What differs between the text `old`, which starts at the offset `start`, and the `new` one in its place.
    pub(crate) fn between(start: usize, old: &str, new: &str) -> Self {
        if old.is_empty() || new.is_empty() {
            return Self::default();
        }
        let whole = |old: &str, new: &str| {
            let replaced = trimmed(start, old, new).into_iter().collect();
            Self(Some(Arc::new(Parts { swapped_at: None, replaced })))
        };
        if !old.contains('\n') || !new.contains('\n') || old.len() + new.len() > MOST_COMPARED {
            return whole(old, new);
        }
        let (old_lines, new_lines): (Vec<_>, Vec<_>) = (old.split('\n').collect(), new.split('\n').collect());
        if let Some(replaced) = by_line(start, &old_lines, &new_lines) {
            return Self(Some(Arc::new(Parts { swapped_at: None, replaced })));
        }
        // With their breaks, as the last line may have none.
        let (old_lines, new_lines): (Vec<_>, Vec<_>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
        if let Some(first) = moved_lines(&old_lines, &new_lines) {
            let (upper, lower) = old_lines.split_at(first);
            let swapped_at = Some(start + upper.iter().map(|line| line.chars().count()).sum::<usize>());
            let swapped: Vec<_> = lower.iter().chain(upper).copied().collect();
            // Only the indentation differs.
            let replaced = lines_apart(start, 0, &swapped, &new_lines).collect();
            return Self(Some(Arc::new(Parts { swapped_at, replaced })));
        }
        whole(old, new)
    }
}

/// `OptimizedTextReplacement`: what is the same at the start and then at the end isn't replaced.
fn trimmed(start: usize, old: &str, new: &str) -> Option<(Range<usize>, usize)> {
    let same = |pair: &(char, char)| pair.0 == pair.1;
    let (mut before, mut bytes) = (0, 0);
    for (character, _) in old.chars().zip(new.chars()).take_while(same) {
        before += 1;
        bytes += character.len_utf8();
    }
    let (old, new) = (&old[bytes..], &new[bytes..]);
    let after = old.chars().rev().zip(new.chars().rev()).take_while(same).count();
    let (removed, inserted) = (old.chars().count() - after, new.chars().count() - after);
    (removed > 0 || inserted > 0).then(|| (start + before..start + before + removed, inserted))
}

/// What differs in each of as many lines, the first starting at `start`, with `between` characters from one to the next.
fn lines_apart<'a>(start: usize, between: usize, old: &'a [&str], new: &'a [&str]) -> impl Iterator<Item = (Range<usize>, usize)> + 'a {
    old.iter()
        .zip(new)
        .scan(start, move |at, (old, new)| {
            let from = *at;
            *at += old.chars().count() + between;
            Some(trimmed(from, old, new))
        })
        .flatten()
}

/// What differs in each line, if they are the same lines for the most part: at least half of their characters are left.
fn by_line(start: usize, old: &[&str], new: &[&str]) -> Option<Vec<(Range<usize>, usize)>> {
    if old.len() != new.len() {
        return None;
    }
    let signs = |line: &str| line.chars().filter(|character| !character.is_whitespace()).count();
    let changed = || old.iter().zip(new).filter(|(old, new)| old != new);
    let left = |(old, new): (&&str, &&str)| {
        let removed = trimmed(0, old, new).map_or(0..0, |(removed, _)| removed);
        signs(old) - old.chars().skip(removed.start).take(removed.len()).filter(|character| !character.is_whitespace()).count()
    };
    let (all, left) = (changed().map(|(old, _)| signs(old)).sum::<usize>(), changed().map(left).sum::<usize>());
    (2 * left >= all).then(|| lines_apart(start, 1, old, new).collect())
}

/// How many of the first lines come after the others in the new text, but for their indentation.
fn moved_lines(old: &[&str], new: &[&str]) -> Option<usize> {
    if old.len() != new.len() || old.len() > MOST_MOVED {
        return None;
    }
    let same = |first: usize| old[first..].iter().chain(&old[..first]).zip(new).all(|(old, new)| old.trim() == new.trim());
    (1..old.len()).find(|first| same(*first))
}

/// `RangeMarkerImpl.applyChange` for a marker that isn't greedy: `marker` after `change`, or none
/// when the change leaves it no range.
pub fn apply_change(marker: Range<usize>, change: &DocumentChange) -> Option<Range<usize>> {
    follow(marker, change, moved)
}

/// Takes a marker through the parts of a change, by what `apply` does for each.
fn follow(
    marker: Range<usize>,
    change: &DocumentChange,
    apply: impl Fn(Range<usize>, &Range<usize>, usize) -> Option<Range<usize>>,
) -> Option<Range<usize>> {
    let Some(parts) = &change.parts.0 else { return apply(marker, &change.range, change.inserted) };
    let swapped = match parts.swapped_at {
        Some(middle) => swap(marker, &change.range, middle),
        None => marker,
    };
    // From the last, so that the others' places stay as they are.
    parts.replaced.iter().rev().try_fold(swapped, |marker, (range, inserted)| apply(marker, range, *inserted))
}

/// Where a marker is once the parts of `range` before and from `middle` on have changed places. One that isn't in either stays.
fn swap(marker: Range<usize>, range: &Range<usize>, middle: usize) -> Range<usize> {
    let Range { start, end } = marker;
    if range.start <= start && end <= middle && start < middle {
        let by = range.end - middle;
        start + by..end + by
    } else if middle <= start && end <= range.end && start < range.end {
        let by = middle - range.start;
        start - by..end - by
    } else {
        marker
    }
}

/// [`apply_change`] for `inserted` characters in the place of `replaced`.
pub fn moved(marker: Range<usize>, replaced: &Range<usize>, inserted: usize) -> Option<Range<usize>> {
    let Range { start, end } = marker;
    let Range { start: offset, end: old_end } = *replaced;
    let shift = |at: usize| at + inserted - (old_end - offset);
    if start == end {
        // `processIfOnePoint`.
        return match () {
            () if offset < start && start < old_end => None,
            () if start > old_end || (start == old_end && old_end > offset) => Some(shift(start)..shift(start)),
            () => Some(marker),
        };
    }
    // Changes after the end.
    if offset >= end {
        return Some(marker);
    }
    // Changes before the start.
    if start >= old_end {
        return Some(shift(start)..shift(end));
    }
    // Changes inside the marker's area.
    if start <= offset && old_end <= end {
        return Some(start..shift(end));
    }
    // Replacing its prefix or suffix.
    if offset <= start && old_end < end {
        return Some(offset + inserted..shift(end));
    }
    if start < offset {
        return Some(start..offset);
    }
    None
}

/// `RangeMarkerImpl.applyChange` for a marker that is greedy on both sides: what is put at its ends becomes a part of it.
pub fn apply_change_greedily(marker: Range<usize>, change: &DocumentChange) -> Option<Range<usize>> {
    follow(marker, change, moved_greedily)
}

fn moved_greedily(marker: Range<usize>, replaced: &Range<usize>, inserted: usize) -> Option<Range<usize>> {
    let Range { start, end } = marker;
    let touches = replaced.start <= end && start <= replaced.end;
    let inside = start <= replaced.start && replaced.end <= end;
    if if start == end { touches && replaced.is_empty() } else { inside } {
        return Some(start..end + inserted - replaced.len());
    }
    if start < end && replaced.start <= start && replaced.end == start {
        // Replacing up to its start.
        return Some(replaced.start + inserted..end + inserted - replaced.len());
    }
    if start < end && replaced.end >= end && replaced.start == end {
        return Some(start..end);
    }
    moved(marker, replaced, inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(range: Range<usize>, inserted: usize) -> DocumentChange {
        let at = Position { line: 0, column: 0 };
        let (text, parts) = ("x".repeat(inserted).into(), Default::default());
        DocumentChange { start: at, end: at, inserted_lines: 0, range, inserted, text, parts }
    }

    /// Where the marked parts of `old` are in the new text, if anywhere.
    fn after(old: &str, new: &str, marked: &[&str]) -> Vec<Option<String>> {
        // The text is at offset 3 of its document.
        let mut change = change(3..3 + old.chars().count(), new.chars().count());
        change.parts = ChangeParts::between(3, old, new);
        let text: Vec<char> = "...".chars().chain(new.chars()).chain("...".chars()).collect();
        let places = marked.iter().map(|marked| {
            let start = 3 + old[..old.find(marked).unwrap()].chars().count();
            apply_change(start..start + marked.chars().count(), &change)
        });
        places.map(|place| place.map(|place| text[place].iter().collect())).collect()
    }

    fn some(texts: &[&str]) -> Vec<Option<String>> {
        texts.iter().map(|text| Some(text.to_string())).collect()
    }

    #[test]
    fn markers_stay_with_lines_that_change_a_little() {
        assert_eq!(after("one\n  two\nthré", "    one\n      two\n    thré", &["one", "two", "thré"]), some(&["one", "two", "thré"]));
        assert_eq!(after("ab c\nd\nef g", "aXb c\nd\neXf g", &["ab", "d", "ef", "g"]), some(&["aXb", "d", "eXf", "g"]));
        assert_eq!(after("one", "ONE", &["one"]), some(&["ONE"]));
        // The change ends at the last line's start.
        assert_eq!(after("one\ntwo\n", "  one\n  two\n  ", &["one", "two"]), some(&["one", "two"]));
        assert_eq!(after("  one\n  two\n  ", "one\ntwo\n", &["one", "two"]), some(&["one", "two"]));
        // Other lines.
        assert_eq!(after("a one\nb two\nc three", "a one\nx\nc three", &["one", "b two", "three"]), some(&["one", "x", "three"]));
        assert_eq!(after("one\ntwo\nthree\n", "two\nfour\nfive\nsix\n", &["two"]), [None]);
    }

    #[test]
    fn markers_go_with_moved_lines() {
        assert_eq!(after("one\n  two\nthree\n", "  two\nthree\none\n", &["one", "two", "three"]), some(&["one", "two", "three"]));
        assert_eq!(after("one\ntwo {\n", "two {\n  one\n", &["one", "two"]), some(&["one", "two"]));
        assert_eq!(after("one\ntwo", "two\none", &["one", "two"]), some(&["one", "two"]));
    }

    #[test]
    fn a_marker_follows_changes_around_and_inside_it() {
        assert_eq!(apply_change(5..8, &change(8..8, 3)), Some(5..8));
        assert_eq!(apply_change(5..8, &change(5..5, 3)), Some(8..11));
        assert_eq!(apply_change(5..8, &change(0..2, 0)), Some(3..6));
        assert_eq!(apply_change(5..8, &change(6..7, 4)), Some(5..11));
        assert_eq!(apply_change(5..8, &change(3..6, 1)), Some(4..6));
        assert_eq!(apply_change(5..8, &change(7..9, 1)), Some(5..7));
        assert_eq!(apply_change(5..8, &change(4..9, 1)), None);
    }

    #[test]
    fn a_greedy_marker_takes_in_what_is_put_at_its_ends() {
        assert_eq!(apply_change_greedily(5..8, &change(5..5, 3)), Some(5..11));
        assert_eq!(apply_change_greedily(5..8, &change(8..8, 3)), Some(5..11));
        assert_eq!(apply_change_greedily(5..5, &change(5..5, 3)), Some(5..8));
        assert_eq!(apply_change_greedily(5..8, &change(5..8, 0)), Some(5..5));
        assert_eq!(apply_change_greedily(5..8, &change(3..5, 1)), Some(4..7));
        assert_eq!(apply_change_greedily(5..8, &change(8..9, 4)), Some(5..8));
        assert_eq!(apply_change_greedily(5..8, &change(0..2, 0)), Some(3..6));
        assert_eq!(apply_change_greedily(5..8, &change(4..9, 1)), None);
    }

    #[test]
    fn an_empty_marker_moves_only_with_text_before_it() {
        assert_eq!(apply_change(5..5, &change(5..5, 2)), Some(5..5));
        assert_eq!(apply_change(5..5, &change(3..5, 1)), Some(4..4));
        assert_eq!(apply_change(5..5, &change(3..6, 1)), None);
    }
}
