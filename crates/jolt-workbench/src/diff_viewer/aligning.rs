// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/simple/AlignedDiffModel.kt
// - platform/diff-impl/src/com/intellij/diff/tools/simple/SimpleDiffViewer.java (needAlignChanges, runPreservingScrollingPosition)
// - platform/diff-impl/src/com/intellij/diff/util/DiffDividerDrawUtil.java (withAlignedHeight)

//! Align Changes: a comparison's two sides with the same lines beside each other, by empty rows where a side has fewer.

use jolt_editor::{LineGap, RowsShown};

use super::*;

/// `ColorUtil.toAlpha(color, 200)`.
const GAP_ALPHA: f32 = 200. / 255.;

/// What the gaps were made for.
#[derive(Clone, PartialEq)]
pub(super) struct Aligned {
    changes: usize,
    rows: [Option<RowsShown>; 2],
    colors: [Hsla; 2],
}

/// How many rows of text are above lines of a side.
struct Rows<'a> {
    /// For the start and the end of each change.
    above: &'a [usize],
}

impl Rows<'_> {
    /// `calcEffectiveVisualLinesHeight` of a change's lines.
    fn within(&self, change: usize) -> isize {
        self.above[2 * change + 1] as isize - self.above[2 * change] as isize
    }

    /// The same of the lines between a change and the one before.
    fn before(&self, change: usize) -> isize {
        let from = if change == 0 { 0 } else { self.above[2 * change - 1] };
        self.above[2 * change] as isize - from as isize
    }
}

/// The gaps of each side (`initInlays`, `updateInlayHeights`): above a change for what the lines before it lack, and after it
/// for what it has less itself, the latter in the change's color if it is only on one side.
fn gaps(changes: &[Change], counts: [usize; 2], rows: [&[usize]; 2], color: impl Fn(DiffType) -> Option<Hsla>) -> [Vec<LineGap>; 2] {
    let rows = rows.map(|above| Rows { above });
    [0, 1].map(|side| {
        let lacks = |rows_of: &dyn Fn(&Rows) -> isize| (rows_of(&rows[1 - side]) - rows_of(&rows[side])).max(0) as usize;
        let mut found = Vec::new();
        for (index, change) in changes.iter().enumerate() {
            let lines = &change.lines[side];
            let top = LineGap { line: lines.start, rows: lacks(&|rows| rows.before(index)), color: None };
            let bottom = LineGap { line: lines.end, rows: lacks(&|rows| rows.within(index)), color: color(change.diff_type()) };
            found.extend([(true, top), (false, bottom)].into_iter().filter(|(_, gap)| gap.rows > 0));
        }
        // `calcPriority`: the one above a change is next to the text.
        found.sort_by_key(|(is_top, gap)| (gap.line, *is_top == (gap.line < counts[side])));
        found.into_iter().map(|(_, gap)| gap).collect()
    })
}

impl SimpleDiffViewer {
    /// `needAlignChanges`.
    pub(super) fn aligns(&self, cx: &App) -> bool {
        self.only.is_none() && TextDiffSettings::get(cx).align_changes
    }

    /// Puts gaps between the lines, or takes them away, where that isn't done yet for the changes there are and the rows that
    /// the lines are in (`realignChanges`). The views stay as far down as they are.
    pub(super) fn realign(&mut self, cx: &mut Context<Self>) {
        if !self.aligns(cx) {
            if self.aligned.take().is_some() {
                self.editors.iter().for_each(|editor| editor.update(cx, |editor, cx| editor.set_line_gaps(&[], cx)));
            }
            return;
        }
        // The changes are of an older text, or none are known yet.
        let is_current = |(editor, text): (&Entity<Editor>, &ropey::Rope)| editor.read(cx).document().rope().is_instance(text);
        if !self.compared.as_ref().is_some_and(|texts| self.editors.iter().zip(texts).all(is_current)) {
            return;
        }
        let colors = [DiffType::Inserted, DiffType::Deleted].map(|kind| kind.colors(cx.theme()).color);
        let state = |this: &Self, cx: &App| Aligned {
            changes: Rc::as_ptr(&this.changes) as usize,
            rows: this.editors.each_ref().map(|editor| editor.read(cx).rows_shown(cx)),
            colors,
        };
        if self.aligned.as_ref() == Some(&state(self, cx)) {
            return;
        }
        let counts = self.editors.each_ref().map(|editor| editor.read(cx).document().line_count());
        let rows = [0, 1].map(|side| {
            let last = counts[side] - 1;
            let ends = || self.changes.iter().flat_map(|change| [change.lines[side].start, change.lines[side].end]);
            let above = self.editors[side].read(cx).text_rows_above(ends().map(|line| line.min(last)), cx);
            // Of the last line only the first row counts.
            above.into_iter().zip(ends()).map(|(above, line)| above + usize::from(line > last)).collect::<Vec<_>>()
        });
        let color = |kind| match kind {
            DiffType::Inserted => Some(colors[0].alpha(GAP_ALPHA)),
            DiffType::Deleted => Some(colors[1].alpha(GAP_ALPHA)),
            DiffType::Modified => None,
        };
        let gaps = gaps(&self.changes, counts, rows.each_ref().map(Vec::as_slice), color);
        for (editor, gaps) in self.editors.iter().zip(gaps) {
            editor.update(cx, |editor, cx| editor.set_line_gaps(&gaps, cx));
        }
        self.aligned = Some(state(self, cx));
    }

    /// `runPreservingScrollingPosition`: with aligned changes, the side in use keeps its place, and the other scrolls along; else
    /// each keeps its own, the right one last, which the left follows if that moves it.
    pub(super) fn keep_views(&mut self, change: impl FnOnce(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) {
        let aligns = self.aligns(cx);
        if !aligns && self.aligned.is_none() {
            return change(self, cx);
        }
        let points = self.editors.each_ref().map(|editor| editor.read(cx).scroll_position());
        let kept = self.editors.each_ref().map(|editor| editor.read(cx).view_position(cx));
        let was_syncing = std::mem::replace(&mut self.syncing, true);
        change(self, cx);
        for side in 0..2 {
            self.scroll[side] = self.editors[side].update(cx, |editor, cx| {
                editor.set_scroll_position(points[side], cx);
                editor.scroll_position()
            });
        }
        self.syncing = was_syncing;
        for (side, position) in kept.into_iter().enumerate().filter(|(side, _)| !aligns || *side == self.current).collect::<Vec<_>>() {
            self.editors[side].update(cx, |editor, cx| editor.restore_view_position(position, cx));
            self.visible_area_changed(side, cx);
        }
    }
}

impl DividerPolygon {
    /// `withAlignedHeight`: as high on the side without the change's lines as on the other.
    pub(super) fn with_aligned_height(self) -> Self {
        let Self { start1, end1, start2, end2, .. } = self;
        let delta = (end2 - start2) - (end1 - start1);
        if delta == 0. {
            self
        } else if start2 == end1 && end1 == end2 {
            // Deleted at the end of the text.
            Self { start2: start2 - (end2 - start1), ..self }
        } else if end1 == end2 && start1 == end1 {
            // Inserted there.
            Self { start1: start1 - (end2 - start2), ..self }
        } else if delta < 0. {
            let is_empty = start2 == end2;
            let first_line = if is_empty && start1 == 0. { -1. } else { 0. };
            let (above, below) = if is_empty { (0., -delta) } else { (-delta, 0.) };
            Self { start2: start2 - above + first_line, end2: end2 + below + first_line, ..self }
        } else {
            let is_empty = start1 == end1;
            let first_line = if is_empty && start2 == 0. { -1. } else { 0. };
            let (above, below) = if is_empty { (0., delta) } else { (delta, 0.) };
            Self { start1: start1 - above + first_line, end1: end1 + below + first_line, ..self }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::partial_changes::Taken;

    fn change(left: Range<usize>, right: Range<usize>) -> Change {
        Change { lines: [left, right], offsets: [0..0, 0..0], inner: None, taken: Taken::All }
    }

    /// Each side's gaps: the line, the rows and whether they are filled.
    fn gaps_of(changes: &[Change], counts: [usize; 2], rows: impl Fn(usize, usize) -> usize) -> [Vec<(usize, usize, bool)>; 2] {
        let above = [0, 1].map(|side| {
            let ends = changes.iter().flat_map(|change| [change.lines[side].start, change.lines[side].end]);
            ends.map(|line| rows(side, line)).collect::<Vec<_>>()
        });
        let color = |kind| (kind != DiffType::Modified).then(gpui::red);
        gaps(changes, counts, [&above[0], &above[1]], color)
            .map(|gaps| gaps.into_iter().map(|gap| (gap.line, gap.rows, gap.color.is_some())).collect())
    }

    #[test]
    fn a_side_gets_what_it_lacks() {
        let changes = [change(1..3, 1..2), change(5..5, 4..7), change(8..9, 10..10), change(10..10, 11..13)];
        let [left, right] = gaps_of(&changes, [10, 13], |_, line| line);
        assert_eq!(left, [(5, 3, true), (10, 2, true)]);
        assert_eq!(right, [(2, 1, false), (10, 1, true)]);
    }

    #[test]
    fn wrapped_lines_take_more_rows() {
        // The left's first line has three rows, and the second change's on the right two.
        let rows = |side, line| line + if side == 0 && line > 0 { 2 } else { usize::from(side == 1 && line > 4) };
        let changes = [change(2..2, 2..3), change(3..4, 4..5)];
        let [left, right] = gaps_of(&changes, [9, 9], rows);
        assert_eq!(left, [(2, 1, true), (4, 1, false)]);
        assert_eq!(right, [(2, 2, false)]);
        // What a line lacks before it is next to it, after the gap of what is deleted there.
        let changes = [change(3..3, 3..5)];
        assert_eq!(gaps_of(&changes, [9, 9], |side, line| line * (side + 1))[0], [(3, 4, true), (3, 3, false)]);
        // But below the last line it comes first.
        assert_eq!(gaps_of(&changes, [3, 9], |side, line| line * (side + 1))[0], [(3, 3, false), (3, 4, true)]);
    }

    #[test]
    fn joins_the_gap_on_the_divider() {
        let aligned = |start1, end1, start2, end2| {
            let polygon = DividerPolygon { start1, end1, start2, end2, fill: gpui::red(), border: None }.with_aligned_height();
            [polygon.start1, polygon.end1, polygon.start2, polygon.end2]
        };
        assert_eq!(aligned(44., 88., 44., 88.), [44., 88., 44., 88.]);
        // Inserted and deleted lines, in the text and at its start.
        assert_eq!(aligned(44., 44., 44., 88.), [44., 88., 44., 88.]);
        assert_eq!(aligned(44., 88., 44., 44.), [44., 88., 44., 88.]);
        assert_eq!(aligned(1., 1., 0., 22.), [0., 22., 0., 22.]);
        assert_eq!(aligned(0., 22., 1., 1.), [0., 22., 0., 22.]);
        // At its end, where the place of no lines is under the gap.
        assert_eq!(aligned(44., 88., 88., 88.), [44., 88., 44., 88.]);
        assert_eq!(aligned(88., 88., 44., 88.), [44., 88., 44., 88.]);
    }
}
