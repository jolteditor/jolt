// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelPainter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelIcon.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TagPainter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TooltipReferencesPanel.java

//! The labels of a commit's branches and tags: the one at the end of its row, and the tooltip that
//! lists them.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, FontWeight, Hsla, IntoElement, ParentElement as _, Pixels, Styled as _, Window, canvas, div, point, px,
};
use jolt_ui::{ActiveTheme as _, FontMetrics};

use crate::commit_details;

/// A commit's reference label (`GitRefManager.groupForTable` in the default compact view, tag
/// names hidden): the group's name, empty for tags, and the colors of its tags, one per type of
/// reference, twice for a type with several (`SimpleRefGroup.getColors`).
#[derive(Clone)]
pub(crate) struct RefLabel {
    pub(crate) name: String,
    pub(crate) colors: Vec<RefColor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefColor {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

impl RefColor {
    /// `GitRefManager`'s colors.
    pub(crate) fn color(self, theme: &jolt_ui::Theme) -> Hsla {
        match self {
            RefColor::Head => theme.color_or("VersionControl.GitLog.headIconColor", 0xF5D273),
            RefColor::LocalBranch => theme.color_or("VersionControl.GitLog.localBranchIconColor", 0x5FAD65),
            RefColor::RemoteBranch => theme.color_or("VersionControl.GitLog.remoteBranchIconColor", 0xB589EC),
            RefColor::Tag => theme.color_or("VersionControl.GitLog.tagIconColor", 0x868A91),
        }
    }
}

/// `TooltipReferencesPanel`: its layout's gaps (`ReferencesPanel.H_GAP`, `V_GAP`, which is none),
/// `IdeTooltip`'s component border (`Borders.empty(1, 3, 2, 3)`: top, left, bottom, right) and the
/// labels' icon gap (`setIconTextGap(2)`).
const TOOLTIP_H_GAP: f32 = 4.;

const TOOLTIP_BORDER: (f32, f32, f32, f32) = (1., 3., 2., 3.);

const TOOLTIP_ICON_TEXT_GAP: f32 = 2.;

/// A line of the labels' tooltip: its tags (their type and how many), and its text.
pub(crate) type TooltipLine = (Option<(RefColor, usize)>, String);

/// The label at the subject cell's right end (`LabelPainter.paint`, right-aligned): 4 pixels in,
/// the tags icon, a pixel, the name in the reference font (the label font a point smaller), and
/// 4 pixels, over the row's background so it covers the subject's end.
/// A reference label's width (`VcsLogLabelPainter.getSize`), as [`render_label`] lays it out.
pub(crate) fn label_width(label: &RefLabel, window: &Window, cx: &App) -> f32 {
    const LEFT_PADDING: f32 = 4.;
    const RIGHT_PADDING: f32 = 4.;
    const ICON_TEXT_PADDING: f32 = 1.;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let icon_width = label_icon_width(metrics.height as f32, label.colors.len());
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_width = if label.name.is_empty() {
        0.
    } else {
        ICON_TEXT_PADDING + f32::from(jolt_ui::text_metrics::java_string_width(&label.name, &font, size, window))
    };
    LEFT_PADDING + icon_width + text_width + RIGHT_PADDING
}

/// The labels at the end of a commit's cell, or after its graph where they don't fit (`RealCommitRendererComponent.paintComponent`).
pub(crate) fn render_label(label: RefLabel, graph_width: f32, background: Hsla, window: &Window, cx: &App) -> AnyElement {
    const LEFT_PADDING: f32 = 4.;
    const RIGHT_PADDING: f32 = 4.;
    const ICON_TEXT_PADDING: f32 = 1.;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    // `calculatePresentation`: the icon is as tall as the font.
    let icon_size = metrics.height as f32;
    let icon_width = label_icon_width(icon_size, label.colors.len());
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let text_width = if label.name.is_empty() {
        0.
    } else {
        ICON_TEXT_PADDING + f32::from(jolt_ui::text_metrics::java_string_width(&label.name, &font, size, window))
    };
    let width = LEFT_PADDING + icon_width + text_width + RIGHT_PADDING;
    let colors: Vec<Hsla> = label.colors.iter().map(|color| color.color(theme)).collect();
    let foreground = theme.color_or("VersionControl.Log.Commit.Reference.foreground", 0x909090);
    let baseline = metrics.colored_component_baseline(super::cells::row_height(cx) as i32);
    let icon_y = ((super::cells::row_height(cx) - icon_size) / 2.).floor();
    let label = div()
        .relative()
        .flex_none()
        .ml_auto()
        .w(px(width))
        .h_full()
        .bg(background)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, cx| {
                    let origin = point(bounds.origin.x + px(LEFT_PADDING), bounds.origin.y + px(icon_y));
                    paint_label_icon(origin, icon_size, &colors, background, window, cx);
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(!label.name.is_empty(), |label_div| {
            label_div.child(
                div()
                    .absolute()
                    .left(px(LEFT_PADDING + icon_width + ICON_TEXT_PADDING))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .text_size(size)
                    .whitespace_nowrap()
                    .text_color(foreground)
                    .child(label.name),
            )
        });
    div().absolute().left(px(graph_width)).right_0().top_0().h_full().flex().child(label).into_any_element()
}

/// `LabelIcon.getWidth`: a tag for the first color and 2 units (of 6.25 to the height) for each
/// more.
pub(crate) fn label_icon_width(size: f32, count: usize) -> f32 {
    let scale = size / 6.25;
    ((6.25 + 2. * (count.max(1) - 1) as f32) * scale).round()
}

/// `LabelIcon.paintTagsForNewUi`: the tags from the last color to the first, each one further
/// right, a background colored tag cutting the outline between two, the front one with a dot.
pub(crate) fn paint_label_icon(
    origin: gpui::Point<Pixels>,
    size: f32,
    colors: &[Hsla],
    background: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = size / 6.25;
    let count = colors.len();
    let width = label_icon_width(size, count);
    // Room for the strokes' caps past the icon's edges.
    let clip = Bounds::new(point(origin.x - px(2.), origin.y - px(2.)), gpui::size(px(width + 4.), px(size + 4.)));
    for i in 0..count {
        let color = colors[count - 1 - i];
        paint_tag(origin, scale * 2. * i as f32, i == count - 1, background, color, size, clip, window, cx);
        if i != count - 1 {
            let x0 = scale * 2. * i as f32 + 2. * scale - 2f32.sqrt();
            paint_tag(origin, x0, false, background, background, size, clip, window, cx);
        }
    }
}

/// `TagPainter.paintTag`: the tag outline of `expui/vcs/currentBranch.svg` scaled to `size`,
/// filled with the background and drawn in the tag's color with round caps and joins, and an
/// optional dot. `LabelIcon` paints with `STROKE_NORMALIZE` (`GraphicsUtil.setupAAPainting`).
#[allow(clippy::too_many_arguments)]
fn paint_tag(
    origin: gpui::Point<Pixels>,
    offset: f32,
    dot: bool,
    background: Hsla,
    color: Hsla,
    size: f32,
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    use jolt_ui::java2d::{Paint, Segment, Stroke, ellipse, paint_path};
    let s = size / 16.;
    let (ox, oy) = (f32::from(origin.x), f32::from(origin.y));
    let at = |x: f32, y: f32| (ox + x * s + offset, oy + y * s);
    let line = |x: f32, y: f32| {
        let (x, y) = at(x, y);
        Segment::Line(x, y)
    };
    let curve = |[x1, y1, x2, y2, x3, y3]: [f32; 6]| {
        let ((a, b), (c, d), (e, f)) = (at(x1, y1), at(x2, y2), at(x3, y3));
        Segment::Cubic([a, b, c, d, e, f])
    };
    let start = at(13.4495, 7.5001);
    let outline = [
        Segment::Move(start.0, start.1),
        line(7.01028, 13.9394),
        curve([6.81502, 14.1347, 6.49843, 14.1347, 6.30317, 13.9394]),
        line(2.06053, 9.69679),
        curve([1.86527, 9.50152, 1.86527, 9.18494, 2.06053, 8.98968]),
        line(8.49978, 2.55035),
        curve([8.61106, 2.43907, 8.76824, 2.38667, 8.92404, 2.40893]),
        line(12.6363, 2.93926),
        curve([12.8563, 2.97069, 13.0292, 3.14354, 13.0606, 3.36352]),
        line(13.5909, 7.07584),
        curve([13.6132, 7.23163, 13.5608, 7.38882, 13.4495, 7.5001]),
        Segment::Close,
    ];
    let paint =
        Paint { fill: Some(background), stroke: Some(Stroke::new(color, s).round()), normalize: jolt_ui::java2d::StrokeControl::Normalize };
    paint_path(&outline, paint, clip, window, cx);
    if dot {
        // `oval(offset, scale, 1, 10.5, 5.5)`.
        let (x, y) = at(10.5 - 1., 5.5 - 1.);
        let paint = Paint { fill: Some(color), stroke: None, normalize: jolt_ui::java2d::StrokeControl::Normalize };
        paint_path(&ellipse(x, y, 2. * s, 2. * s), paint, clip, window, cx);
    }
}
/// The tooltip's size (`VerticalFlowLayout.preferredLayoutSize` with gaps of `H_GAP` and
/// `V_GAP`, inside `IdeTooltip`'s component border).
pub(crate) fn refs_tooltip_size((lines, multiple): &(Vec<TooltipLine>, bool), window: &Window, cx: &App) -> (f32, f32) {
    let multiple = *multiple;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let height = metrics.height as f32;
    let icon_width = label_icon_width(height, if multiple { 2 } else { 1 });
    let widest = lines
        .iter()
        // Copyable labels (`setCopyable`) lay their text out in an editor pane, whose preferred
        // width holds the caret.
        .map(|(_, text)| {
            icon_width
                + TOOLTIP_ICON_TEXT_GAP
                + f32::from(jolt_ui::text_metrics::java_string_width(text, &font, size, window))
                + commit_details::CARET_WIDTH
        })
        .fold(0., f32::max);
    let (top, left, bottom, right) = TOOLTIP_BORDER;
    (widest + left + right + 2. * TOOLTIP_H_GAP, height * lines.len() as f32 + top + bottom)
}

/// The tooltip's content (`TooltipReferencesPanel`): a label a line, its tags on the
/// tooltip's background, in the reference font and the tooltip's foreground.
pub(crate) fn refs_tooltip(tooltip: (Vec<TooltipLine>, bool), window: &Window, cx: &App) -> AnyElement {
    let (width, total) = refs_tooltip_size(&tooltip, window, cx);
    let (lines, multiple) = tooltip;
    let theme = cx.theme();
    let size = theme.ui_font_size - px(1.);
    let metrics = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let height = metrics.height as f32;
    let icon_width = label_icon_width(height, if multiple { 2 } else { 1 });
    let background = theme.color_or("ToolTip.background", 0x3C3F41);
    let foreground = theme.color_or("ToolTip.foreground", 0xBFBFBF);
    let gray = theme.color_or("Button.disabledText", 0x6F737A);
    let (top, left, _, _) = TOOLTIP_BORDER;
    let mut panel = div().relative().w(px(width)).h(px(total)).text_size(size);
    let count = lines.len();
    for (index, (icon, text)) in lines.into_iter().enumerate() {
        let y = top + height * index as f32;
        let rest = icon.is_none() && index + 1 == count && text.starts_with("... ");
        if let Some((color, tags)) = icon {
            let colors = vec![color.color(theme); tags];
            panel = panel.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| paint_label_icon(bounds.origin, height, &colors, background, window, cx))
                    .absolute()
                    .left(px(left + TOOLTIP_H_GAP))
                    .top(px(y))
                    .w(px(icon_width))
                    .h(px(height)),
            );
        }
        panel = panel.child(
            div()
                .absolute()
                .left(px(left + TOOLTIP_H_GAP + icon_width + TOOLTIP_ICON_TEXT_GAP))
                .top(px(y))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(if rest { gray } else { foreground })
                .child(text),
        );
    }
    panel.into_any_element()
}
