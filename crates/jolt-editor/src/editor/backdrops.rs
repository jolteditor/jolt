// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/markdown/core/src/org/intellij/plugins/markdown/editor/fence/MarkdownBackgroundRenderer.kt.

//! The rounded backgrounds behind the code and the quotes of Markdown.

use jolt_syntax::Backdrop;
use jolt_theme::TextAttributes;

use super::*;

/// Between a background and the vertical scroll bar.
const RIGHT_GAP: f32 = 12.;

/// The visual lines from `top` to `bottom` with their left side at `left`.
#[derive(Clone, Copy)]
struct Band {
    left: f32,
    top: f32,
    bottom: f32,
}

impl Frame {
    /// Paints them under all other backgrounds (`CustomHighlighterOrder.BEFORE_BACKGROUND`).
    pub(super) fn paint_backdrops(
        &self,
        (first, last): (usize, usize),
        bounds: Bounds<Pixels>,
        text_area: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let backdrops = self.backdrops(first..last, text_area.size.width);
        if backdrops.is_empty() {
            return;
        }
        let bar = if self.mirrored { 0. } else { self.bar_width };
        let right_edge = f32::from(text_area.right()) - bar - RIGHT_GAP;
        let top = |row: usize| f32::from(bounds.origin.y + self.line_height * row as f32 - self.scroll.y);
        for (kind, range) in backdrops.iter() {
            let injected = || self.scheme.attributes_or_fallback("INJECTED_LANGUAGE_FRAGMENT").filter(|_| *kind == Backdrop::CodeFence);
            let of = |attributes: Option<&TextAttributes>| attributes.and_then(|attributes| attributes.background);
            let Some(color) = of(self.scheme.attributes_or_fallback(kind.key())).or_else(|| of(injected())) else { continue };
            // `isHiddenByFold`.
            if self.projection.as_ref().is_some_and(|projection| projection.placeholder_around(range).is_some()) {
                continue;
            }
            let shown = |at: usize| {
                let (line, column) = self.source.position_of(at);
                let place = Position { line, column };
                self.projection.as_ref().map_or(place, |projection| projection.visual(place))
            };
            let (start, end) = (shown(range.start), shown(range.end));
            // One more at both sides, so that the corners of a cut shape stay out of sight.
            let rows = start.line.max(first.saturating_sub(1))..=end.line.min(last).min(self.document.line_count().saturating_sub(1));
            let band = |row: usize, left: f32| Band { left, top: top(row), bottom: top(row + 1) };
            let column_from = |row: usize| if row == start.line { start.column } else { 0 };
            match kind {
                Backdrop::CodeFence => {
                    let left = self.column_x(start, true, text_area, window);
                    let bands: Vec<_> = rows.map(|row| band(row, left)).collect();
                    self.fill_bands(&bands, right_edge, true, hsla(color), text_area, window);
                }
                Backdrop::BlockQuote => {
                    let left = self.column_x(start, true, text_area, window);
                    let text_start = |row: usize| {
                        let line = self.document.line(row);
                        let from = column_from(row);
                        let blank = line.chars().skip(from).take_while(|char| matches!(char, ' ' | '\t')).count();
                        Position { line: row, column: from + blank }
                    };
                    let bands: Vec<_> =
                        rows.map(|row| band(row, left.min(self.column_x(text_start(row), true, text_area, window)))).collect();
                    self.fill_bands(&bands, right_edge, false, hsla(color), text_area, window);
                }
                Backdrop::CodeSpan => {
                    for row in rows {
                        let to = if row == end.line { end.column } else { self.document.line_len(row) };
                        let x = |column, past_hints| self.column_x(Position { line: row, column }, past_hints, text_area, window);
                        let (left, right) = (x(column_from(row), true), x(to, false));
                        self.fill_bands(&[band(row, left)], right, true, hsla(color), text_area, window);
                    }
                }
            }
        }
    }

    /// Where a column of a row starts, at whole positions from the text's left (`EditorImpl.offsetToXY`).
    fn column_x(&self, place: Position, past_hints: bool, text_area: Bounds<Pixels>, window: &Window) -> f32 {
        let text_x = f32::from(text_area.origin.x - self.scroll.x);
        let (display, shaped) = self.measured_line(place.line, text_area.size.width, window);
        let x = if past_hints { DisplayLine::x_past_hints } else { DisplayLine::x_for_column };
        text_x + f32::from(x(&display, place.column, &shaped, &self.metrics)).trunc()
    }

    /// `fillRows`: the bands, which follow each other, up to `right` as one shape. The outer corners at the left are
    /// round only with `round_left`.
    fn fill_bands(&self, bands: &[Band], right: f32, round_left: bool, color: Hsla, text_area: Bounds<Pixels>, window: &mut Window) {
        let (Some(first), Some(last)) = (bands.first(), bands.last()) else { return };
        if bands.iter().all(|band| band.left >= right) {
            return;
        }
        let left = |band: &Band| band.left.min(right);
        let sides = [(right - left(first)) / 2., (right - left(last)) / 2., (last.bottom - first.top) / 2.];
        let radius = sides.into_iter().fold(self.metrics.line_height as f32 / 6., f32::min);
        let left_radius = if round_left { radius } else { 0. };
        let at = |x: f32, y: f32| point(px(x), px(y));
        let mut path = gpui::PathBuilder::fill();
        path.move_to(at(left(first), first.top + left_radius));
        path.curve_to(at(left(first) + left_radius, first.top), at(left(first), first.top));
        path.line_to(at(right - radius, first.top));
        path.curve_to(at(right, first.top + radius), at(right, first.top));
        path.line_to(at(right, last.bottom - radius));
        path.curve_to(at(right - radius, last.bottom), at(right, last.bottom));
        path.line_to(at(left(last) + left_radius, last.bottom));
        path.curve_to(at(left(last), last.bottom - left_radius), at(left(last), last.bottom));
        for pair in bands.windows(2).rev() {
            path.line_to(at(left(&pair[1]), pair[1].top));
            path.line_to(at(left(&pair[0]), pair[1].top));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.with_content_mask(Some(ContentMask { bounds: self.text_clip(text_area) }), |window| window.paint_path(path, color));
        }
    }
}
