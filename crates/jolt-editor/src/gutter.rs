// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterLayout.java (createNewUILayout)
// - platform/platform-impl/src/com/intellij/openapi/editor/impl/EditorGutterComponentImpl.java (area widths, separator,
//   calcAnnotationExtraSize)
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.Editor.Gutter)

//! The New UI gutter of a text editor: which areas it has, how wide each is, and where the
//! annotations, the line numbers and the separator line go.

/// `EditorGutterLayout.getInitialGutterWidth()` (`START_ICON_AREA_WIDTH`), which text editors set as
/// the initial icon area width (`setInitialIconAreaWidth`); other editors start the New UI's at 0.
pub const ICONS_AREA_WIDTH: f32 = 17.;
/// `GAP_BETWEEN_ICONS`.
pub const GAP_BETWEEN_ICONS: f32 = 3.;
/// `AllIcons.Gutter.Fold` is 9x9; the folding area adds 2 while the folding outline is shown.
const FOLD_ICON_WIDTH: f32 = 9.;
const FOLDING_OUTLINE_WIDTH: f32 = 2.;
/// `FREE_PAINTERS_EXTRA_RIGHT_AREA_WIDTH`, then a 1px gap.
const EXTRA_RIGHT_FREE_PAINTERS: f32 = 8.;
const LAST_GAP: f32 = 1.;
/// The width of `AllIcons.Debugger.Db_set_breakpoint` (the New UI's `expui/breakpoints/
/// breakpoint.svg`, 14 pixels; unscaled while the editor's scale is within 10% of 1), the least
/// line number area width (`getInitialLineNumberWidth`, a placeholder for breakpoints).
const BREAKPOINT_ICON_WIDTH: f32 = 14.;
/// The separator is drawn this far inside the gutter's right edge (`getWhitespaceSeparatorOffset`).
const SEPARATOR_INSET: f32 = 3.;
/// The gap after the line numbers without a line marker area (`createNewUILayout`).
const GAP_WITHOUT_LINE_MARKERS: f32 = 12.;
/// The width that the line number area counts as in a file's editor without line numbers (`getLineNumberAreaWidth`).
const LINE_NUMBERS_PLACEHOLDER: f32 = 14.;
/// `GAP_BETWEEN_AREAS`: the gap the layout keeps with text annotations that use a margin.
const GAP_BETWEEN_AREAS: f32 = 5.;

/// The gaps of `JBUI.CurrentTheme.Editor.Gutter`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GutterGaps {
    /// `emptyAnnotationAreaWidth`.
    empty_annotations: f32,
    /// `gapAfterVcsMarkersWidth`, used before the line numbers.
    before_line_numbers: f32,
    /// `gapAfterLineNumbersWidth`.
    after_line_numbers: f32,
    /// `gapAfterIconsWidth`, which only a file's editor keeps (`getGapAfterIconsArea`).
    after_icons: f32,
}

impl GutterGaps {
    const DEFAULT: Self = Self { empty_annotations: 4., before_line_numbers: 4., after_line_numbers: 4., after_icons: 4. };

    pub fn of(theme: &jolt_ui::Theme) -> Self {
        let gap = |name: &str| theme.int(&format!("Editor.Gutter.{name}"), 4) as f32;
        Self {
            empty_annotations: gap("emptyAnnotationAreaWidth"),
            before_line_numbers: gap("gapAfterVcsMarkersWidth"),
            after_line_numbers: gap("gapAfterLineNumbersWidth"),
            after_icons: gap("gapAfterIconsWidth"),
        }
    }
}

/// How much larger the gutter's parts are than usual (`EditorImpl.getScale`), the screen's scale, and the theme's gaps.
#[derive(Clone, Copy, Debug)]
pub struct GutterScale {
    pub editor: f32,
    pub device: f32,
    pub gaps: GutterGaps,
}

impl GutterScale {
    /// The usual size.
    pub const ONE: Self = Self { editor: 1., device: 2., gaps: GutterGaps::DEFAULT };

    /// `EditorUIUtil.getEditorScaleFactor`: how much icons are scaled, only if it shows.
    fn icons(self) -> f32 {
        if (1. - self.editor).abs() > 0.1 { self.editor } else { 1. }
    }

    /// An icon's side as drawn: whole device pixels, as its image has.
    pub fn icon(self, side: f32) -> f32 {
        (side * self.icons() * self.device).round() / self.device
    }

    /// The room an icon takes (`getIconWidth`): its image's side in whole pixels.
    pub fn icon_width(self, side: f32) -> f32 {
        self.icon(side).round()
    }

    /// An icon's side as drawn, if it is none that has an image for each scale: its drawing is stretched
    /// (`IconUtil.OldScaledIcon`), and [`Self::width`] is its room.
    pub fn stretched(self, side: f32) -> f32 {
        side * self.icons()
    }

    /// `EditorUIUtil.scaleWidth`.
    pub fn width(self, width: f32) -> f32 {
        (width * self.icons()).trunc()
    }

    /// What is scaled however little the editor is.
    pub fn round(self, length: f32) -> f32 {
        (length * self.editor).round()
    }
}

/// The text annotations' area (`ANNOTATIONS_AREA`): the columns' total width, and whether the
/// gap after them shows (`isShowGapAfterAnnotations`: the last column with text uses a margin).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Annotations {
    pub width: f32,
    pub gap: bool,
}

impl Annotations {
    /// The area's width in the layout (`createNewUILayout`): the empty area without
    /// annotations, else the gap and the columns. The gap is listed before the columns, though
    /// the columns paint from the gutter's left edge (`getAnnotationsAreaOffset` finds the empty
    /// area's place), so it shows after them.
    fn area_width(self, gaps: GutterGaps) -> f32 {
        if self.width > 0. { (if self.gap { GAP_BETWEEN_AREAS } else { 0. }) + self.width } else { gaps.empty_annotations }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GutterLayout {
    /// The text annotations' width, painted from the gutter's left edge.
    pub annotations_width: f32,
    /// Where the line number area starts.
    pub line_numbers_x: f32,
    pub line_numbers_width: f32,
    /// Where the annotations' area ends, and from where to where a click is on the line numbers, their gaps included.
    annotations_end: f32,
    line_numbers_area: (f32, f32),
    pub width: f32,
    pub separator_x: f32,
    /// Where the icons area starts, and its width.
    pub icons_x: f32,
    pub icons_width: f32,
    folding_width: f32,
    extra_right_width: f32,
    /// The gap after them all.
    last_gap: f32,
}

/// What a place in the gutter is, for the mouse (`EditorMouseEventArea`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GutterArea {
    Annotations,
    LineNumbers,
    LineMarkers,
    /// `FOLDING_OUTLINE_AREA`, beside the text past the separator (`isInsideGutterWhitespaceArea`).
    Folding {
        beside_text: bool,
    },
    /// A gap without a kind.
    Gap,
}

/// The folding area and the extra right free painters', at the editor's scale.
fn right_areas(scale: GutterScale) -> (f32, f32) {
    (scale.round(FOLD_ICON_WIDTH) + FOLDING_OUTLINE_WIDTH, scale.round(EXTRA_RIGHT_FREE_PAINTERS))
}

impl GutterLayout {
    /// The layout of a text editor gutter with line numbers, line markers and the folding outline
    /// shown (the defaults), no annotations, and the free painter areas hidden until something
    /// paints there. `max_line_number_width` is the width of the largest line number in the line
    /// number font (`calcLineNumbersAreaWidth`).
    pub fn new(max_line_number_width: f32, annotations: Annotations) -> Self {
        Self::with_icons_area(max_line_number_width, annotations, ICONS_AREA_WIDTH, true, GutterScale::ONE)
    }

    /// The layout with an icons area `icons_width` wide (`getIconsAreaWidth`), for a file's editor
    /// or another (`EditorUtil.isRealFileEditor`).
    pub fn with_icons_area(
        max_line_number_width: f32,
        annotations: Annotations,
        icons_width: f32,
        file_editor: bool,
        scale: GutterScale,
    ) -> Self {
        let (folding_width, extra_right_width) = right_areas(scale);
        let annotations_end = annotations.area_width(scale.gaps);
        let line_numbers_x = annotations_end + scale.gaps.before_line_numbers;
        let line_numbers_width = scale.icon_width(BREAKPOINT_ICON_WIDTH).max(max_line_number_width);
        let icons_x = line_numbers_x + line_numbers_width + scale.gaps.after_line_numbers;
        let gap = if file_editor { scale.width(scale.gaps.after_icons) } else { 0. };
        let width = icons_x + icons_width + gap + folding_width + extra_right_width + LAST_GAP;
        Self {
            annotations_width: annotations.width,
            line_numbers_x,
            line_numbers_width,
            annotations_end,
            line_numbers_area: (annotations_end, icons_x),
            width,
            separator_x: width - SEPARATOR_INSET,
            icons_x,
            icons_width,
            folding_width,
            extra_right_width,
            last_gap: LAST_GAP,
        }
    }
}

impl GutterLayout {
    /// Where the extra right free painters area starts (`getExtraLineMarkerFreePaintersAreaOffset`),
    /// before its 1-pixel gap at the gutter's right edge.
    pub fn extra_right_free_painters_x(&self) -> f32 {
        self.width - self.last_gap - self.extra_right_width
    }

    /// The extra right free painters area's width (`getExtraRightFreePaintersAreaWidth`).
    pub fn extra_right_free_painters_width(&self) -> f32 {
        self.extra_right_width
    }

    /// `getEditorMouseAreaByOffset`: each area up to and with its right edge.
    pub fn area_at(&self, x: f32) -> GutterArea {
        let (folding, folding_width) = self.folding_area();
        if x <= self.annotations_end {
            GutterArea::Annotations
        } else if self.line_numbers_area.0 < x && x <= self.line_numbers_area.1 {
            GutterArea::LineNumbers
        } else if folding < x && x <= folding + folding_width {
            GutterArea::Folding { beside_text: x > self.separator_x }
        } else if x <= self.width - self.last_gap && self.icons_x < self.width {
            GutterArea::LineMarkers
        } else {
            GutterArea::Gap
        }
    }

    /// Where the folding area starts, and how wide it is.
    pub fn folding_area(&self) -> (f32, f32) {
        (self.width - self.last_gap - self.extra_right_width - self.folding_width, self.folding_width)
    }

    /// The layout with the folding outline off, in a file's editor.
    pub fn without_folding_outline(self) -> Self {
        Self {
            width: self.width - FOLDING_OUTLINE_WIDTH,
            separator_x: self.separator_x - FOLDING_OUTLINE_WIDTH,
            folding_width: self.folding_width - FOLDING_OUTLINE_WIDTH,
            ..self
        }
    }

    /// The layout with the gutter icons off (`areGutterIconsShown`), whose area then has no least width.
    pub fn without_icons(self, file_editor: bool, scale: GutterScale) -> Self {
        let hidden = self.icons_width + if file_editor { scale.width(scale.gaps.after_icons) } else { 0. };
        Self { width: self.width - hidden, separator_x: self.separator_x - hidden, icons_width: 0., ..self }
    }

    /// The layout without the folding area (`getFoldingAreaWidth` of an editor not a file's,
    /// its folding outline hidden).
    pub fn without_folding_area(self) -> Self {
        Self { width: self.width - self.folding_width, separator_x: self.separator_x - self.folding_width, ..self }
    }

    /// `calcAnnotationExtraSize`, in distraction free mode: how much wider the gutter of an editor `view_width` wide gets, for
    /// the text up to the right margin at `right_margin` to be in the editor's middle.
    pub fn extra_width_to_center(&self, view_width: f32, right_margin: f32, scale: GutterScale) -> f32 {
        if right_margin <= 0. || right_margin >= view_width {
            return 0.;
        }
        // `getLineNumberAreaWidth`: room is kept for the numbers without them too.
        let line_numbers = if self.line_numbers_width > 0. { self.line_numbers_width } else { scale.round(LINE_NUMBERS_PLACEHOLDER) };
        let line_markers = self.folding_area().0 - self.icons_x;
        let areas = line_markers + line_numbers + self.folding_width + 2. * GAP_BETWEEN_AREAS;
        let centered = ((view_width - right_margin) / 2.).trunc() - areas;
        (centered - self.annotations_width).max(0.)
    }

    /// The layout with the `extra` width after the annotations (`getNewUIDFMLayout`), or outside of distraction free mode after
    /// the line numbers (`getNewUiLayout`).
    pub fn with_extra_width(self, extra: f32, distraction_free: bool) -> Self {
        Self {
            line_numbers_x: self.line_numbers_x + if distraction_free { extra } else { 0. },
            line_numbers_area: if distraction_free {
                (self.line_numbers_area.0 + extra, self.line_numbers_area.1 + extra)
            } else {
                self.line_numbers_area
            },
            icons_x: self.icons_x + extra,
            width: self.width + extra,
            separator_x: self.separator_x + extra,
            ..self
        }
    }

    /// The layout without the line marker area (`isLineMarkerAreaShown` off) or the folding area, in
    /// an editor not a file's: the line numbers with a gap on either side.
    pub fn without_line_markers(self, gaps: GutterGaps) -> Self {
        let width = gaps.before_line_numbers + self.line_numbers_width + GAP_WITHOUT_LINE_MARKERS;
        Self {
            annotations_width: 0.,
            line_numbers_x: gaps.before_line_numbers,
            annotations_end: 0.,
            line_numbers_area: (0., gaps.before_line_numbers + self.line_numbers_width),
            width,
            separator_x: width - SEPARATOR_INSET,
            icons_x: width,
            icons_width: 0.,
            ..self
        }
    }

    /// No gutter, as an editor embedded in a component has (`EditorTextField`).
    pub fn none() -> Self {
        Self {
            annotations_width: 0.,
            line_numbers_x: 0.,
            line_numbers_width: 0.,
            annotations_end: 0.,
            line_numbers_area: (0., 0.),
            width: 0.,
            separator_x: 0.,
            icons_x: 0.,
            icons_width: 0.,
            folding_width: 0.,
            extra_right_width: 0.,
            last_gap: 0.,
        }
    }

    /// With neither line numbers nor line markers: the folding area alone.
    pub fn only_folding(scale: GutterScale) -> Self {
        let (width, _) = right_areas(scale);
        Self { width, separator_x: width - SEPARATOR_INSET, folding_width: width, ..Self::none() }
    }

    /// The layout without line numbers (`isLineNumbersShown` off): the gap before them, their
    /// area and the gap after them are left out.
    pub fn without_line_numbers(annotations: Annotations, icons_width: f32, file_editor: bool, scale: GutterScale) -> Self {
        let (folding_width, extra_right_width) = right_areas(scale);
        let area = annotations.area_width(scale.gaps);
        let gap = if file_editor { scale.width(scale.gaps.after_icons) } else { 0. };
        let width = area + icons_width + gap + folding_width + extra_right_width + LAST_GAP;
        Self {
            annotations_width: annotations.width,
            line_numbers_x: area,
            line_numbers_width: 0.,
            annotations_end: area,
            line_numbers_area: (area, area),
            width,
            separator_x: width - SEPARATOR_INSET,
            icons_x: area,
            icons_width,
            folding_width,
            extra_right_width,
            last_gap: LAST_GAP,
        }
    }
}

/// Java's `FontMetrics.stringWidth` rounds the advance sum.
pub fn string_width(advance_sum: f32) -> f32 {
    (advance_sum + 0.5).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_digit_file_matches_intellij() {
        // "27" in JetBrains Mono 12: 2 x 7.2 = 14.4, rounded to 14. IntelliJ's gutter is 67px with
        // the separator at 64.
        let layout = GutterLayout::new(string_width(14.4), Annotations::default());
        assert_eq!(layout.width, 67.);
        assert_eq!(layout.separator_x, 64.);
        assert_eq!(layout.line_numbers_x + layout.line_numbers_width, 22.);
    }

    #[test]
    fn places_are_in_their_areas() {
        let layout = GutterLayout::new(14., Annotations::default());
        let folding = GutterArea::Folding { beside_text: false };
        let areas = [1., 4., 5., 26., 27., 47., 48., 58., 59., 66., 67.].map(|x| layout.area_at(x));
        use GutterArea::{Annotations as A, Gap, LineMarkers as M, LineNumbers as N};
        assert_eq!(areas, [A, A, N, N, M, M, folding, folding, M, M, Gap]);
        let only_folding = GutterLayout::only_folding(GutterScale::ONE);
        assert_eq!([4., 10.].map(|x| only_folding.area_at(x)), [folding, GutterArea::Folding { beside_text: true }]);
    }

    #[test]
    fn a_gutter_without_line_markers_matches_intellij() {
        let layout = GutterLayout::with_icons_area(14., Annotations::default(), 0., false, GutterScale::ONE)
            .without_line_markers(GutterGaps::DEFAULT);
        assert_eq!((layout.line_numbers_x, layout.separator_x, layout.width), (4., 27., 30.));
    }

    #[test]
    fn distraction_free_mode_centers_the_text_as_intellij() {
        // An editor 1196 pixels wide with its right margin at 120 columns of 8 pixels: IntelliJ's text starts at 107.
        let layout = GutterLayout::without_line_numbers(Annotations::default(), 0., true, GutterScale::ONE)
            .without_icons(true, GutterScale::ONE)
            .without_folding_outline();
        let extra = layout.extra_width_to_center(1196., 960., GutterScale::ONE);
        assert_eq!(extra, 85.);
        assert_eq!(layout.with_extra_width(extra, true).width, 107.);
        // The line numbers stay at the left in presentation mode.
        let numbered = GutterLayout::with_icons_area(14., Annotations::default(), 0., false, GutterScale::ONE);
        assert_eq!(numbered.with_extra_width(extra, false).line_numbers_x, numbered.line_numbers_x);
        assert_eq!(numbered.with_extra_width(extra, true).line_numbers_x, numbered.line_numbers_x + extra);
        assert_eq!(numbered.with_extra_width(extra, false).width, numbered.width + extra);
        assert_eq!(layout.extra_width_to_center(960., 960., GutterScale::ONE), 0.);
        assert_eq!(layout.extra_width_to_center(1000., 960., GutterScale::ONE), 0.);
    }

    #[test]
    fn diff_gutter_matches_intellij() {
        // A diff editor isn't a file's: its icons area fits its 14 pixel arrows
        // (`calcIconAreaWidth`: 1 + 14, then 1 more) with no gap after it, and IntelliJ's diff
        // gutter for an eleven line file is 62 pixels.
        let icons = crate::markup::icons_area_width(0., [&[14.][..]], GAP_BETWEEN_ICONS);
        assert_eq!(icons, 16.);
        let layout = GutterLayout::with_icons_area(string_width(14.4), Annotations::default(), icons, false, GutterScale::ONE);
        assert_eq!(layout.width, 62.);
        assert_eq!(layout.icons_x, 26.);
    }

    #[test]
    fn annotations_move_the_line_numbers_as_in_intellij() {
        // IntelliJ annotating a four line file: a filler of 8, "10/12/2026" (69) and "Lovelace"
        // (55) with their 5 pixel margins; its gutter grows from 67 to 210 pixels.
        let plain = GutterLayout::new(8., Annotations::default());
        let annotated = GutterLayout::new(8., Annotations { width: 8. + 74. + 60., gap: true });
        assert_eq!(plain.width, 67.);
        assert_eq!(annotated.width, 210.);
        assert_eq!(annotated.annotations_width, 142.);
    }
}
