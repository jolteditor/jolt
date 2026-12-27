// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/openapi/editor/markup/HighlighterTargetArea.java
// - platform/editor-ui-api/src/com/intellij/openapi/editor/markup/SeparatorPlacement.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffLineMarkerRenderer.kt
// - platform/diff-impl/src/com/intellij/diff/util/DiffDrawUtil.java (PaintMode, drawChunkBorderLine, DiffDefaultBorderRenderer)
// - platform/editor-ui-api/src/com/intellij/openapi/editor/markup/GutterIconRenderer.java
// - platform/diff-impl/src/com/intellij/diff/util/DiffGutterRenderer.java

//! The editor's markup model as the diff uses it: range highlighters, each with a background over
//! its lines or its characters, a renderer in the gutter, a separator line, or a color in the
//! error stripe.

use gpui::{App, Hsla, SharedString, Window};
use jolt_ui::ActiveTheme as _;
use jolt_ui::editor_hint::GutterTooltip;
use std::ops::Range;
use std::rc::Rc;

/// What a highlighter's background covers (`HighlighterTargetArea`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetArea {
    /// Whole lines, `start_line..end_line`, across the text area (`LINES_IN_RANGE`).
    Lines { start_line: usize, end_line: usize },
    /// The characters `start..end` (`EXACT_RANGE`).
    Exact { start: usize, end: usize },
}

/// Where a separator line goes on its line (`SeparatorPlacement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeparatorPlacement {
    Top,
    Bottom,
}

/// A line drawn across the text area at a line's top or bottom (`DiffDefaultBorderRenderer`): one
/// pixel, two for a double line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineSeparator {
    pub line: usize,
    pub placement: SeparatorPlacement,
    pub color: Hsla,
    pub double: bool,
    /// Whether it goes on in the gutter's part after the whitespace separator (`DiffFoldingGutterLineRenderer`).
    pub in_gutter: bool,
}

/// What a diff marker fills (`DiffDrawUtil.BackgroundType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundType {
    None,
    Default,
    Ignored,
}

/// How a diff marker paints a part of the gutter (`DiffDrawUtil.PaintMode`): its background and
/// whether it is outlined (`BorderType.LINE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintMode {
    pub background: BackgroundType,
    pub border: bool,
}

impl PaintMode {
    pub const DEFAULT: Self = Self { background: BackgroundType::Default, border: false };
    pub const IGNORED: Self = Self { background: BackgroundType::Ignored, border: false };
    pub const EXCLUDED_EDITOR: Self = Self { background: BackgroundType::None, border: true };
    pub const EXCLUDED_GUTTER: Self = Self { background: BackgroundType::Ignored, border: true };
}

/// A change's mark in the gutter (`DiffLineMarkerRenderer`): its lines filled with the change's
/// color across the gutter, the part from the whitespace separator to the text by `editor_mode`
/// and the rest by `gutter_mode`; an empty range is a two-pixel line where the lines meet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiffGutterMarker {
    pub start_line: usize,
    pub end_line: usize,
    /// `TextDiffType.getColor` and `getIgnoredColor`.
    pub color: Hsla,
    pub ignored_color: Hsla,
    pub editor_mode: PaintMode,
    pub gutter_mode: PaintMode,
    pub aligned_sides: bool,
}

/// What a click on a gutter icon does.
pub type GutterIconAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// An icon in the gutter's icons area on the highlighter's first line, at the area's left
/// (`GutterIconRenderer` with `Alignment.LEFT`, as `DiffGutterRenderer` is): a navigation action,
/// which a click with the first button performs. It shows with the gutter icons off as well (`NonHideableIconGutterMark`).
#[derive(Clone)]
pub struct GutterIcon {
    /// The icon's path and its width and height.
    pub path: SharedString,
    pub size: f32,
    pub tooltip: Option<GutterTooltip>,
    pub on_click: GutterIconAction,
    /// Shown but not working yet: marked so.
    pub unported: bool,
}

impl std::fmt::Debug for GutterIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GutterIcon").field("path", &self.path).field("size", &self.size).field("tooltip", &self.tooltip).finish()
    }
}

/// `HighlighterLayer.ADDITIONAL_SYNTAX`.
pub const ADDITIONAL_SYNTAX_LAYER: i32 = 3000;

/// A bar along lines at the end of the gutter's part before the whitespace separator, which a click does something to
/// (`LocalTrackerDiffUtil.ToggleAreaThumbRenderer`).
#[derive(Clone)]
pub struct AreaBar {
    pub color: Hsla,
    pub tooltip: GutterTooltip,
    pub on_click: GutterIconAction,
}

impl std::fmt::Debug for AreaBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AreaBar").field("color", &self.color).field("tooltip", &self.tooltip).finish()
    }
}

/// A range highlighter (`RangeHighlighter`): painted by `layer`, higher over lower.
#[derive(Debug, Clone)]
pub struct RangeHighlighter {
    pub target: TargetArea,
    pub layer: i32,
    pub background: Option<Hsla>,
    /// The color it marks the error stripe with (`getErrorStripeColor`).
    pub stripe_color: Option<Hsla>,
    pub gutter: Option<DiffGutterMarker>,
    pub area_bar: Option<AreaBar>,
    pub separator: Option<LineSeparator>,
    pub gutter_icon: Option<GutterIcon>,
}

impl RangeHighlighter {
    pub fn new(target: TargetArea, layer: i32) -> Self {
        Self { target, layer, background: None, stripe_color: None, gutter: None, area_bar: None, separator: None, gutter_icon: None }
    }

    /// `EditorColors.SEARCH_RESULT_ATTRIBUTES` over a range.
    pub fn search_result(start: usize, end: usize, layer: i32, cx: &App) -> Self {
        let attributes = cx.theme().scheme_attributes("SEARCH_RESULT_ATTRIBUTES");
        let mut highlighter = Self::new(TargetArea::Exact { start, end }, layer);
        highlighter.background = attributes.as_ref().and_then(|a| a.background).map(jolt_ui::hsla);
        highlighter.stripe_color = attributes.as_ref().and_then(|a| a.error_stripe).map(jolt_ui::hsla);
        highlighter
    }

    /// `getAffectedAreaStartOffset` and `getAffectedAreaEndOffset`.
    pub fn affected_area(&self, document: &crate::Document) -> Range<usize> {
        match self.target {
            TargetArea::Lines { start_line, end_line } => lines_area(document, start_line, end_line),
            TargetArea::Exact { start, end } => start..end,
        }
    }

    /// Whether something of it may show in some lines or between them and those beside them, `offsets` being their text's.
    pub fn is_near(&self, lines: &Range<usize>, offsets: &Range<usize>) -> bool {
        let touches = |area: Range<usize>, shown: &Range<usize>| area.start <= shown.end && area.end >= shown.start;
        (match self.target {
            TargetArea::Lines { start_line, end_line } => touches(start_line..end_line, lines),
            TargetArea::Exact { start, end } => touches(start..end, offsets),
        }) || self.separator.is_some_and(|separator| touches(separator.line..separator.line + 1, lines))
            || self.gutter.is_some_and(|marker| touches(marker.start_line..marker.end_line, lines))
    }

    /// The line its gutter icon shows on: the first of its range.
    pub fn first_line(&self, document: &crate::Document) -> usize {
        match self.target {
            // One past the last line stands for the text's end (`DiffGutterOperation.lineToOffset`).
            TargetArea::Lines { start_line, .. } => start_line.min(document.line_count().saturating_sub(1)),
            TargetArea::Exact { start, .. } => document.position_of(start.min(document.len_chars())).0,
        }
    }
}

/// The text of whole lines, the last one's line break included.
pub fn lines_area(document: &crate::Document, start_line: usize, end_line: usize) -> Range<usize> {
    let start = |line| if line < document.line_count() { document.char_index(line, 0) } else { document.len_chars() };
    start(start_line)..start(end_line.max(start_line))
}

/// `EditorGutterComponentImpl.calcIconAreaWidth` for an editor that starts its icons area at
/// `start`: one more than the widest row of icons, each row a pixel wider than its icons and the
/// gaps between them.
pub fn icons_area_width<'a>(start: f32, rows: impl IntoIterator<Item = &'a [f32]>, gap: f32) -> f32 {
    let mut area = start;
    for row in rows {
        let width = 1. + row.iter().sum::<f32>() + gap * row.len().saturating_sub(1) as f32;
        if area < width {
            area = width + 1.;
        }
    }
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_touches_lines_is_near_them() {
        let near = |target| RangeHighlighter::new(target, 0).is_near(&(10..20), &(100..200));
        let lines = |start_line, end_line| near(TargetArea::Lines { start_line, end_line });
        assert_eq!([lines(0, 9), lines(0, 10), lines(12, 12), lines(20, 25), lines(21, 25)], [false, true, true, true, false]);
        let exact = |start, end| near(TargetArea::Exact { start, end });
        assert_eq!([exact(0, 99), exact(0, 100), exact(0, 900), exact(200, 200), exact(201, 300)], [false, true, true, true, false]);
        // A line between lines shows beside them, whatever the target.
        let mut separator = RangeHighlighter::new(TargetArea::Lines { start_line: 0, end_line: 0 }, 0);
        separator.separator =
            Some(LineSeparator { line: 9, placement: SeparatorPlacement::Bottom, color: gpui::black(), double: false, in_gutter: false });
        assert!(separator.is_near(&(10..20), &(100..200)));
        assert!(!separator.is_near(&(11..20), &(100..200)));
    }
}
