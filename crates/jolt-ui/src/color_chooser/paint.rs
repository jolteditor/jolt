// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/ColorPicker.java (ColorWheel, ColorWheelImageProducer, ColorPreviewComponent, RecentColorsComponent)
// - platform/platform-impl/src/com/intellij/ui/SlideComponent.java (paintComponent, drawKnob)

//! How the parts of the color dialog are painted.

use std::sync::Arc;

use gpui::{App, Bounds, Hsla, Pixels, RenderImage, Window, point, px, size};
use jolt_theme::Color;

use super::{CELL, COLUMNS, RECENT, WHEEL};
use crate::color_util::{gray, hsb_to_rgb};
use crate::hsla;
use crate::java2d::{self, Paint, Segment, StrokeControl};

/// `ColorWheel.BORDER_SIZE`.
pub const WHEEL_INSET: i32 = 5;
/// The square over the chosen color: how far it reaches to each side of it.
const MARK: f32 = 2.;
/// `ColorPreviewComponent`'s border at its sides.
const PREVIEW_INSET: f32 = 2.;
/// A slider's bar: from its side, from its ends, and how thick it is.
const BAR: (f32, f32, f32) = (7., 10., 12.);
/// The arrow's reach from its middle and its shadow's distance.
const KNOB: f32 = 6.;
const KNOB_COLOR: Color = Color::rgb(153, 51, 0);
const KNOB_SHADOW: Color = Color::rgba(0, 0, 0, 70);
/// A cell's color inside its lines.
const CELL_COLOR: f32 = 28.;

fn shade(gray: u8) -> Hsla {
    hsla(Color::rgb(gray, gray, gray))
}

/// How wide the wheel's picture is.
pub fn wheel_size() -> i32 {
    WHEEL as i32 - 2 * WHEEL_INSET
}

/// `ColorWheelImageProducer`, at `scale` device pixels a pixel: it has one color for each whole pixel.
pub fn wheel(brightness: f32, opacity: u8, scale: f32) -> Option<Arc<RenderImage>> {
    let length = wheel_size();
    let radius = (length / 2 - 2) as f32;
    // Two pixels more fade out.
    let blend = (radius + 2.) / radius - 1.;
    let middle = length / 2;
    let pixel = |x: i32, y: i32| {
        let (x, y) = (x - middle, middle - y);
        let saturation = f64::from(x * x + y * y).sqrt() as f32 / radius;
        let alpha = if saturation <= 1. { 255 } else { ((blend - blend.min(saturation - 1.)) * 255. / blend) as i32 };
        let hue = (f64::from(y).atan2(f64::from(x)) / std::f64::consts::PI / 2.) as f32;
        let color = hsb_to_rgb(hue, saturation.min(1.), brightness);
        [color.b, color.g, color.r, (alpha as f32 * f32::from(opacity) / 255.).round() as u8]
    };
    let colors: Vec<_> = (0..length * length).map(|index| pixel(index % length, index / length)).collect();
    let across = (length as f32 * scale).round() as i32;
    let source = |at: i32| (((at as f32 + 0.5) / scale) as i32).min(length - 1);
    let pixels = (0..across * across).flat_map(|index| colors[(source(index / across) * length + source(index % across)) as usize]);
    let image = image::RgbaImage::from_raw(across as u32, across as u32, pixels.collect())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

/// A rectangle inside of `bounds`.
fn part(bounds: Bounds<Pixels>, x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(bounds.origin + point(px(x), px(y)), size(px(width), px(height)))
}

/// `ColorWheel.paintComponent`.
pub fn paint_wheel(bounds: Bounds<Pixels>, image: Option<Arc<RenderImage>>, [hue, saturation, _]: [f32; 3], window: &mut Window) {
    let length = wheel_size();
    if let Some(image) = image {
        let inset = WHEEL_INSET as f32;
        let place = part(bounds, inset, inset, length as f32, length as f32);
        window.paint_image(place, place, Default::default(), image, 0, false).ok();
    }
    let middle = f64::from(WHEEL_INSET + length / 2);
    let reach = f64::from((length as f32 * saturation / 2.) as i32);
    let angle = f64::from(hue * 2.) * std::f64::consts::PI;
    let (x, y) = ((middle + reach * angle.cos()) as i32 as f32, (middle - reach * angle.sin()) as i32 as f32);
    let mark = part(bounds, x - MARK, y - MARK, 2. * MARK, 2. * MARK);
    window.paint_quad(gpui::fill(mark, gpui::white()));
    java2d::draw_rect(mark, 1., gpui::black(), bounds, window);
}

/// `ColorPreviewComponent.paintComponent`.
pub fn paint_preview(bounds: Bounds<Pixels>, color: Color, window: &mut Window) {
    let (width, height) = (f32::from(bounds.size.width) - 2. * PREVIEW_INSET, f32::from(bounds.size.height));
    let whole = part(bounds, PREVIEW_INSET, 0., width, height);
    window.paint_quad(gpui::fill(whole, gpui::white()));
    window.paint_quad(gpui::fill(whole, hsla(color)));
    java2d::draw_rect(part(bounds, PREVIEW_INSET, 0., width - 1., height - 1.), 1., gpui::black(), bounds, window);
    java2d::draw_rect(part(bounds, PREVIEW_INSET + 1., 1., width - 3., height - 3.), 1., gpui::white(), bounds, window);
}

/// `SlideComponent.paintComponent`, its arrow at `pointer`.
pub fn paint_slider(bounds: Bounds<Pixels>, pointer: i32, vertical: bool, window: &mut Window, cx: &mut App) {
    let (side, end, thick) = BAR;
    let length = f32::from(if vertical { bounds.size.height } else { bounds.size.width });
    // Along and across, as they are on the screen.
    let turned = |along: f32, across: f32| if vertical { (across, along) } else { (along, across) };
    let along_bar = length - 2. * end;
    let rectangle = |inset: f32| {
        let ((x, y), (width, height)) = (turned(end + inset, side + inset), turned(along_bar - 2. * inset, thick - 2. * inset));
        part(bounds, x, y, width, height)
    };
    let gradient =
        java2d::gradient_paint(turned(along_bar, thick), turned(-end, 0.), gpui::white(), turned(length - end, 0.), gpui::black());
    window.paint_quad(gpui::fill(rectangle(0.), gradient));
    java2d::draw_rect(rectangle(0.), 1., shade(150), bounds, window);
    java2d::draw_rect(rectangle(1.), 1., shade(250), bounds, window);
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let mut arrow = |shift: f32, across: f32, color: Color| {
        let corner = |along: f32, across: f32| {
            let (x, y) = turned(pointer as f32 + shift + along, side + shift + across);
            (left + x, top + y)
        };
        let [a, b, c] = [corner(-KNOB, across), corner(0., KNOB), corner(KNOB, across)];
        let shape = [Segment::Move(a.0, a.1), Segment::Line(b.0, b.1), Segment::Line(c.0, c.1), Segment::Close];
        let paint = Paint { fill: Some(hsla(color)), stroke: None, normalize: StrokeControl::Pure };
        java2d::paint_path(&shape, paint, bounds, window, cx);
    };
    // `drawKnob`: the shadow is as wide as the arrow, a pixel further on.
    arrow(1., -KNOB, KNOB_SHADOW);
    arrow(0., -KNOB, KNOB_COLOR);
}

/// `RecentColorsComponent.paintComponent`, its grid at `left`.
pub fn paint_recent(bounds: Bounds<Pixels>, left: f32, colors: &[Color], window: &mut Window) {
    let (width, height) = RECENT;
    window.paint_quad(gpui::fill(part(bounds, left, 0., width, height), gpui::white()));
    let at = |x: f32, y: f32| bounds.origin + point(px(left + x), px(y));
    let middle = (height as i32 / 2) as f32;
    java2d::draw_line(at(1., middle), at(width - 3., middle), 1., gray(), bounds, window);
    java2d::draw_rect(part(bounds, left + 1., 1., width - 3., height - 3.), 1., gray(), bounds, window);
    for column in 1..COLUMNS {
        let x = (1 + column * CELL) as f32;
        java2d::draw_line(at(x, 1.), at(x, height - 3.), 1., gray(), bounds, window);
    }
    for (index, color) in colors.iter().enumerate() {
        let (column, row) = (index as i32 % COLUMNS, index as i32 / COLUMNS);
        let cell = part(bounds, left + (3 + column * CELL) as f32, (3 + row * CELL) as f32, CELL_COLOR, CELL_COLOR);
        window.paint_quad(gpui::fill(cell, hsla(*color)));
    }
}
