// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/tools/simple/AlignedDiffModel.kt (AlignDiffInlayRenderer, DiffInlayGutterMarkerRenderer)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/InlayModelImpl.java (block elements)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorPainter.java (paintBetweenLines, paintBlockInlays)

//! Empty rows between lines, by which a comparison has the same lines of its two sides beside each other.

use std::ops::Range;

use super::*;

/// Empty rows above a line, or below the last one if there is no such line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineGap {
    pub line: usize,
    pub rows: usize,
    /// What they are filled with, in the gutter too.
    pub color: Option<Hsla>,
}

/// One above a line, by a place in it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GapAbove {
    at: usize,
    rows: usize,
    color: Option<Hsla>,
}

/// An editor's gaps, from the top.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct LineGaps {
    above: Vec<GapAbove>,
    below: Vec<(usize, Option<Hsla>)>,
}

impl LineGaps {
    fn new(gaps: &[LineGap], document: &Document) -> Self {
        let mut own = Self::default();
        for &LineGap { line, rows, color } in gaps.iter().filter(|gap| gap.rows > 0) {
            if line < document.line_count() {
                own.above.push(GapAbove { at: document.char_index(line, 0), rows, color });
            } else {
                own.below.push((rows, color));
            }
        }
        own
    }

    pub fn is_empty(&self) -> bool {
        self.above.is_empty() && self.below.is_empty()
    }

    /// The places whose lines have some above, and how many rows.
    pub fn places(&self) -> Vec<(usize, usize)> {
        self.above.iter().map(|gap| (gap.at, gap.rows)).collect()
    }

    /// How many rows are below the last line.
    pub fn below(&self) -> usize {
        self.below.iter().map(|(rows, _)| rows).sum()
    }

    /// Moves them with a change of the text (`RangeMarkerImpl`, sticking to what is after them): one in what is replaced goes.
    pub fn edit(&mut self, start: usize, end: usize, inserted: usize) {
        self.above.retain(|gap| gap.at <= start || gap.at >= end);
        for gap in self.above.iter_mut().filter(|gap| gap.at >= end) {
            gap.at = gap.at - (end - start) + inserted;
        }
    }
}

/// The rows of a gap in view.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ShownGap {
    pub rows: Range<usize>,
    pub color: Option<Hsla>,
}

impl Editor {
    /// Takes these gaps, in order, for those there were. The view isn't kept in place.
    pub fn set_line_gaps(&mut self, gaps: &[LineGap], cx: &mut Context<Self>) {
        let gaps = LineGaps::new(gaps, &self.document);
        if gaps != self.gaps {
            self.gaps = gaps;
            self.layout.forget();
            cx.notify();
        }
    }

    /// How many rows of text are above each of some lines, in order: those of wrapped lines, but no gaps.
    pub fn text_rows_above(&self, lines: impl Iterator<Item = usize>, cx: &App) -> Vec<usize> {
        match self.projection(cx) {
            Some(view) => view.text_rows_above(lines),
            None => lines.collect(),
        }
    }

    /// Tells whether lines are folded or wrapped in another way than before.
    pub fn rows_shown(&self, cx: &App) -> Option<RowsShown> {
        self.projection(cx).map(|view| RowsShown(Rc::downgrade(&view)))
    }

    /// The gaps once this editor has the text of `source`.
    pub(super) fn synced_gaps(&self, source: &Self) -> LineGaps {
        let mut gaps = LineGaps::default();
        if !self.gaps.is_empty()
            && let Some(edits) = source.edits_since(self.document.rope())
        {
            gaps = self.gaps.clone();
            edits.into_iter().for_each(|(range, inserted)| gaps.edit(range.start, range.end, inserted));
        }
        gaps
    }

    /// The gaps in view.
    pub(super) fn shown_gaps(&self, cx: &App) -> Vec<ShownGap> {
        let Some(view) = self.projection(cx).filter(|_| !self.gaps.is_empty()) else { return Vec::new() };
        let line_height = self.metrics(cx).line_height_px();
        let last = view.doc.line_count() - 1;
        let row = |y: Pixels| ((y / line_height).floor().max(0.) as usize).min(last);
        let rows = row(self.scroll.y)..row(self.scroll.y + self.painted.get().size.height) + 1;
        // The line under the last row may be in view only by its gap.
        let text = view.text_row(rows.start)..view.text_row(rows.end - 1);
        let shown = view.source_range(view.doc.char_index(text.start, 0)..view.doc.char_index(text.end, view.doc.line_len(text.end)));
        // The first row may be of a wrapped line.
        let first = self.document.char_index(self.document.position_of(shown.start).0, 0);
        let above = &self.gaps.above;
        let above = &above[above.partition_point(|gap| gap.at < first)..above.partition_point(|gap| gap.at <= shown.end)];
        let places: Vec<_> = above.iter().map(|gap| (gap.at, gap.rows)).collect();
        let mut gaps: Vec<_> = view.gap_rows(&places).into_iter().zip(above).filter_map(|(rows, gap)| Some((rows?, gap.color))).collect();
        let mut start = view.rows_below().start;
        for &(rows, color) in &self.gaps.below {
            gaps.push((start..start + rows, color));
            start += rows;
        }
        let in_view = |own: &Range<usize>| own.start < rows.end && rows.start < own.end;
        gaps.into_iter().filter(|(own, _)| in_view(own)).map(|(rows, color)| ShownGap { rows, color }).collect()
    }
}

/// Which rows an editor shows its lines in; equal as long as nothing changes that.
#[derive(Clone)]
pub struct RowsShown(std::rc::Weak<projection::Projection>);

impl PartialEq for RowsShown {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Frame {
    /// `AlignDiffInlayRenderer.paint` and `DiffInlayGutterMarkerRenderer.paint`.
    pub(super) fn paint_gaps(&self, bounds: Bounds<Pixels>, gutter_width: f32, text_area: Bounds<Pixels>, window: &mut Window) {
        for ShownGap { rows, color } in &self.gaps {
            let Some(color) = *color else { continue };
            let y = |row: usize| bounds.origin.y + self.line_height * row as f32 - self.scroll.y;
            let (top, bottom) = (y(rows.start), y(rows.end));
            let area = Bounds::from_corners(point(self.line_left(text_area), top), point(text_area.right(), bottom));
            window.paint_quad(fill(area, color));
            if gutter_width > 0. {
                let left = self.gutter_x(bounds, 0., gutter_width);
                window.paint_quad(fill(Bounds::from_corners(point(left, top), point(left + px(gutter_width), bottom)), color));
            }
        }
    }

    /// The rows of the gaps among `shown`.
    pub(super) fn gap_rows(&self, shown: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        self.gaps.iter().flat_map(move |gap| gap.rows.start.max(shown.start)..gap.rows.end.min(shown.end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_follow_the_text() {
        let after = |start, end, inserted| {
            let mut gaps = LineGaps { above: vec![GapAbove { at: 4, rows: 1, color: None }], below: Vec::new() };
            gaps.edit(start, end, inserted);
            gaps.above.pop().map(|gap| gap.at)
        };
        assert_eq!([after(0, 0, 3), after(4, 4, 3), after(2, 4, 1)], [Some(7), Some(7), Some(3)]);
        assert_eq!([after(4, 6, 0), after(5, 5, 2), after(3, 5, 1)], [Some(4), Some(4), None]);
    }

    #[gpui::test]
    fn the_text_stays_beside_gaps(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let document = Arc::new(Document::from_text("one\ntwo\nthree"));
        let window = cx.add_window(|window, cx| Editor::new(document, window, cx));
        window
            .update(cx, |editor, _, cx| {
                let gap = |line, rows| LineGap { line, rows, color: None };
                editor.set_line_gaps(&[gap(1, 2), gap(2, 0), gap(3, 4)], cx);
                assert_eq!([0, 1, 2].map(|line| editor.row_of_line(line, cx)), [0, 3, 4]);
                assert_eq!([0, 2, 3, 4, 8].map(|row| editor.line_of_row(row, cx)), [0, 1, 1, 2, 2]);
                assert_eq!(editor.text_rows_above(0..3, cx), [0, 1, 2]);
                editor.replace_text(0, 0, "zero\n", cx);
                assert_eq!([0, 1, 2, 3].map(|line| editor.row_of_line(line, cx)), [0, 1, 4, 5]);
                // A line added above a gap, with the text drawn before and after.
                editor.replace_text(8, 8, "\n", cx);
                assert_eq!([0, 1, 2, 3, 4].map(|line| editor.row_of_line(line, cx)), [0, 1, 2, 5, 6]);
                let shown = editor.rows_shown(cx);
                assert!(shown == editor.rows_shown(cx) && shown.is_some());
                editor.set_line_gaps(&[], cx);
                assert!(editor.rows_shown(cx).is_none());
            })
            .unwrap();
    }
}
