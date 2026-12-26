// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (calcAnnotationsSize, paintAnnotations)
// - platform/editor-ui-api/src/com/intellij/openapi/editor/TextAnnotationGutterProvider.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotationsSettings.java (getOrderedColors, getAnchorIndexes)
// - platform/analysis-impl/src/com/intellij/codeHighlighting/ColorGenerator.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/UpToDateLineNumberProviderImpl.java

//! Text annotations in the gutter (`TextAnnotationGutterProvider`s), such as a VCS annotation's
//! dates and authors: columns of text per line at the gutter's left, each line in its color over
//! its background.

use std::any::Any;
use std::rc::Rc;

use gpui::{App, Context, Hsla, SharedString, Window};
use jolt_theme::{Color, EditorColorsScheme};
use jolt_ui::editor_hint::GutterTooltip;
use jolt_ui::text_metrics::java_string_width;

use crate::gutter::Annotations;
use crate::line_status::MarkedRange;

/// `GAP_BETWEEN_ANNOTATIONS`: what a column using a margin adds after its widest text.
pub const GAP_BETWEEN_ANNOTATIONS: f32 = 5.;

/// `AnnotationsSettings`: five anchor colors and four between each two.
const ANCHORS: usize = 5;
const COLORS_BETWEEN_ANCHORS: usize = 4;

/// The scheme's colors for the ages of lines, the anchors and those between them (`getOrderedColors`).
pub fn annotation_palette(scheme: &EditorColorsScheme) -> Vec<Hsla> {
    let anchors: Vec<Color> = anchors(scheme).map(|(_, color)| color).collect();
    palette_of(&anchors).into_iter().map(jolt_ui::hsla).collect()
}

/// The numbers of the palette's anchors, each with the place it has in the palette (`getAnchorIndexes`).
pub fn annotation_anchors(scheme: &EditorColorsScheme) -> Vec<(usize, usize)> {
    anchors(scheme).enumerate().map(|(place, (number, _))| (number, place * (COLORS_BETWEEN_ANCHORS + 1))).collect()
}

/// The anchors that the scheme has a color for.
fn anchors(scheme: &EditorColorsScheme) -> impl Iterator<Item = (usize, Color)> {
    (1..=ANCHORS).filter_map(|number| Some((number, scheme.color(&format!("VCS_ANNOTATIONS_COLOR_{number}"))?)))
}

/// `ColorGenerator.generateLinearColorSequence`.
fn palette_of(anchors: &[Color]) -> Vec<Color> {
    // `JBColor.GRAY`.
    let mut colors = vec![anchors.first().copied().unwrap_or(Color::rgb(128, 128, 128))];
    for pair in anchors.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        for step in 1..=COLORS_BETWEEN_ANCHORS {
            let ratio = step as f32 / (COLORS_BETWEEN_ANCHORS + 1) as f32;
            let mix = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * ratio) as u8;
            colors.push(Color { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: 255 });
        }
        colors.push(to);
    }
    colors
}

/// What of an editor's annotations the mouse is on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnnotatedLine {
    /// A line of the text annotated.
    Line(usize),
    /// A line changed since (`UpToDateLineNumberProvider.ABSENT_LINE_NUMBER`), and the line where the change starts in the text
    /// annotated.
    Changed(usize),
    /// The space below the last line.
    None,
}

/// Where annotations come from, and what the mouse does on them (`ActiveAnnotationGutter`, `EditorGutterAction`). Its lines are
/// those annotated, not those shown.
pub trait AnnotationProvider: Any {
    fn annotation(&self, cx: &App) -> GutterAnnotation;

    /// `getToolTip`.
    fn tooltip(&self, line: usize, cx: &App) -> Option<GutterTooltip>;

    /// `doAction`: a click on a line's texts.
    fn click(&self, line: usize, window: &mut Window, cx: &mut App);

    /// A click on a link in a tooltip (`TooltipLinkHandler.handleLink`).
    fn open_link(&self, link: &str, window: &mut Window, cx: &mut App);

    /// The mouse is over the annotation of the line `shown` now, which is the line `annotated`.
    fn hover(&self, shown: usize, annotated: usize, cx: &mut Context<crate::Editor>);
}

/// The annotations an editor shows: their columns, and for each line its text color and
/// background, which all columns share.
#[derive(Clone, Debug, Default)]
pub struct GutterAnnotation {
    pub columns: Vec<AnnotationColumn>,
    pub foreground: Vec<Hsla>,
    pub background: Vec<Option<Hsla>>,
}

/// A column (`TextAnnotationGutterProvider`): its text for each line, painted `left_margin` from its left edge
/// (`getLeftMargin`), and whether it ends in the gap between annotations
/// (`useMargin`). A filler (`TextAnnotationGutterProvider.Filler`) has no text, only its width.
#[derive(Clone, Debug, Default)]
pub struct AnnotationColumn {
    pub lines: Vec<SharedString>,
    pub filler: Option<f32>,
    pub margin: bool,
    pub left_margin: f32,
    /// Whether its texts are only to be read: a click on them does nothing, and they have no tooltip (it is no
    /// `EditorGutterAction`).
    pub is_inert: bool,
}

/// An editor's annotations, whose lines are those of the VCS's text: each line shown takes the one it is there, and a changed
/// line has none (`UpToDateLineNumberProviderImpl`).
#[derive(Clone)]
pub(crate) struct ShownAnnotation {
    pub(crate) provider: Option<Rc<dyn AnnotationProvider>>,
    annotation: Rc<GutterAnnotation>,
    /// For each line of the document its line in the VCS's text.
    lines: Rc<Vec<Option<usize>>>,
    /// The width of each column's lines in the VCS's text.
    text_widths: Rc<Vec<Vec<f32>>>,
    /// The columns' widths (`calcAnnotationsSize`).
    pub(crate) widths: Vec<f32>,
}

impl ShownAnnotation {
    pub(crate) fn new(annotation: GutterAnnotation, changes: Option<&[MarkedRange]>, line_count: usize, cx: &App) -> Self {
        let theme = jolt_ui::ActiveTheme::theme(cx);
        // The New UI's `JBFont.regular()`.
        let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
        let width = |text: &SharedString| f32::from(java_string_width(text, &font, size, cx));
        let text_widths = annotation.columns.iter().map(|column| column.lines.iter().map(width).collect()).collect();
        let mut shown = Self {
            provider: None,
            annotation: Rc::new(annotation),
            lines: Rc::default(),
            text_widths: Rc::new(text_widths),
            widths: Vec::new(),
        };
        shown.set_changes(changes, line_count);
        shown
    }

    /// Finds the lines again for a text with other changes, none for a file that isn't compared.
    pub(crate) fn set_changes(&mut self, changes: Option<&[MarkedRange]>, line_count: usize) {
        self.lines = Rc::new(lines_in_vcs(changes.unwrap_or_default(), line_count));
        self.widths = self.column_widths();
    }

    /// The widest text shown with the gap when the column uses a margin, or a filler's width; a column without text takes no
    /// room.
    fn column_widths(&self) -> Vec<f32> {
        let columns = self.annotation.columns.iter().zip(self.text_widths.iter());
        let width = |(column, widths): (&AnnotationColumn, &Vec<f32>)| {
            let shown = self.lines.iter().flatten().filter_map(|line| widths.get(*line));
            let widest = shown.copied().fold(column.filler.unwrap_or(0.), f32::max);
            if widest > 0. && column.margin { widest + GAP_BETWEEN_ANNOTATIONS } else { widest }
        };
        columns.map(width).collect()
    }

    /// Follows an edit that replaced lines `first..=last` with `first` and `inserted` more, until the text is compared again:
    /// the edited lines are changed ones, and those after them move with the text.
    pub(crate) fn edit(&mut self, first: usize, last: usize, inserted: usize) {
        if first < self.lines.len() {
            let end = (last + 1).min(self.lines.len());
            Rc::make_mut(&mut self.lines).splice(first..end, std::iter::repeat_n(None, inserted + 1));
        }
    }

    pub(crate) fn columns(&self) -> impl DoubleEndedIterator<Item = (&AnnotationColumn, f32)> {
        self.annotation.columns.iter().zip(self.widths.iter().copied())
    }

    /// A shown line's line in the VCS's text, with its text color and background.
    pub(crate) fn line(&self, line: usize) -> Option<(usize, Hsla, Option<Hsla>)> {
        let line = self.annotated_line(line)?;
        Some((line, *self.annotation.foreground.get(line)?, self.annotation.background.get(line).copied().flatten()))
    }

    pub(crate) fn annotated_line(&self, line: usize) -> Option<usize> {
        self.lines.get(line).copied().flatten()
    }

    /// What a line shown is of the text annotated (`LineStatusTracker.transferLineToVcs`, `approximate` for a changed line).
    pub(crate) fn place_of(&self, line: usize) -> AnnotatedLine {
        self.annotated_line(line).map_or_else(
            || {
                let before = self.lines.iter().take(line).rev().find_map(|line| *line);
                AnnotatedLine::Changed(before.map_or(0, |before| before + 1))
            },
            AnnotatedLine::Line,
        )
    }

    /// The area the gutter keeps for the columns: their total width, and the gap after them when
    /// the last column with any width uses a margin (`myGapAfterAnnotations`).
    pub(crate) fn area(&self) -> Annotations {
        let gap = self.columns().rev().find(|(_, width)| *width > 0.).is_some_and(|(column, _)| column.margin);
        Annotations { width: self.widths.iter().sum(), gap }
    }
}

/// `LineStatusTracker.transferLineToVcs` for each line, those within a change (`isLineModified`) having none.
fn lines_in_vcs(changes: &[MarkedRange], line_count: usize) -> Vec<Option<usize>> {
    let mut lines = Vec::with_capacity(line_count);
    let (mut current, mut vcs) = (0, 0);
    for MarkedRange { range, .. } in changes {
        lines.extend((current..range.line1).map(|line| Some(line - current + vcs)));
        lines.extend((range.line1..range.line2).map(|_| None));
        (current, vcs) = (range.line2, range.vcs_line2);
    }
    lines.extend((current..line_count).map(|line| Some(line - current + vcs)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_lie_between_the_anchors() {
        let mut scheme = EditorColorsScheme::clone(&jolt_theme::load_editor_scheme("Default", jolt_theme::Os::Mac).unwrap());
        assert_eq!(annotation_anchors(&scheme), [(1, 0), (2, 5), (3, 10), (4, 15), (5, 20)]);
        assert_eq!(annotation_palette(&scheme).len(), 21);
        scheme.set_color("VCS_ANNOTATIONS_COLOR_2", jolt_theme::OwnColor::Empty);
        assert_eq!(annotation_anchors(&scheme), [(1, 0), (3, 5), (4, 10), (5, 15)]);
        let palette = palette_of(&[Color::rgb(0, 0, 0), Color::rgb(100, 50, 9), Color::rgb(0, 0, 0)]);
        assert_eq!(palette.len(), 11);
        assert_eq!(palette[..3], [Color::rgb(0, 0, 0), Color::rgb(20, 10, 1), Color::rgb(40, 20, 3)]);
        assert_eq!(palette_of(&[Color::BLACK]), [Color::BLACK]);
        assert_eq!(palette_of(&[]), [Color::rgb(128, 128, 128)]);
    }

    #[test]
    fn lines_are_those_of_the_vcs_text() {
        // Line 1 differs in white space only, a line is new after "b", and "d" is gone.
        let changes = crate::line_status::compute_marked("a\nb\nc\nd\ne\n", "a\n  b\nnew\nc\ne\n");
        assert_eq!(lines_in_vcs(&changes, 6), [Some(0), None, None, Some(2), Some(4), Some(5)]);
        assert_eq!(lines_in_vcs(&[], 2), [Some(0), Some(1)]);
    }

    #[test]
    fn edits_clear_the_changed_lines_and_move_the_rest() {
        let mut shown = ShownAnnotation {
            provider: None,
            annotation: Rc::default(),
            lines: Rc::new((0..4).map(Some).collect()),
            text_widths: Rc::default(),
            widths: Vec::new(),
        };
        // A new line typed at the end of line 1: line 1 and the new line are changed.
        shown.edit(1, 1, 1);
        assert_eq!(*shown.lines, [Some(0), None, None, Some(2), Some(3)]);
        // Lines 2 to 3 joined: one changed line left.
        shown.edit(2, 3, 0);
        assert_eq!(*shown.lines, [Some(0), None, None, Some(3)]);
        assert_eq!([0, 2, 3].map(|line| shown.place_of(line)), [AnnotatedLine::Line(0), AnnotatedLine::Changed(1), AnnotatedLine::Line(3)]);
    }
}
