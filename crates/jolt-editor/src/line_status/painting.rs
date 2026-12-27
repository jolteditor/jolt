// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/openapi/diff/LineStatusMarkerDrawUtil.java
// - plugins/git4idea/backend/src/index/GitStageLineStatusTracker.kt (MyLineStatusMarkerPopupRenderer.paintStageLines)

//! Paints the marks of changed lines in the gutter, as the New UI has them: a rounded bar beside the lines.

use std::ops::Range;

use gpui::{App, Bounds, Hsla, Pixels, Window, fill, point, px, size};
use jolt_ui::java2d::{self, Paint, Segment, StrokeControl};

use super::{BORDER_COLOR_KEY, ChangedRows, ChangesBlock, HOVERED_MARKER_EXTRA_WIDTH, RangeType, RowFlags};

/// Where the marks go, and their colors.
pub(crate) struct MarkerArea<'a> {
    pub x: Pixels,
    pub width: f32,
    /// How far a mark of removed lines reaches up and down (`getTriangleHeight`).
    pub half: f32,
    /// Where the first row starts, and the rows' height.
    pub top: Pixels,
    pub line_height: Pixels,
    /// The pointer's height over the marks' area.
    pub hover_y: Option<Pixels>,
    pub color: &'a dyn Fn(&'static str) -> Option<Hsla>,
}

impl MarkerArea<'_> {
    pub fn paint(&self, blocks: &[ChangesBlock], window: &mut Window, cx: &mut App) {
        let is_staging = |block: &&ChangesBlock| block.changes.iter().any(|change| matches!(change.flags, RowFlags::Stage { .. }));
        let (staging, blocks): (Vec<_>, Vec<_>) = blocks.iter().partition(is_staging);
        // `LineStatusMarkerDrawUtil.groupBlocks`: those under the pointer are painted last, and wider by
        // `getHoveredMarkerExtraWidth` to the left.
        let is_hovered =
            |block: &&ChangesBlock| self.hover_y.is_some_and(|y| block.is_under(f32::from(y - self.top), f32::from(self.line_height)));
        let (hovered, others): (Vec<_>, Vec<_>) = blocks.into_iter().partition(is_hovered);
        for block in others {
            self.paint_changed_lines(block, 0., window);
        }
        for block in hovered {
            self.paint_changed_lines(block, HOVERED_MARKER_EXTRA_WIDTH, window);
        }
        for block in staging {
            self.paint_stage_lines(block, window, cx);
        }
    }

    fn row_top(&self, row: usize) -> Pixels {
        self.top + self.line_height * row as f32
    }

    /// `paintRect`'s and `paintTriangle`'s place for rows, or for lines removed between two rows; further out by so much to the
    /// left and right.
    fn place(&self, rows: &Range<usize>, (left, right): (f32, f32)) -> Bounds<Pixels> {
        let (top, bottom) = if rows.is_empty() {
            let y = self.removed_lines_y(rows.start);
            (y - px(self.half) + px(1.), y + px(self.half) - px(1.))
        } else {
            (self.row_top(rows.start) + px(1.), self.row_top(rows.end) - px(1.))
        };
        Bounds::new(point(self.x - px(left), top), size(px(self.width + left + right), bottom - top))
    }

    fn removed_lines_y(&self, row: usize) -> Pixels {
        self.row_top(row).max(self.top + px(self.half))
    }

    /// `paintChangedLines`: the changed lines, then the outlines, then the removed lines.
    fn paint_changed_lines(&self, block: &ChangesBlock, extra: f32, window: &mut Window) {
        let border = (self.color)(BORDER_COLOR_KEY);
        let is_ignored = |change: &&ChangedRows| change.flags == RowFlags::Default { is_ignored: true };
        let (removed, changed) = split(block);
        let (ignored, marked): (Vec<_>, Vec<_>) = changed.into_iter().partition(is_ignored);
        for change in marked {
            if let Some(color) = (self.color)(change.kind.color_key()) {
                bar(self.place(&change.rows, (extra, 0.)), color, window);
            }
        }
        match (border, block.rows()) {
            (Some(border), rows) if !rows.is_empty() => outline(self.place(&rows, (0., 0.)), border, window),
            (Some(_), _) => {}
            (None, _) => {
                for change in ignored {
                    if let Some(color) = (self.color)(change.kind.ignored_color_key()) {
                        outline(self.place(&change.rows, (0., 0.)), color, window);
                    }
                }
            }
        }
        for change in removed {
            if !is_ignored(&change) {
                if let Some(color) = (self.color)(change.kind.color_key()) {
                    bar(self.place(&change.rows, (extra, 0.)), color, window);
                }
            } else if let Some(color) = border.or_else(|| (self.color)(change.kind.ignored_color_key())) {
                outline(self.place(&change.rows, (0., 0.)), color, window);
            }
        }
    }

    /// `paintStageLines`: a bar for what isn't staged, an outline for what is, and half a bar inside the outline for both.
    fn paint_stage_lines(&self, block: &ChangesBlock, window: &mut Window, cx: &mut App) {
        let hovered_row = self.hover_y.map(|y| ((y - self.top) / self.line_height).floor()).filter(|row| *row >= 0.);
        // `isRangeHovered`.
        let room = |rows: &Range<usize>| {
            let is_hovered = hovered_row.is_some_and(|row| rows.contains(&(row as usize)));
            if is_hovered { (1., 1.) } else { (0., 0.) }
        };
        let outline_color = |kind: RangeType| (self.color)(kind.ignored_color_key());
        let border = (self.color)(BORDER_COLOR_KEY);
        let (removed, changed) = split(block);
        for change in &changed {
            let (is_staged, is_unstaged) = change.flags.staging();
            let Some(color) = (self.color)(change.kind.color_key()).filter(|_| is_unstaged) else { continue };
            let place = self.place(&change.rows, room(&change.rows));
            if is_staged {
                // `midX`, the middle of the area without the room.
                let middle = self.x + px((self.width / 2.).floor());
                half_bar(place, middle, color, window, cx);
            } else {
                bar(place, color, window);
            }
        }
        match (border, block.rows()) {
            (Some(border), rows) if !rows.is_empty() => outline(self.place(&rows, room(&rows)), border, window),
            (Some(_), _) => {}
            (None, _) => {
                for change in changed.iter().filter(|change| change.flags.staging().0) {
                    if let Some(color) = outline_color(change.kind) {
                        outline(self.place(&change.rows, room(&change.rows)), color, window);
                    }
                }
            }
        }
        for change in removed {
            let color = (self.color)(change.kind.color_key());
            let outer = border.or_else(|| outline_color(change.kind));
            match change.flags.staging() {
                (true, true) => self.stripe_triangle(change.rows.start, color, outer, window, cx),
                (true, false) => {
                    if let Some(color) = outer {
                        outline(self.place(&change.rows, (0., 0.)), color, window);
                    }
                }
                _ => {
                    if let Some(color) = color {
                        bar(self.place(&change.rows, (0., 0.)), color, window);
                    }
                }
            }
        }
    }

    /// `paintStripeTriangle`: the upper half in the change's color, and an outline around both.
    fn stripe_triangle(&self, row: usize, color: Option<Hsla>, border: Option<Hsla>, window: &mut Window, cx: &mut App) {
        let (x1, x2, y) = (f32::from(self.x), f32::from(self.x) + self.width, f32::from(self.removed_lines_y(row)));
        let path = |y3: f32| [Segment::Move(x1, y - self.half), Segment::Line(x1, y3), Segment::Line(x2, y), Segment::Close];
        // The outline's corners stick out.
        let clip = Bounds::new(point(px(x1 - 2.), px(y - self.half - 4.)), size(px(self.width + 6.), px(2. * self.half + 8.)));
        let paint = |fill, stroke| Paint { fill, stroke, normalize: StrokeControl::Normalize };
        if let Some(color) = color {
            java2d::paint_path(&path(y), paint(Some(color), None), clip, window, cx);
        }
        if let Some(color) = border {
            java2d::paint_path(&path(y + self.half), paint(None, Some(java2d::Stroke::new(color, 1.))), clip, window, cx);
        }
    }
}

/// The removed lines' marks and the others.
fn split(block: &ChangesBlock) -> (Vec<&ChangedRows>, Vec<&ChangedRows>) {
    block.changes.iter().partition(|change| change.rows.is_empty())
}

fn bar(place: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    window.paint_quad(fill(place, color).corner_radii(place.size.width / 2.));
}

fn outline(place: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    window.paint_quad(gpui::outline(place, color, gpui::BorderStyle::Solid).corner_radii(place.size.width / 2.));
}

/// `paintHalfRoundedRect`: the left half of a bar, up to `middle`. Its ends' curves reach over the whole width.
fn half_bar(place: Bounds<Pixels>, middle: Pixels, color: Hsla, window: &mut Window, cx: &mut App) {
    let arc = place.size.width;
    let paint = Paint { fill: Some(color), stroke: None, normalize: StrokeControl::Pure };
    let (x, x2, right) = (f32::from(place.left()), f32::from(middle), f32::from(place.right()));
    // An end from its outermost line, `y`, to where the curve starts, `inner`.
    let mut end = |y: Pixels, inner: Pixels, window: &mut Window| {
        let clip = Bounds::from_corners(point(place.left(), y.min(inner)), point(place.right(), y.max(inner)));
        let (y, inner) = (f32::from(y), f32::from(inner));
        let path = [
            Segment::Move(x, inner),
            java2d::quad((x, inner), (x, y), (right, y)),
            Segment::Line(x2, y),
            Segment::Line(x2, inner),
            Segment::Close,
        ];
        java2d::paint_path(&path, paint, clip, window, cx);
    };
    let (top, bottom) = (place.top() + arc, place.bottom() - arc);
    end(place.top(), top, window);
    end(place.bottom(), bottom, window);
    window.paint_quad(fill(Bounds::from_corners(point(place.left(), top), point(middle, bottom)), color));
}
