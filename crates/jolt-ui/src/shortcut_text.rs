// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ShortcutTextUi.kt
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/NewKeymapsRenderer.kt

//! An action's shortcuts as the keymap settings draw them (`ShortcutTextList`): each key in a box
//! of its own, "or" between shortcuts, and "or 2 more" for those there is no room for; and a tree
//! row with them at its right end (`NewKeymapsRenderer`).

use gpui::{App, Bounds, FontWeight, Hsla, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window, canvas, div, px};

use crate::colored_text::ColoredCell;
use crate::popup_menu::ActionTexts;
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics};

/// `height`, `round`, `fixedWidth`, `textGap`, `betweenGapElement` and `textSeparatorGap`.
const HEIGHT: i32 = 18;
const ROUND: f32 = 8.;
const FIXED_WIDTH: f32 = 20.;
const TEXT_GAP: f32 = 4.;
const BETWEEN_GAP: f32 = 3.;
const SEPARATOR_GAP: f32 = 8.;
/// `ActionsTree.SHORTCUTS_RIGHT_GAP`, `TEXT_SHORTCUTS_GAP` and `PREFERRED_TEXT_WIDTH_RATIO`.
const SHORTCUTS_RIGHT_GAP: f32 = 19.;
const TEXT_SHORTCUTS_GAP: f32 = 6.;
const PREFERRED_TEXT_WIDTH_RATIO: f32 = 0.3;

/// A shortcut's keys, one to a box (`getShortcutTexts`).
pub type ShortcutKeys = Vec<SharedString>;

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Gap(f32),
    Key(f32, SharedString),
    Text(f32, SharedString),
}

impl Part {
    fn width(&self) -> f32 {
        match self {
            Part::Gap(width) | Part::Key(width, _) | Part::Text(width, _) => *width,
        }
    }
}

fn width_of(parts: &[Part]) -> f32 {
    parts.iter().map(Part::width).sum()
}

/// `JBFont.medium`, and in bold.
fn font(bold: bool, cx: &App) -> (gpui::Font, Pixels) {
    let theme = cx.theme();
    let weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    (gpui::Font { weight, ..crate::fonts::ui_font(&theme.ui_font_family) }, theme.ui_font_size - px(1.))
}

/// `fillElements`: the shortcuts' parts that fit in `max_width`, and the text for the rest that
/// `more` (its width too) gives for their count, then `tiny` alone.
fn fit(mut blocks: Vec<Vec<Part>>, max_width: Option<f32>, more: impl Fn(usize) -> Part, tiny: Part) -> Vec<Part> {
    let width = |blocks: &[Vec<Part>]| blocks.iter().map(|block| width_of(block)).sum::<f32>();
    let Some(max_width) = max_width.filter(|max| width(&blocks) > *max) else { return blocks.concat() };
    blocks.pop();
    let mut count = 1;
    while !blocks.is_empty() {
        let text = more(count);
        if width(&blocks) + SEPARATOR_GAP + text.width() <= max_width {
            return [blocks.concat(), vec![Part::Gap(SEPARATOR_GAP), text]].concat();
        }
        blocks.pop();
        count += 1;
    }
    if tiny.width() <= max_width { vec![tiny] } else { Vec::new() }
}

fn parts(shortcuts: &[ShortcutKeys], max_width: Option<f32>, window: &Window, cx: &App) -> Vec<Part> {
    let text_width = |text: &str, bold: bool| {
        let (font, size) = font(bold, cx);
        f32::from(java_string_width(text, &font, size, window))
    };
    let message = |key: &str, args: &[&str]| ActionTexts::message("messages.KeyMapBundle", key, args, cx).unwrap_or_default();
    let mut blocks = Vec::new();
    for keys in shortcuts {
        let mut block = Vec::new();
        if !blocks.is_empty() {
            let or = message("or.separator", &[]);
            block.push(Part::Text(text_width(&or, false) + 2. * SEPARATOR_GAP, or));
        }
        for (index, key) in keys.iter().enumerate() {
            if index > 0 {
                block.push(Part::Gap(BETWEEN_GAP));
            }
            let single = key.encode_utf16().count() == 1;
            block.push(Part::Key(if single { FIXED_WIDTH } else { text_width(key, true) + 2. * TEXT_GAP }, key.clone()));
        }
        blocks.push(block);
    }
    let text = |text: SharedString| Part::Text(text_width(&text, false), text);
    fit(blocks, max_width, |count| text(message("shortcuts.or.more", &[&count.to_string()])), text(message("shortcuts.tiny.info", &[])))
}

/// The parts in a line `height` tall, from its left (`draw`).
fn render_parts(parts: Vec<Part>, height: f32, window: &Window, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let y = (height as i32 - HEIGHT) / 2;
    let foreground = theme.color_or("Shortcut.foreground", if theme.is_dark() { 0xDFE1E5 } else { 0x000000 });
    let background = theme.color_chain(&["Shortcut.background", "Panel.background"], 0xCDCDCD);
    let border = theme.color_opt("Shortcut.borderColor");
    let label = theme.color_or("Label.foreground", 0xD1D3D9);
    let mut row = div().relative().h_full().w(px(width_of(&parts)));
    let mut x = 0.;
    for part in parts {
        let width = part.width();
        let (text, bold, color) = match part {
            Part::Gap(_) => {
                x += width;
                continue;
            }
            Part::Key(_, text) => {
                row = row.child(key_box(x, y as f32, width, background, border));
                (text, true, foreground)
            }
            Part::Text(_, text) => (text, false, label),
        };
        // `UIUtil.drawCenteredString`.
        let (font, size) = font(bold, cx);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, font.weight, cx);
        let text_width = f32::from(java_string_width(&text, &font, size, window)) - 1.;
        let left = x + ((width - text_width) / 2.).trunc().max(0.);
        let baseline = y + HEIGHT / 2 + metrics.ascent * 2 / 5;
        row = row.child(
            div()
                .absolute()
                .left(px(left))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(font)
                .text_size(size)
                .text_color(color)
                .child(text),
        );
        x += width;
    }
    row
}

/// `fillRoundRect` and `drawRoundRect` (`setupAAPainting` normalizes its stroke), whose line
/// reaches a pixel past the box at the right and the bottom.
fn key_box(x: f32, y: f32, width: f32, background: Hsla, border: Option<Hsla>) -> impl IntoElement {
    use crate::java2d::{Paint, Stroke, StrokeControl, paint_path, round_rectangle};
    let height = HEIGHT as f32;
    // The canvas a pixel larger all round, for the line.
    div().absolute().left(px(x - 1.)).top(px(y - 1.)).w(px(width + 3.)).h(px(height + 3.)).child(
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, cx| {
                let shape = round_rectangle(f32::from(bounds.origin.x) + 1., f32::from(bounds.origin.y) + 1., width, height, ROUND, ROUND);
                let paint = Paint {
                    fill: Some(background),
                    stroke: border.map(|color| Stroke::new(color, 1.)),
                    normalize: StrokeControl::Normalize,
                };
                paint_path(&shape, paint, bounds, window, cx);
            },
        )
        .size_full(),
    )
}

/// `NewKeymapsRenderer`: a tree's cell with an action's shortcuts at its right end, as wide as it
/// is given.
#[derive(IntoElement, Clone)]
pub struct ShortcutsCell {
    cell: ColoredCell,
    shortcuts: Vec<ShortcutKeys>,
    height: f32,
}

impl ShortcutsCell {
    pub fn new(cell: ColoredCell, shortcuts: Vec<ShortcutKeys>, height: f32) -> Self {
        Self { cell, shortcuts, height }
    }

    /// `getPreferredSize`.
    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        let text = self.cell.preferred_width(window, cx);
        if self.shortcuts.is_empty() {
            return text;
        }
        text + width_of(&parts(&self.shortcuts, None, window, cx)) + TEXT_SHORTCUTS_GAP + SHORTCUTS_RIGHT_GAP
    }
}

/// `doPaint`'s squeezing: the most room the shortcuts get, or all they take.
fn max_shortcuts_width(available: f32, text: f32, shortcuts: f32) -> Option<f32> {
    if text + shortcuts <= available {
        None
    } else if text <= available * PREFERRED_TEXT_WIDTH_RATIO {
        Some(available - text)
    } else {
        Some((available * (1. - PREFERRED_TEXT_WIDTH_RATIO)).trunc())
    }
}

impl RenderOnce for ShortcutsCell {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self { cell, shortcuts, height } = self;
        if shortcuts.is_empty() {
            return div().size_full().overflow_hidden().child(cell);
        }
        div().size_full().child(crate::size_aware(move |size, window, cx| {
            let width = f32::from(size.width);
            let available = width - TEXT_SHORTCUTS_GAP - SHORTCUTS_RIGHT_GAP;
            let all = width_of(&parts(&shortcuts, None, window, cx));
            let max = max_shortcuts_width(available, cell.preferred_width(window, cx), all);
            let parts = parts(&shortcuts, max, window, cx);
            let shown = width_of(&parts);
            // `clipRect` when squeezed; the text ends before the shortcuts otherwise.
            div()
                .relative()
                .size_full()
                .child(div().absolute().top_0().left_0().h_full().w(px((available - shown).max(0.))).overflow_hidden().child(cell))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .h_full()
                        .left(px(width - SHORTCUTS_RIGHT_GAP - shown))
                        .child(render_parts(parts, height, window, cx)),
                )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(width: f32) -> Vec<Part> {
        vec![Part::Key(width, "K".into())]
    }

    fn fitted(count: usize, max: f32) -> Vec<Part> {
        let more = |count: usize| Part::Text(30., format!("or {count} more").into());
        fit(vec![key(20.); count], Some(max), more, Part::Text(10., "…".into()))
    }

    #[test]
    fn drops_shortcuts_from_the_end() {
        assert_eq!(fitted(3, 60.), vec![key(20.); 3].concat());
        // 20 + 8 + 30: one shortcut and the count of the others.
        assert_eq!(fitted(3, 59.), [key(20.), vec![Part::Gap(8.), Part::Text(30., "or 2 more".into())]].concat());
        assert_eq!(fitted(3, 57.), [Part::Text(10., "…".into())]);
        assert!(fitted(3, 9.).is_empty());
    }

    #[test]
    fn squeezes_shortcuts_before_a_short_text() {
        assert_eq!(max_shortcuts_width(100., 40., 60.), None);
        assert_eq!(max_shortcuts_width(100., 30., 80.), Some(70.));
        assert_eq!(max_shortcuts_width(100., 60., 80.), Some(70.));
        assert_eq!(max_shortcuts_width(100., 20., 90.), Some(80.));
    }
}
