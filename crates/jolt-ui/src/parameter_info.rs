// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ParameterInfoComponent.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ParameterInfoController.java
// - platform/lang-impl/src/com/intellij/codeInsight/hint/ParameterInfoControlPresentationUtil.kt
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (splitText)

//! Parameter info: a balloon in the frame with the ways to call something, the current parameter in bold.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, canvas, div, px,
};

use crate::balloon::{self, Position};
use crate::color_util::blend_colors_in_rgb;
use crate::editor_hint;
use crate::ide_tooltip::contains;
use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};
use crate::text_metrics::java_string_width;
use crate::theme::{ActiveTheme, Theme};
use crate::wrapped_text::{Line, Run, height, layout_spaced, text_at};

/// `OneElementComponent.LEFT_RIGHT_PADDING`, and its `lineGap` without and with compact mode.
const PADDING: f32 = 8.;
const LINE_GAP: (f32, f32) = (6., 3.);
/// `OneLineComponent`'s border, and its style sheet's `line-height`.
const LINE_BORDER: f32 = 2.;
const LINE_HEIGHT: f32 = 1.25;
/// The selected signature's shape: its `arc`, and its distance from the row's top and bottom.
const SELECTION_ARC: f32 = 8.;
const SELECTION_INSET: f32 = 3.;
/// `parameter.info.max.visible.rows`.
const MAX_VISIBLE_ROWS: i32 = 20;

/// One way to call something, and the current parameter's place in it, in bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub label: SharedString,
    pub current: Option<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterInfo {
    pub signatures: Vec<Signature>,
    /// The one the call matches, which is marked if there are several.
    pub highlighted: usize,
}

/// `UIUtil.splitText`: the text in lines narrower than `limit`, each but the last ending with `separator`, or cut where it
/// has none. `measure` gives a text's width.
fn split_text(text: &str, limit: f32, separator: char, measure: impl Fn(&str) -> f32) -> Vec<Range<usize>> {
    let limit = limit - measure("w");
    let mut lines = Vec::new();
    // Where the line starts, and where its last separator ends.
    let (mut start, mut complete) = (0, 0);
    for (index, character) in text.char_indices() {
        let end = index + character.len_utf8();
        if character == '\n' || character == separator {
            complete = end;
        }
        if character == '\n' || measure(&text[start..end]) >= limit {
            let cut = if complete > start { complete } else { end };
            lines.push(start..cut);
            (start, complete) = (cut, cut);
        }
    }
    if start < text.len() {
        lines.push(start..text.len());
    }
    lines
}

/// A signature's lines laid out, `limit` wide at most.
fn lines(signature: &Signature, limit: f32, theme: &Theme, window: &Window, cx: &App) -> Vec<Vec<Line>> {
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };
    let (size, foreground) = (theme.ui_font_size, crate::current_theme::editor::foreground(theme));
    let label = signature.label.as_ref();
    let measure = |text: &str| f32::from(java_string_width(text, &bold, size, window));
    let line = |line: Range<usize>| {
        // HTML drops the spaces that a line starts with.
        let start = line.end - label[line.clone()].trim_start().len();
        let line = start..line.end;
        let current = signature.current.clone().unwrap_or(0..0);
        let (from, to) = (current.start.clamp(line.start, line.end), current.end.clamp(line.start, line.end));
        let parts = [(line.start..from, &font), (from..to, &bold), (to..line.end, &font)];
        let runs = parts.into_iter().filter(|(range, _)| !range.is_empty());
        let runs: Vec<Run> = runs.map(|(range, font)| Run::new(label[range].to_owned(), font.clone(), foreground)).collect();
        layout_spaced(&runs, f32::INFINITY, size, false, Some(LINE_HEIGHT), window, cx)
    };
    split_text(label, limit, ',', measure).into_iter().map(line).collect()
}

fn width(lines: &[Vec<Line>]) -> f32 {
    let ends = lines.iter().flatten().filter_map(|line| line.pieces.last().map(|piece| piece.x + piece.width));
    ends.fold(0., f32::max).ceil()
}

impl ParameterInfo {
    /// The balloon in the frame, for the line whose top is at `line` in the window; `on_hide` runs on a press outside it.
    pub fn render(
        &self,
        line: (f32, f32),
        line_height: f32,
        position: Position,
        on_hide: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let theme = cx.theme();
        let background = crate::current_theme::editor::background(&theme);
        // `showHint` in the new UI: the editor's colors and insets of its own.
        let border = blend_colors_in_rgb(background, gpui::rgb(0x808080).into(), 0.1);
        let style = editor_hint::style(background, border, (6., 12., 6., 12.), line_height, cx);
        let viewport = window.viewport_size();
        let pane = (f32::from(viewport.width), f32::from(viewport.height));
        // `getWidthLimit`.
        let limit = ((pane.0 as i32 * 4) / 5 - 40).max(100) as f32;
        let laid_out: Vec<Vec<Vec<Line>>> = self.signatures.iter().map(|signature| lines(signature, limit, &theme, window, cx)).collect();
        let row_width = laid_out.iter().map(|lines| width(lines)).fold(0., f32::max) + 2. * PADDING;
        let gap = if theme.is_compact() { LINE_GAP.1 } else { LINE_GAP.0 };

        let selection = {
            // `getSelectedOverloadBackgroundBlendBase` and `selectedSignatureAlpha`.
            let is_dark = theme.is_dark();
            let base = theme.color_or("ParameterInfo.matchedOverloadBackgroundBase", if is_dark { 0x629655 } else { 0x00FF00 });
            let opacity = theme.int("ParameterInfo.matchedOverloadBackgroundOpacity", if is_dark { 5 } else { 15 });
            blend_colors_in_rgb(background, base, (opacity as f64 / 100.).clamp(0., 1.))
        };
        let separator = theme.color_or("ToolTip.separatorColor", if theme.is_dark() { 0x545658 } else { 0xD1D1D1 });
        let count = laid_out.len();
        let mut total = 0.;
        let mut rows = div().w(px(row_width)).flex().flex_col();
        for (index, lines) in laid_out.into_iter().enumerate() {
            let mut row = div().relative().flex_none();
            let mut y = gap;
            let mut texts = Vec::new();
            for line in &lines {
                y += LINE_BORDER;
                for part in line {
                    for piece in &part.pieces {
                        let baseline = (y + part.top + part.ascent) as i32;
                        let (text, font) = (piece.text.clone(), piece.font.clone());
                        texts.push(text_at(text, font, piece.color, theme.ui_font_size, PADDING + piece.x, baseline, cx));
                    }
                }
                y += height(line) + LINE_BORDER;
            }
            y += gap;
            if count > 1 && index == self.highlighted {
                row = row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(SELECTION_INSET))
                        .w(px(row_width))
                        .h(px(y - 2. * SELECTION_INSET))
                        .rounded(px(SELECTION_ARC / 2.))
                        .bg(selection),
                );
            }
            if index + 1 < count {
                // `drawLine`, whose ends stick out by half its width.
                let line = canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let (left, y) = (f32::from(bounds.left()) + 1., f32::from(bounds.top()) + 1.);
                        let path = [Segment::Move(left, y), Segment::Line(f32::from(bounds.right()) - 1., y)];
                        let paint = Paint { fill: None, stroke: Some(Stroke::new(separator, 1.)), normalize: StrokeControl::Normalize };
                        java2d::paint_path(&path, paint, bounds, window, cx);
                    },
                );
                row = row.child(line.absolute().left(px(PADDING - 1.)).top(px(y - 2.)).w(px(row_width - 2. * PADDING + 2.)).h(px(3.)));
            }
            total += y;
            rows = rows.child(row.w(px(row_width)).h(px(y)).children(texts));
        }
        // `getPreferredSize`: so many lines at most, the others by scrolling.
        let bold = crate::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::BOLD, cx);
        let shown = total.min((bold.height * MAX_VISIBLE_ROWS) as f32);
        let placement = editor_hint::place(&style, (row_width, shown), line, line_height, position, pane);
        let bounds = placement.component_bounds(&style);
        let on_hide = Rc::new(on_hide);
        let watch = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                // `setExplicitClose`: a press outside hides it, the mouse moving doesn't.
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase.capture() && !contains(bounds, (event.position.x.into(), event.position.y.into())) {
                        on_hide(window, cx);
                    }
                });
            },
        );
        let content = div()
            .relative()
            .child(div().id("parameter-info").w(px(row_width)).h(px(shown)).overflow_y_scroll().child(rows))
            .child(watch.absolute().size(px(0.)))
            .into_any_element();
        balloon::render(&style, &placement, 1., content, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::split_text;

    #[test]
    fn long_signatures_are_split_after_commas() {
        let split = |text: &str, limit: usize| -> Vec<String> {
            let measure = |text: &str| text.chars().count() as f32;
            split_text(text, limit as f32, ',', measure).into_iter().map(|line| text[line].to_owned()).collect()
        };
        assert_eq!(split("f(a, b)", 20), ["f(a, b)"]);
        assert_eq!(split("f(first, second, third)", 14), ["f(first,", " second,", " third)"]);
        // Without a comma it is cut where it ends up too wide.
        assert_eq!(split("abcdefgh", 5), ["abcd", "efgh"]);
        assert_eq!(split("a\nb", 20), ["a\n", "b"]);
        assert!(split("", 20).is_empty());
    }
}
