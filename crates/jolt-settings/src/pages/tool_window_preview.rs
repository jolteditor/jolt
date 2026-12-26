// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/ToolWindowLayoutPreviewPanel.kt.

//! A small mockup of the main window on the Appearance page, showing how the tool window layout
//! options place the tool windows, their bars and the editor.

use gpui::{App, Bounds, Corners, Hsla, IntoElement, Pixels, Styled, Window, canvas, fill, point, px, size};
use jolt_ui::ActiveTheme as _;

/// The preview's size.
pub const WIDTH: f32 = 270.;
pub const HEIGHT: f32 = 170.;

/// The layout options the preview shows.
#[derive(Clone, Copy)]
pub struct Layout {
    pub wide_screen: bool,
    pub left_split: bool,
    pub right_split: bool,
    pub bars: bool,
    pub names: bool,
}

/// The mockup's colors (`JBColor` pairs, light and dark).
struct Colors {
    frame_border: Hsla,
    title_top: Hsla,
    title_bottom: Hsla,
    background: Hsla,
    tool_window: Hsla,
    editor: Hsla,
    bar: Hsla,
    button: Hsla,
    name_line: Hsla,
}

impl Colors {
    fn new(dark: bool) -> Self {
        let pick = |light: u32, dark_color: u32| rgb(if dark { dark_color } else { light });
        Self {
            frame_border: pick(0xB6B6B6, 0x1B1B1B),
            title_top: pick(0xE3E3E3, 0x4B4257),
            title_bottom: pick(0xCFCFCF, 0x2E2933),
            background: pick(0xC8C8C8, 0x1F1F1F),
            tool_window: pick(0xEDEDED, 0x2D2D2D),
            editor: pick(0xFFFFFF, 0x191919),
            bar: pick(0xD8D8D8, 0x252525),
            button: pick(0x9C9C9C, 0x6E6E6E),
            name_line: pick(0xB8B8B8, 0x4D4D4D),
        }
    }
}

fn rgb(value: u32) -> Hsla {
    gpui::rgb(value).into()
}

/// The preview, 270 by 170 pixels.
pub fn preview(layout: Layout, cx: &App) -> impl IntoElement {
    let colors = Colors::new(cx.theme().is_dark());
    canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, layout, &colors, window)).w(px(WIDTH)).h(px(HEIGHT))
}

fn rect(origin: Bounds<Pixels>, x: i32, y: i32, w: i32, h: i32) -> Bounds<Pixels> {
    Bounds { origin: origin.origin + point(px(x as f32), px(y as f32)), size: size(px(w.max(0) as f32), px(h.max(0) as f32)) }
}

/// `fillRect`.
fn fill_rect(window: &mut Window, origin: Bounds<Pixels>, (x, y, w, h): (i32, i32, i32, i32), color: Hsla) {
    window.paint_quad(fill(rect(origin, x, y, w, h), color));
}

/// `fillRoundRect` with arcs of `arc` (radii of half that).
fn fill_round_rect(window: &mut Window, origin: Bounds<Pixels>, (x, y, w, h): (i32, i32, i32, i32), arc: f32, color: Hsla) {
    window.paint_quad(fill(rect(origin, x, y, w, h), color).corner_radii(px(arc / 2.)));
}

fn paint(bounds: Bounds<Pixels>, layout: Layout, colors: &Colors, window: &mut Window) {
    let (w, h) = (WIDTH as i32, HEIGHT as i32);
    let arc = 8.;
    fill_round_rect(window, bounds, (0, 0, w, h), arc, colors.background);

    // The title bar: a gradient from its top left to its bottom right corner, rounded at the
    // top, and the window buttons.
    let title_h = 11;
    let title = rect(bounds, 0, 0, w, title_h);
    let size = (w as f32, title_h as f32);
    let gradient = jolt_ui::java2d::gradient_paint(size, (0., 0.), colors.title_top, size, colors.title_bottom);
    window.paint_quad(fill(title, gradient).corner_radii(Corners {
        top_left: px(arc / 2.),
        top_right: px(arc / 2.),
        bottom_right: px(0.),
        bottom_left: px(0.),
    }));
    let dot = 3;
    let dot_y = (title_h - dot) / 2;
    let mut dot_x = 5;
    for color in [0xFF5F57, 0xFEBC2E, 0x28C840] {
        fill_round_rect(window, bounds, (dot_x, dot_y, dot, dot), dot as f32, rgb(color));
        dot_x += dot + 2;
    }

    // `drawRoundRect(0, 0, w - 1, h - 1)`: a one pixel outline.
    window.paint_quad(gpui::outline(rect(bounds, 0, 0, w, h), colors.frame_border, gpui::BorderStyle::Solid).corner_radii(px(arc / 2.)));

    let (pad_x, pad_y) = (3, 2);
    let content_x = pad_x;
    let content_y = title_h + pad_y;
    let content_w = w - 2 * pad_x;
    let content_h = h - content_y - pad_y;
    let gap = 1;

    let bar_width = if layout.bars { 8 } else { 0 };
    let bar_gap = if layout.bars { gap } else { 0 };
    if layout.bars {
        paint_bar(window, bounds, layout, colors, (content_x, content_y, bar_width, content_h));
        paint_bar(window, bounds, layout, colors, (content_x + content_w - bar_width, content_y, bar_width, content_h));
    }

    let main_x = content_x + bar_width + bar_gap;
    let main_w = content_w - 2 * (bar_width + bar_gap);
    let main_y = content_y;
    let main_h = content_h;

    let side_w = ((main_w as f64 * 0.22) as i32).max(14);
    let bottom_h = ((main_h as f64 * 0.28) as i32).max(18);

    let left_x = main_x;
    let right_x = main_x + main_w - side_w;
    let center_x = left_x + side_w + gap;
    let center_w = right_x - center_x - gap;

    let (side_h, bottom_x, bottom_w) =
        if layout.wide_screen { (main_h, center_x, center_w) } else { (main_h - bottom_h - gap, left_x, main_w) };
    let bottom_y = main_y + main_h - bottom_h;

    let tool_window = |window: &mut Window, area: (i32, i32, i32, i32)| fill_round_rect(window, bounds, area, 3., colors.tool_window);
    let side = |window: &mut Window, x: i32, split: bool| {
        if split {
            let first = (side_w - gap) / 2;
            tool_window(window, (x, main_y, first, side_h));
            tool_window(window, (x + first + gap, main_y, side_w - gap - first, side_h));
        } else {
            tool_window(window, (x, main_y, side_w, side_h));
        }
    };
    side(window, left_x, layout.left_split);
    side(window, right_x, layout.right_split);
    tool_window(window, (bottom_x, bottom_y, bottom_w, bottom_h));

    let editor_h = if layout.wide_screen { main_h - bottom_h - gap } else { side_h };
    fill_round_rect(window, bounds, (center_x, main_y, center_w, editor_h), 3., colors.editor);
}

/// A tool window bar: three buttons at the top and two at the bottom, each with its name's line
/// under it when names show, as many as fit.
fn paint_bar(window: &mut Window, bounds: Bounds<Pixels>, layout: Layout, colors: &Colors, (x, y, w, h): (i32, i32, i32, i32)) {
    fill_rect(window, bounds, (x, y, w, h), colors.bar);
    let (button, name_h, name_w, gap_in_item, gap_between) = (4, 1, 5, 1, 2);
    let item_h = button + if layout.names { gap_in_item + name_h } else { 0 };
    let row_h = item_h + gap_between;
    let button_x = x + (w - button) / 2;
    let name_x = x + (w - name_w) / 2;
    let capacity = (h - 4 + gap_between) / row_h;
    let top = 3.min(capacity);
    let bottom = 2.min(capacity - top);
    let item = |window: &mut Window, item_y: i32| {
        fill_rect(window, bounds, (button_x, item_y, button, button), colors.button);
        if layout.names {
            fill_rect(window, bounds, (name_x, item_y + button + gap_in_item, name_w, name_h), colors.name_line);
        }
    };
    for index in 0..top {
        item(window, y + 2 + index * row_h);
    }
    let bottom_start = y + h - 2 - item_h;
    for index in 0..bottom {
        item(window, bottom_start - index * row_h);
    }
}
