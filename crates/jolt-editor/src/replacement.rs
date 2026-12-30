// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/usageView-impl/src/com/intellij/usages/impl/UsagePreviewPanel.kt
// (createPreviewBalloon, createPreviewHtml, TextView).

//! The balloon that shows at a match what it is replaced by.

use gpui::{AnyElement, App, Bounds, IntoElement, ParentElement, Pixels, SharedString, Styled, Window, div, px};
use jolt_ui::ActiveTheme;
use jolt_ui::FontMetrics;
use jolt_ui::balloon::{self, BalloonStyle, Position};

/// FindBundle `find.replace.invalid.replacement.string.title`.
pub const ERROR_TITLE: &str = "Replace Error";

/// `Messages.showErrorDialog` with a malformed replacement's message.
pub fn show_error(title: &'static str, message: String, window: &mut Window, cx: &mut App) {
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: title.into(),
        message: message.into(),
        options: vec!["OK".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Error,
        do_not_ask: None,
        help: None,
    };
    jolt_ui::alert_dialog::AlertDialog::show(options, window, |_, _| {}, cx);
}

/// A replacement shown at its match (`UsagePreviewPanel.showBalloon`, `LivePreview.showBalloon`).
#[derive(Clone, Debug, PartialEq)]
pub struct ReplacementPreview {
    /// The match, in characters.
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// The side of the match it shows on, when there is room.
    pub position: Position,
    /// How far inside its window the balloon's layered pane is: a window's own border.
    pub pane_inset: f32,
}

/// `createPreviewHtml`: the longest replacement shown.
const PREVIEW_LENGTH: usize = 500;
/// `FlowLayout`'s gaps around `TextView`'s label.
const FLOW_GAP: f32 = 5.;
/// `LafCssProvider`: `pre { margin: 5px 0 }`. Swing's CSS takes a `px` as 1.3 pixels, and a
/// paragraph's insets are whole numbers.
const PRE_MARGIN: i32 = (5. * 1.3) as i32;

/// The balloon for a replacement, its tip at `target` in the window.
pub(crate) fn render(preview: &ReplacementPreview, target: (f32, f32), window: &mut Window, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    // `IdeTooltipManager.GRAPHITE_COLOR`, and `TextView`'s label color.
    let graphite = gpui::rgba(0x646464E6).into();
    let foreground: gpui::Hsla = gpui::rgb(if theme.is_dark() { 0xC8C8C8 } else { 0xF0F0F0 }).into();
    let style = BalloonStyle {
        fill: graphite,
        border: graphite,
        arc: theme.int("ToolTip.arc", 4) as f32,
        callout_shift: 0.,
        ..BalloonStyle::tooltip(theme)
    };
    let size = theme.ui_font_size;
    let (lines, family, margin): (Vec<String>, SharedString, i32) = if preview.text.is_empty() {
        // FindBundle `live.preview.empty.string`.
        (vec!["<empty string>".into()], theme.ui_font_family.clone(), 0)
    } else {
        let text = jolt_ui::strings::shorten_text_with_ellipsis(&preview.text, PREVIEW_LENGTH, 0).replace('\t', "    ");
        (text.split('\n').map(str::to_owned).collect(), theme.editor_font_family.clone(), PRE_MARGIN)
    };
    let font = if margin == 0 {
        jolt_ui::fonts::ui_font(&family)
    } else {
        // Swing's HTML views have no ligatures.
        gpui::Font { features: gpui::FontFeatures::disable_ligatures(), ..gpui::font(family.clone()) }
    };
    let metrics = FontMetrics::new(&family, size, gpui::FontWeight::NORMAL, cx);
    let width = lines.iter().map(|line| f32::from(jolt_ui::text_metrics::java_string_width(line, &font, size, window)));
    let width = width.fold(0., f32::max).round();
    let height = (2 * margin + metrics.height * lines.len() as i32) as f32;
    let rows = lines.into_iter().enumerate().map(|(row, line)| {
        div()
            .absolute()
            .left(px(FLOW_GAP))
            .top(px(FLOW_GAP) + metrics.top_for_baseline(margin + metrics.height * row as i32 + metrics.ascent))
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .child(line)
    });
    let content = (width + 2. * FLOW_GAP, height + 2. * FLOW_GAP);
    let content_element =
        div().relative().w(px(content.0)).h(px(content.1)).font(font).text_size(size).text_color(foreground).children(rows);
    let viewport = window.viewport_size();
    let inset = preview.pane_inset;
    let pane = (f32::from(viewport.width) - 2. * inset, f32::from(viewport.height) - 2. * inset);
    let mut placement = balloon::place(&style, content, (target.0 - inset, target.1 - inset), preview.position, pane);
    placement.x += inset;
    placement.y += inset;
    placement.target = (placement.target.0 + inset, placement.target.1 + inset);
    balloon::render(&style, &placement, 1., content_element.into_any_element(), window, cx)
}

/// `UsagePreviewPanel.insideVisibleArea` (and `SearchResults`'s): whether a match starting at
/// `point` in the text shows in the view of `size` scrolled to `scroll`, or within a line of it.
pub(crate) fn inside_visible_area(point: (f32, f32), scroll: gpui::Point<Pixels>, size: gpui::Size<Pixels>, line_height: Pixels) -> bool {
    let area = Bounds::new(gpui::point(scroll.x, scroll.y - line_height), gpui::size(size.width, size.height + line_height * 2.));
    area.contains(&gpui::point(px(point.0), px(point.1)))
}
