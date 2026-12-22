// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/core-impl/src/com/intellij/openapi/editor/impl/RangeMarkerImpl.java.

//! How a range of a document follows the document's changes.

use crate::editor::Position;
use std::ops::Range;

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
    pub text: std::sync::Arc<str>,
}

/// `RangeMarkerImpl.applyChange` for a marker that isn't greedy: `marker` after `change`, or none
/// when the change leaves it no range.
pub fn apply_change(marker: Range<usize>, change: &DocumentChange) -> Option<Range<usize>> {
    let Range { start, end } = marker;
    let Range { start: offset, end: old_end } = change.range;
    let shift = |at: usize| at + change.inserted - (old_end - offset);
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
        return Some(offset + change.inserted..shift(end));
    }
    if start < offset {
        return Some(start..offset);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(range: Range<usize>, inserted: usize) -> DocumentChange {
        let at = Position { line: 0, column: 0 };
        DocumentChange { start: at, end: at, inserted_lines: 0, range, inserted, text: "x".repeat(inserted).into() }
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
    fn an_empty_marker_moves_only_with_text_before_it() {
        assert_eq!(apply_change(5..5, &change(5..5, 2)), Some(5..5));
        assert_eq!(apply_change(5..5, &change(3..5, 1)), Some(4..4));
        assert_eq!(apply_change(5..5, &change(3..6, 1)), None);
    }
}
