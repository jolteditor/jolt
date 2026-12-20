// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/Range.kt
// - platform/diff-impl/src/com/intellij/openapi/vcs/ex/RangesBuilder.kt
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerDrawUtil.java
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerColorScheme.kt

//! The lines a document changed against its VCS base (`LineStatusTracker`'s ranges), and how
//! the gutter marks them in the New UI: rounded bars beside the folding outline.

use similar::{DiffTag, TextDiff};

/// A changed range (`Range`): the document's lines `line1..line2` replace the base's
/// `vcs_line1..vcs_line2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineStatusRange {
    pub line1: usize,
    pub line2: usize,
    pub vcs_line1: usize,
    pub vcs_line2: usize,
}

/// `Range.getType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeType {
    Inserted,
    Deleted,
    Modified,
}

impl LineStatusRange {
    pub fn kind(&self) -> RangeType {
        if self.vcs_line1 == self.vcs_line2 {
            RangeType::Inserted
        } else if self.line1 == self.line2 {
            RangeType::Deleted
        } else {
            RangeType::Modified
        }
    }

    /// `LineStatusMarkerColorScheme.getColor`'s scheme key.
    pub fn color_key(&self) -> &'static str {
        match self.kind() {
            RangeType::Inserted => "ADDED_LINES_COLOR",
            RangeType::Deleted => "DELETED_LINES_COLOR",
            RangeType::Modified => "MODIFIED_LINES_COLOR",
        }
    }
}

/// `RangesBuilder.createRanges`: the changed line ranges between the base and the document's
/// text, line separators normalized.
pub fn compute(base: &str, current: &str) -> Vec<LineStatusRange> {
    let normalize = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    let (base, current) = (normalize(base), normalize(current));
    let diff = TextDiff::configure().timeout(std::time::Duration::from_secs(1)).diff_lines(&base, &current);
    let mut ranges: Vec<LineStatusRange> = Vec::new();
    for op in diff.ops() {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (old, new) = (op.old_range(), op.new_range());
        let range = LineStatusRange { line1: new.start, line2: new.end, vcs_line1: old.start, vcs_line2: old.end };
        // Adjacent deletions and insertions are one modification.
        match ranges.last_mut() {
            Some(last) if last.line2 == range.line1 && last.vcs_line2 == range.vcs_line1 => {
                last.line2 = range.line2;
                last.vcs_line2 = range.vcs_line2;
            }
            _ => ranges.push(range),
        }
    }
    ranges
}

/// `Registry gutter.vcs.changes.width`'s default, the `Gutter.VcsChanges.width` theme key's.
pub const MARKER_WIDTH: i32 = 4;
/// `getGutterArea`: past the extra right free painters area's start, 1 pixel left for brace
/// highlighters and 2 more for markers narrower than 5 (IDEA-286352).
pub const MARKER_OFFSET: f32 = 1. + 2.;
/// `getTriangleHeight` in the New UI: a deletion's marker reaches this far either side of its line.
pub const DELETED_MARKER_HALF_HEIGHT: f32 = 5.;
/// `LineStatusMarkerDrawUtil.getHoveredMarkerExtraWidth`: a hovered marker's extra width, to the
/// left.
pub const HOVERED_MARKER_EXTRA_WIDTH: f32 = 3.;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_follow_the_line_changes() {
        let base = "a\nb\nc\nd\n";
        assert_eq!(compute(base, base), vec![]);
        let inserted = compute(base, "a\nb\nx\nc\nd\n");
        assert_eq!(inserted, vec![LineStatusRange { line1: 2, line2: 3, vcs_line1: 2, vcs_line2: 2 }]);
        assert_eq!(inserted[0].kind(), RangeType::Inserted);
        let deleted = compute(base, "a\nd\n");
        assert_eq!(deleted, vec![LineStatusRange { line1: 1, line2: 1, vcs_line1: 1, vcs_line2: 3 }]);
        assert_eq!(deleted[0].kind(), RangeType::Deleted);
        let modified = compute(base, "a\nB\nc\nd\n");
        assert_eq!(modified[0].kind(), RangeType::Modified);
        assert_eq!(compute("a\r\nb\r\n", "a\nb\n"), vec![]);
    }
}
