// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorPainter.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/LineWhitespacePaintingStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/view/WhitespaceDots.java

//! What shows the spaces and tabs: a dot, a line, and a box for an ideographic space.

use std::ops::Range;
use std::sync::Arc;

use gpui::RenderImage;
use jolt_ui::advanced_settings::{ARROW, LONG_ARROW, TAB_PAINTING};
use jolt_ui::color_util;
use jolt_ui::java2d::{self, Paint, Segment, Stroke, StrokeControl};

use super::projection::Projection;
use super::*;

const IDEOGRAPHIC_SPACE: char = '\u{3000}';

/// `WHITESPACE_CHARS`.
fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | IDEOGRAPHIC_SPACE)
}

/// `LineWhitespacePaintingStrategy`: which of a line's are shown.
struct Strategy {
    /// Before the text, in it, after it, and what is selected.
    regions: [bool; 4],
    line: Option<usize>,
    /// The columns where those before the text end and those after it start.
    edges: (usize, usize),
}

impl Strategy {
    fn new(regions: [bool; 4]) -> Self {
        Self { regions, line: None, edges: (0, 0) }
    }

    /// Goes on to a line of the text.
    fn update(&mut self, text: &Document, line: usize) {
        if self.line == Some(line) {
            return;
        }
        self.line = Some(line);
        if self.regions[..3] == [true; 3] {
            return;
        }
        let is_white = |column: usize| text.char_at(line, column).is_some_and(is_whitespace);
        let trailing = (0..text.line_len(line)).rev().find(|&column| !is_white(column)).map_or(0, |last| last + 1);
        self.edges = ((0..trailing).find(|&column| !is_white(column)).unwrap_or(trailing), trailing);
    }

    /// `showWhitespaceAtOffset`.
    fn shows(&self, column: usize, is_selected: impl FnOnce() -> bool) -> bool {
        let [leading, inner, trailing, selected] = self.regions;
        let (first, last) = self.edges;
        let shown = if column < first {
            leading
        } else if column >= last {
            trailing
        } else {
            inner
        };
        shown || selected && is_selected()
    }
}

/// `calcFeatureSize`.
fn feature_size(size: f32, scale: f32) -> f32 {
    (scale * size).round().max(1.)
}

/// `getTabGap`: how far before a tab's end its line ends.
pub(super) fn tab_gap(font_size: Pixels) -> f32 {
    feature_size(5., f32::from(font_size) / DEFAULT_FONT_SIZE)
}

/// How a paint shows them.
pub(super) struct Whitespaces {
    strategy: Strategy,
    color: Option<Hsla>,
    tab_color: Option<Hsla>,
    /// `getWhiteSpaceScale`, by the font's size. It is also a dot's diameter.
    scale: f32,
    /// The middles of the dots, in device pixels. They are painted over the text of all lines.
    dots: Vec<(f32, f32)>,
}

/// The shown characters of a row, by their columns in it, that are neither a placeholder's nor a wrap's signs.
fn own_columns(view: Option<&Projection>, document: &Document, row: usize, columns: Range<usize>) -> Vec<Range<usize>> {
    let Some(view) = view else { return vec![columns] };
    let start = document.char_index(row, 0);
    let shown = start + columns.start..start + columns.end;
    let mut others: Vec<_> = view.placeholders(shown.clone()).into_iter().map(|(_, at)| at).chain(view.wrap_signs(shown.clone())).collect();
    others.sort_by_key(|at| at.start);
    let mut own = Vec::new();
    let mut from = shown.start;
    for other in others {
        own.push(from..other.start.max(from));
        from = other.end.max(from);
    }
    own.push(from..shown.end.max(from));
    own.retain(|part| !part.is_empty());
    own.into_iter().map(|part| part.start - start..part.end - start).collect()
}

impl Frame {
    /// None if `showAnyWhitespace` says so.
    pub(super) fn whitespaces(&self, is_shown: bool, regions: [bool; 4]) -> Option<Whitespaces> {
        (is_shown && regions.contains(&true)).then(|| Whitespaces {
            strategy: Strategy::new(regions),
            color: self.scheme.color("WHITESPACES").map(hsla),
            tab_color: self.scheme.color("TABS").map(hsla),
            scale: f32::from(self.font_size) / DEFAULT_FONT_SIZE,
            dots: Vec::new(),
        })
    }

    /// `paintWhitespace`, of a row whose text starts at `x` and whose columns from `first` on `text` are. `sides` tells where a column's
    /// character starts and ends.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_whitespaces(
        &self,
        marks: &mut Whitespaces,
        (row, first, text): (usize, usize, &str),
        sides: impl Fn(usize) -> (Pixels, Pixels),
        top: Pixels,
        selections: &[Span],
        clip: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let device = window.scale_factor();
        let view = self.projection.as_deref();
        let source = view.map_or(&self.document, |view| &view.source);
        // Without antialiasing.
        let filled = |bounds: Bounds<Pixels>, color, window: &mut Window| window.paint_quad(fill(bounds.intersect(&clip), color));
        let baseline = f32::from(top) + self.metrics.ascent as f32;
        let y = baseline - 1.;
        let char_height = self.metrics.char_height as f32;
        let mut chars = text.chars().enumerate().map(|(i, c)| (first + i, c)).peekable();
        for part in own_columns(view, &self.document, row, first..first + text.chars().count()) {
            while chars.next_if(|(column, _)| *column < part.start).is_some() {}
            while let Some((column, c)) = chars.next_if(|(column, _)| *column < part.end) {
                if !is_whitespace(c) {
                    continue;
                }
                let place = Position { line: row, column };
                let at = view.map_or(place, |view| view.logical(place));
                marks.strategy.update(source, at.line);
                if !marks.strategy.shows(at.column, || selections.iter().any(|&(a, b)| a <= place && place < b)) {
                    continue;
                }
                let (start, end) = sides(column);
                let (left, right) = (f32::from(start).floor(), f32::from(end).floor());
                match c {
                    ' ' => {
                        // `roundToPixelCenter`.
                        let center = |v: f32| (v * device).floor() + 0.5;
                        let middle = f32::from(top) + self.metrics.line_height as f32 / 2.;
                        marks.dots.push((center((f32::from(start) + f32::from(end)) / 2.), center(middle)));
                    }
                    '\t' => {
                        let Some(color) = marks.tab_color else { continue };
                        let width = (marks.scale.max(1. / device) * device).round() / device;
                        let half = (char_height / 2.).trunc();
                        // `LinePainter2D`'s lines inside, with the pixel at their end.
                        let line = |x: f32, y: f32, across: f32, down: f32| Bounds::new(point(px(x), px(y)), size(px(across), px(down)));
                        match TAB_PAINTING.choice() {
                            LONG_ARROW => {
                                let color = color_util::mix(hsla(self.scheme.default_background()), color, 0.7);
                                let end = right - (self.metrics.space_width / 4.).trunc();
                                let top = y - char_height;
                                filled(line(left, y - half, end - left + 1., width), color, window);
                                filled(line(end, top, width, char_height + 1.), color, window);
                                java2d::fill_polygon(&[(end - half, y), (end - half, top), (end, y - half)], color, clip, window);
                            }
                            ARROW => {
                                let (across, down) = (feature_size(3., marks.scale).min(right - left), feature_size(4., marks.scale));
                                let x = (right - across).min(left + across);
                                let arrow = [
                                    Segment::Move(x, y),
                                    Segment::Line(x + across, y - down),
                                    Segment::Move(x, y - 2. * down),
                                    Segment::Line(x + across, y - down),
                                ];
                                let stroke = Some(Stroke::new(color, feature_size(1., marks.scale)));
                                let around = line(x - down, y - 3. * down, across + 2. * down, 4. * down).intersect(&clip);
                                java2d::paint_path(
                                    &arrow,
                                    Paint { fill: None, stroke, normalize: StrokeControl::Normalize },
                                    around,
                                    window,
                                    cx,
                                );
                            }
                            _ => {
                                let end = (left + 1.).max(right - tab_gap(self.font_size)) + 1.;
                                filled(line(left, y - half, end - left, width), color, window);
                            }
                        }
                    }
                    _ => {
                        let Some(color) = marks.color else { continue };
                        const GAP: f32 = 2.;
                        let stroke = feature_size(1., marks.scale);
                        let half = (stroke / 2.).trunc();
                        let origin = point(px(left + GAP + half), px(y - char_height + half));
                        let size = size(px(right - left - 2. * GAP - (stroke - 1.)), px(char_height - (stroke - 1.)));
                        java2d::draw_rect(Bounds::new(origin, size), stroke, color, clip, window);
                    }
                }
            }
        }
    }
}

impl Whitespaces {
    /// `WhitespaceDots.paint`.
    pub(super) fn paint_dots(self, clip: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let device = window.scale_factor();
        let Some(color) = self.color.filter(|_| !self.dots.is_empty()) else { return };
        let Some((image, side)) = dot(self.scale, color, device, cx) else { return };
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            for (x, y) in self.dots {
                let corner = |middle: f32| px((middle - side / 2.) / device);
                let bounds = Bounds::new(point(corner(x), corner(y)), size(px(side / device), px(side / device)));
                window.paint_image(bounds, bounds, Default::default(), image.clone(), 0, false).ok();
            }
        });
    }
}

/// A dot in the middle of the middle one of an odd number of device pixels, and how many these are.
fn dot(diameter: f32, color: Hsla, device: f32, cx: &mut App) -> Option<(Arc<RenderImage>, f32)> {
    let around = (diameter * device / 2. - 0.5).ceil().max(0.);
    let side = 2. * around + 1.;
    let at = (side / device - diameter) / 2.;
    let paint = Paint { fill: Some(color), stroke: None, normalize: StrokeControl::Pure };
    let shape = java2d::ellipse(at, at, diameter, diameter);
    Some((java2d::render_path(&shape, paint, side / device, side / device, device, cx)?, side))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(regions: [bool; 4], text: &str, line: usize) -> String {
        let text = Document::from_text(text);
        let mut strategy = Strategy::new(regions);
        strategy.update(&text, line);
        let marked = |(column, c): (usize, char)| if is_whitespace(c) && strategy.shows(column, || column == 4) { '.' } else { c };
        text.line(line).chars().enumerate().map(marked).collect()
    }

    #[test]
    fn shows_the_regions_that_are_on() {
        let text = "none\n  a b\tc \u{3000}\n   \t\n";
        assert_eq!(shown([true, true, true, false], text, 1), "..a.b.c..");
        assert_eq!(shown([true, false, false, false], text, 1), "..a b\tc \u{3000}");
        assert_eq!(shown([false, true, false, false], text, 1), "  a.b.c \u{3000}");
        assert_eq!(shown([false, false, true, false], text, 1), "  a b\tc..");
        // Column 4 is selected.
        assert_eq!(shown([false, false, false, true], "a b  c", 0), "a b .c");
    }

    /// The signs of a wrapped row, the spaces that indent the next one and a fold's placeholder aren't the text's.
    #[test]
    fn leaves_out_what_is_no_text() {
        let source = std::sync::Arc::new(Document::from_text("  one two three four"));
        let folds = [(6..9, "a b".into())];
        let view = Projection::build(source, 12, &folds, Some(0), super::super::projection::Beside::default());
        let own = |row: usize| {
            let line = view.doc.line(row);
            let parts = own_columns(Some(&view), &view.doc, row, 0..line.trim_end_matches('\n').chars().count());
            parts.into_iter().map(|part| line.chars().skip(part.start).take(part.len()).collect()).collect::<Vec<String>>()
        };
        assert_eq!(view.doc.contents(), "  one a b ⤦\n  ⤥three ⤦\n  ⤥four");
        assert_eq!([own(0), own(1), own(2)], [vec!["  one ", " "], vec!["three "], vec!["four"]]);
    }

    /// A line without text has them all at its end.
    #[test]
    fn an_empty_line_has_trailing_ones() {
        assert_eq!(shown([true, false, false, false], "   \t", 0), "   \t");
        assert_eq!(shown([false, false, true, false], "   \t", 0), "....");
    }
}
