// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelPainter.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/LabelIcon.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TagPainter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/render/TooltipReferencesPanel.java

//! The labels of a commit's branches and tags in its row, and the tooltip that lists them.

use gpui::{
    AnyElement, App, Bounds, FontWeight, Hsla, IntoElement, ParentElement as _, Pixels, Styled as _, Window, canvas, div, point, px,
};
use jolt_git::RefKind;
use jolt_ui::ide_tooltip::TipText;
use jolt_ui::strings::shorten_text_with_ellipsis;
use jolt_ui::{ActiveTheme as _, FontMetrics};
use jolt_vcs_log::LabelKey;

use crate::commit_details;
use crate::log_refs::RefGroup;
use crate::main_menu::log_message;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefColor {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

impl RefColor {
    pub(crate) fn of_label(label: &LabelKey) -> Self {
        if label.head { Self::Head } else { Self::of(label.kind) }
    }

    pub(crate) fn of(kind: RefKind) -> Self {
        match kind {
            RefKind::LocalBranch => Self::LocalBranch,
            RefKind::RemoteBranch => Self::RemoteBranch,
            RefKind::Tag => Self::Tag,
        }
    }

    /// The colors of the icon for references of these types: one a type, two for a type with several.
    pub(crate) fn shown_for(types: &[Self]) -> Vec<Self> {
        let mut colors = Vec::new();
        for color in types {
            if !colors.contains(color) {
                let several = types.iter().filter(|other| *other == color).count() > 1;
                colors.extend(std::iter::repeat_n(*color, if several { 2 } else { 1 }));
            }
        }
        colors
    }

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

/// `LabelPainter`'s paddings: before the first label and after the last, between two, and between an icon and its text.
const LEFT_PADDING: f32 = 4.;
pub(crate) const RIGHT_PADDING: f32 = 4.;
const COMPACT_MIDDLE_PADDING: f32 = 6.;
const MIDDLE_PADDING: f32 = 12.;
const ICON_TEXT_PADDING: f32 = 1.;
const ICON_ADDITIONAL_PADDING: f32 = 3.;

/// `AllIcons.General.Warning`.
const WARNING_ICON: (&str, f32) = ("expui/status/warning.svg", 16.);

/// `LabelPainter.Presentation`.
#[derive(Clone, Debug, PartialEq)]
struct Label {
    text: String,
    icon: LabelIcon,
    /// The icon's width, and that of the text with what is before it.
    icon_width: f32,
    text_width: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum LabelIcon {
    Tags(Vec<RefColor>),
    /// Before "Detached HEAD".
    Warning,
}

impl Label {
    fn width(&self) -> f32 {
        self.icon_width + self.text_width + self.icon_padding()
    }

    /// The room after its icon that only the warning has.
    fn icon_padding(&self) -> f32 {
        if self.icon == LabelIcon::Warning { ICON_ADDITIONAL_PADDING } else { 0. }
    }
}

/// The font of the labels (`LabelPainter.getReferenceFont`, the labels' font a point smaller), and what measures its texts.
struct ReferenceFont<'a> {
    font: gpui::Font,
    size: Pixels,
    height: f32,
    window: &'a Window,
}

impl<'a> ReferenceFont<'a> {
    fn metrics(cx: &App) -> (FontMetrics, Pixels) {
        let theme = cx.theme();
        let size = theme.ui_font_size - px(1.);
        (FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx), size)
    }

    fn new(window: &'a Window, cx: &App) -> Self {
        let (metrics, size) = Self::metrics(cx);
        Self { font: jolt_ui::fonts::ui_font(&cx.theme().ui_font_family), size, height: metrics.height as f32, window }
    }

    fn width(&self, text: &str) -> f32 {
        f32::from(jolt_ui::text_metrics::java_string_width(text, &self.font, self.size, self.window))
    }

    fn label(&self, text: String, icon: LabelIcon) -> Label {
        let icon_width = match &icon {
            LabelIcon::Tags(colors) => label_icon_width(self.height, colors.len()),
            LabelIcon::Warning => WARNING_ICON.1,
        };
        let text_width = self.text_width(&text);
        Label { text, icon, icon_width, text_width }
    }

    /// `getTextWidth`: with the padding before the text.
    fn text_width(&self, text: &str) -> f32 {
        let width = self.width(text);
        if width > 0. { ICON_TEXT_PADDING + width } else { 0. }
    }

    /// `shortenRefName`: a long name that doesn't fit loses its first folder, then its end as far as needed, but not more than
    /// that `MAX_LENGTH` characters stay.
    fn shorten(&self, name: &str, available: f32) -> String {
        const MAX_LENGTH: usize = 22;
        const TWO_DOTS: &str = "..";
        let length = |text: &str| text.encode_utf16().count();
        if self.width(name) <= available || length(name) <= MAX_LENGTH {
            return name.to_owned();
        }
        let name = match name.find('/') {
            Some(at) if length(&name[..at]) > TWO_DOTS.len() => format!("{TWO_DOTS}{}", &name[at..]),
            _ => name.to_owned(),
        };
        // `VcsLogUiUtil.shortenTextToFit`.
        if available > 0. {
            if self.width(&name) <= available {
                return name;
            }
            let lengths = (MAX_LENGTH + 1..=length(&name)).rev();
            let fitting = lengths.map(|length| shorten_text_with_ellipsis(&name, length, 0)).find(|text| self.width(text) <= available);
            if let Some(text) = fitting {
                return text;
            }
        }
        shorten_text_with_ellipsis(&name, MAX_LENGTH, 0)
    }
}

/// The labels of a commit's references in its row (`LabelPainter`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Labels {
    labels: Vec<Label>,
    compact: bool,
    width: f32,
}

impl Labels {
    /// Those of the groups in the room `available` (`calculatePresentation`).
    pub(crate) fn new(groups: &[RefGroup], available: f32, compact: bool, window: &Window, cx: &App) -> Self {
        if groups.is_empty() {
            return Self::default();
        }
        let font = ReferenceFont::new(window, cx);
        let middle = if compact { COMPACT_MIDDLE_PADDING } else { MIDDLE_PADDING };
        let mut labels = Vec::new();
        let mut room = available - LEFT_PADDING - RIGHT_PADDING;
        // `processDetachedHead`.
        if groups[0].detached_head {
            let label = font.label(log_message("vcs.log.references.detached.head", &[], cx).into(), LabelIcon::Warning);
            room -= label.width() + middle;
            labels.push(label);
        }
        labels.extend(Self::of_references(&groups[labels.len()..], room, compact, middle, &font));
        let width = labels.iter().map(Label::width).sum::<f32>() + middle * (labels.len() - 1) as f32;
        let width = if width > 0. { width + LEFT_PADDING + RIGHT_PADDING } else { 0. };
        Self { labels, compact, width }
    }

    /// `processReferenceLabels`: a label a group; when the next one doesn't fit beside the others, one without a name for all
    /// that are left.
    fn of_references(groups: &[RefGroup], room: f32, compact: bool, middle: f32, font: &ReferenceFont) -> Vec<Label> {
        let colors_from = |index: usize| {
            let colors: Vec<RefColor> = groups[index..].iter().flat_map(RefGroup::colors).collect();
            RefColor::shown_for(&colors)
        };
        let mut labels: Vec<Label> = Vec::new();
        let mut taken = 0.;
        for (index, group) in groups.iter().enumerate() {
            let is_last = index + 1 == groups.len();
            let for_the_rest = if compact || is_last { 0. } else { label_icon_width(font.height, colors_from(index + 1).len()) };
            let colors = group.colors();
            let with_icon = taken + label_icon_width(font.height, colors.len()) + if is_last { 0. } else { middle };
            let text = font.shorten(&group.name, room - with_icon - for_the_rest);
            let with_text = with_icon + font.text_width(&text);
            // In the compact view the references are in one label already.
            if !compact && room - with_text - for_the_rest < 0. {
                let text = if labels.is_empty() { text } else { String::new() };
                labels.push(font.label(text, LabelIcon::Tags(colors_from(index))));
                break;
            }
            labels.push(font.label(text, LabelIcon::Tags(colors)));
            taken = with_text;
        }
        labels
    }

    /// `getSize`'s width: none without labels.
    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    /// Whether `x`, from their left end, is on "Detached HEAD" (`myWarningRange`).
    pub(crate) fn is_on_warning(&self, x: f32) -> bool {
        let warning = self.labels.first().filter(|label| label.icon == LabelIcon::Warning);
        warning.is_some_and(|label| (LEFT_PADDING..LEFT_PADDING + label.width()).contains(&x))
    }

    /// The labels at `x` in the cell (`LabelPainter.paint`), on the row's background, so that they cover a text's end.
    pub(crate) fn render(&self, x: f32, background: Hsla, cx: &App) -> Option<AnyElement> {
        if self.labels.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (metrics, size) = ReferenceFont::metrics(cx);
        let row = super::cells::row_height(cx);
        let baseline = metrics.colored_component_baseline(row as i32);
        let foreground = theme.color_or("VersionControl.Log.Commit.Reference.foreground", 0x909090);
        let warning = theme.color_chain(&["Label.warningForeground"], if theme.is_dark() { 0xBA9752 } else { 0xA46704 });
        let middle = if self.compact { COMPACT_MIDDLE_PADDING } else { MIDDLE_PADDING };
        let icon_size = metrics.height as f32;
        let mut content = div().absolute().left(px(x)).top_0().w(px(self.width)).h_full().bg(background);
        let mut x = LEFT_PADDING;
        for label in &self.labels {
            let height = if label.icon == LabelIcon::Warning { WARNING_ICON.1 } else { icon_size };
            let place = div().absolute().left(px(x)).top(px(((row - height) / 2.).floor())).w(px(label.icon_width)).h(px(height));
            content = content.child(match &label.icon {
                LabelIcon::Warning => place.child(jolt_ui::icon(WARNING_ICON.0)),
                LabelIcon::Tags(colors) => {
                    let colors: Vec<Hsla> = colors.iter().map(|color| color.color(theme)).collect();
                    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
                        paint_label_icon(bounds.origin, icon_size, &colors, background, window, cx)
                    };
                    place.child(canvas(|_, _, _| {}, paint).size_full())
                }
            });
            x += label.icon_width + ICON_TEXT_PADDING + label.icon_padding();
            if !label.text.is_empty() {
                let text = div()
                    .absolute()
                    .left(px(x))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .text_size(size)
                    .whitespace_nowrap()
                    .text_color(if label.icon == LabelIcon::Warning { warning } else { foreground })
                    .child(label.text.clone());
                content = content.child(text);
                x += label.text_width - ICON_TEXT_PADDING;
            }
            x += middle;
        }
        Some(content.into_any_element())
    }
}

/// What the tooltip over "Detached HEAD" says (`LabelPainter.createTooltip`).
pub(crate) fn detached_head_tooltip(window: &Window, cx: &App) -> TipText {
    const WIDTH: f32 = 250.;
    TipText::with_width(&log_message("vcs.log.references.detached.head.tooltip", &[], cx), WIDTH, window, cx)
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
                .top(px(y) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(if rest { gray } else { foreground })
                .child(text),
        );
    }
    panel.into_any_element()
}
