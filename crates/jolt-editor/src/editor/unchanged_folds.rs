// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/diff-impl/src/com/intellij/diff/tools/util/FoldingModelSupport.java
// (what it does in one editor).

//! The lines without changes that a comparison folds in each of its sides: a wavy line in their place, across the whole
//! editor, that a click expands. The comparison says which there are, and folds those of its two sides together.

use std::ops::Range;

use super::*;
use crate::markup::lines_area;

/// Lines without changes, folded or not (one side of `FoldedBlock`), told from others by `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnchangedFold {
    pub id: usize,
    pub range: std::ops::Range<usize>,
    pub collapsed: bool,
}

/// Where the text is in the view, as one of its lines (`EditorScrollingPositionKeeper`).
pub struct ViewPosition(following::KeptPosition);

/// A wavy line in a row, which the mouse can be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Wave {
    pub row: usize,
    pub is_hovered: bool,
}

impl Editor {
    pub fn unchanged_folds(&self) -> Vec<UnchangedFold> {
        let folds = self.layout.folds.0.iter();
        let mut folds: Vec<_> = folds
            .filter_map(|region| Some(UnchangedFold { id: region.unchanged?, range: region.range.clone(), collapsed: region.collapsed }))
            .collect();
        folds.sort_by_key(|fold| fold.id);
        folds
    }

    /// Takes these for those there were. The view isn't kept in place.
    pub fn set_unchanged_folds(&mut self, unchanged: Vec<UnchangedFold>, cx: &mut Context<Self>) {
        let mut folds = self.layout.folds.clone();
        folds.set_unchanged(unchanged);
        if folds.0 != self.layout.folds.0 {
            self.change_folds(false, |now| *now = folds, cx);
        }
    }

    /// Whether a caret is within these characters, so that they stay as they are while the editor is in use
    /// (`isCollapseBlockedByCaret`).
    pub fn has_caret_within(&self, range: &std::ops::Range<usize>) -> bool {
        self.carets().into_iter().map(|own| self.char_index(own.caret)).any(|caret| range.start < caret && caret < range.end)
    }

    /// The colors it shows its text in.
    pub fn color_scheme(&self, cx: &App) -> Arc<jolt_theme::EditorColorsScheme> {
        self.scheme(cx).clone()
    }

    pub fn view_position(&self, cx: &App) -> ViewPosition {
        ViewPosition(self.save_position(cx))
    }

    pub fn restore_view_position(&mut self, kept: ViewPosition, cx: &mut Context<Self>) {
        self.restore_position(kept.0, cx);
        cx.notify();
    }

    /// Shows the mouse as over one of them, here or on the other side.
    pub fn set_hovered_unchanged(&mut self, hovered: Option<usize>, cx: &mut Context<Self>) {
        if self.folding.hovered_unchanged != hovered {
            self.folding.hovered_unchanged = hovered;
            cx.notify();
        }
    }

    /// The one in the row at a height in the text (`getSelectedBlock`).
    fn unchanged_at(&self, y: Pixels, cx: &App) -> Option<usize> {
        if !self.layout.folds.0.iter().any(|region| region.unchanged.is_some()) {
            return None;
        }
        let row = (y / self.metrics(cx).line_height_px()).floor() as usize;
        self.unchanged_rows(&self.lines_in_rows(row, row, cx), cx).into_iter().find(|(own, _)| *own == row).map(|(_, id)| id)
    }

    /// Where a point in the window is in the text.
    fn point_in_text(&self, at: Point<Pixels>) -> Point<Pixels> {
        at - self.painted.get().origin + self.scroll
    }

    /// The rows of those that show as folded, of the ones that start in some lines.
    fn unchanged_rows(&self, lines: &Range<usize>, cx: &App) -> Vec<(usize, usize)> {
        let near = lines_area(&self.document, lines.start, lines.end);
        let folded = self.layout.folds.outermost().filter(|region| near.start <= region.range.start && region.range.start <= near.end);
        let folded: Vec<_> = folded.filter_map(|region| Some((region.range.start, region.unchanged?))).collect();
        if folded.is_empty() {
            return Vec::new();
        }
        let view = self.projection(cx);
        let row = |start: usize| {
            let place = self.position_of(start);
            view.as_ref().map_or(place, |view| view.visual(place)).line
        };
        folded.into_iter().map(|(start, id)| (row(start), id)).collect()
    }

    /// The wavy lines in some lines (`getHighlighterCondition`).
    pub(super) fn waves(&self, lines: &Range<usize>, cx: &App) -> Vec<Wave> {
        let hovered = self.folding.hovered_unchanged;
        self.unchanged_rows(lines, cx).into_iter().map(|(row, id)| Wave { row, is_hovered: hovered == Some(id) }).collect()
    }

    /// Those of some lines whose numbers don't show (`hideLineNumberPredicate`): a folded one's first, in something else that is
    /// folded too.
    pub(super) fn unnumbered_lines(&self, lines: &Range<usize>) -> Vec<usize> {
        let near = lines_area(&self.document, lines.start, lines.end);
        let folded = self.layout.folds.0.iter().filter(|region| region.collapsed && region.unchanged.is_some());
        folded
            .filter(|region| near.start <= region.range.start && region.range.start <= near.end)
            .map(|region| self.position_of(region.range.start).line)
            .collect()
    }

    /// The mouse moved to a point, or left the editor (`HoveredBlockEditorMouseMotionListener`).
    pub(super) fn move_over_unchanged(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let over = at.filter(|at| self.painted.get().contains(at)).and_then(|at| self.unchanged_at(self.point_in_text(at).y, cx));
        if over != std::mem::replace(&mut self.folding.over_unchanged, over) {
            cx.emit(EditorEvent::OverUnchanged(over));
        }
    }

    /// A button went down (`myMousePressedEvent`).
    pub(super) fn press_unchanged(&mut self, at: Point<Pixels>) {
        self.folding.pressed_at = Some(self.point_in_text(at));
    }

    /// It was let go. Near where it went down that is a click (`MyMouseAdapter.mouseReleased`), by which what is folded in the
    /// row expands (`mouseClicked`): after what the release itself does, but where the text was before that.
    pub(super) fn release_unchanged(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pressed) = self.folding.pressed_at.take() else { return };
        let (released, metrics) = (self.point_in_text(at), self.metrics(cx));
        let moved = released - pressed;
        if moved.x.abs() >= px(metrics.space_width.round()) || moved.y.abs() >= metrics.line_height_px() {
            return;
        }
        cx.defer_in(window, move |this, _, cx| {
            if let Some(id) = this.unchanged_at(released.y, cx) {
                cx.emit(EditorEvent::UnchangedClicked(id));
            }
        });
    }
}
