// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/SaturationBrightnessComponent.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/SliderComponent.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/HueSliderComponent.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/AlphaSliderComponent.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorIndicator.kt
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/ColorValuePanel.kt (ButtonPanel)
// - platform/platform-impl/color-picker/src/com/intellij/ui/colorpicker/RecentColorsPalette.kt (ColorButton)

//! How the parts of a color picker are painted.

use std::sync::Arc;

use gpui::{App, Bounds, ContentMask, Hsla, Pixels, RenderImage, Window, point, px, size};
use jolt_theme::Color;

use super::Status;
use super::layout::{BUTTON_BORDER, Place};
use crate::color_util::{hsb_to_rgb, is_dark, rgb_to_hsb, shift};
use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};
use crate::{Theme, hsla};

/// `KNOB_RADIUS` of the square.
const RADIUS: f32 = 4.;
/// `DEFAULT_HORIZONTAL_PADDING` and `DEFAULT_VERTICAL_PADDING` of a slider.
pub const SLIDER_PADDING: i32 = 5;
/// A slider's `KNOB_WIDTH`, `KNOB_CORNER_ARC`, `KNOB_BORDER_STROKE`, `FOCUS_BORDER_WIDTH` and `FOCUS_BORDER_CORNER_ARC`.
const KNOB_WIDTH: i32 = 5;
const KNOB_ARC: f32 = 5.;
const KNOB_STROKE: f32 = 1.5;
const FOCUS_WIDTH: i32 = 3;
const FOCUS_ARC: f32 = 5.;
/// The squares under the opacities (`paintCheckeredBackground`).
const CHECKER: i32 = 6;
const LIGHT_GRAY: Color = Color::rgb(192, 192, 192);
const GRAY: Color = Color::rgb(128, 128, 128);
/// `ColorIndicator`'s border and `BORDER_STROKE`.
const INDICATOR_BORDER: f32 = 6.;
const INDICATOR_STROKE: f32 = 2.;
/// `ButtonPanel`: the strokes of its borders and their corners.
const HOVER_STROKE: f32 = 1.;
const PRESSED_STROKE: f32 = 1.2;
const FORMAT_ARC: f32 = 7.;
/// `ColorButton`: the corners of its hovered look and of its color (`ROUND_CORNER_ARC`).
const BUTTON_ARC: f32 = 7.;
const COLOR_ARC: f32 = 5.;

/// `PICKER_BACKGROUND_COLOR`.
pub fn background(theme: &Theme) -> Color {
    if theme.is_dark() { Color::rgb(64, 64, 64) } else { Color::rgb(252, 252, 252) }
}

/// The line around a color (`ColorIndicator.BORDER`, `COLOR_BUTTON_INNER_BORDER_COLOR`).
pub fn ring(theme: &Theme) -> Hsla {
    hsla(if theme.is_dark() { Color::rgba(255, 255, 255, 26) } else { Color::rgba(0, 0, 0, 26) })
}

/// `KNOB_BORDER_COLOR`.
pub fn knob_border(theme: &Theme) -> Hsla {
    hsla(if theme.is_dark() { Color::rgb(64, 64, 64) } else { Color::rgb(100, 100, 100) })
}

/// `UIUtil.getFocusedFillColor`.
pub fn focused_fill(theme: &Theme) -> Hsla {
    crate::jb_list::list_selection_background(theme).opacity(100. / 255.)
}

/// `SliderComponent.sliderWidth`.
pub fn slider_width(place: Place) -> i32 {
    (place.width - 2 * SLIDER_PADDING).max(0)
}

/// An image of `width` by `height` pixels, with the color at each device pixel's middle.
fn image(width: i32, height: i32, scale: f32, color: impl Fn(f32, f32) -> Color) -> Option<Arc<RenderImage>> {
    let across = |length: i32| (length as f32 * scale).round().max(0.) as u32;
    let (width, height) = (across(width), across(height));
    if width == 0 || height == 0 {
        return None;
    }
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let color = color((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
            // The order the frames of an image have their channels in.
            pixels.extend_from_slice(&[color.b, color.g, color.r, 255]);
        }
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_raw(width, height, pixels)?)])))
}

/// `SaturationBrightnessImageProducer`: a color for each whole pixel.
pub fn square(place: Place, hue: f32, scale: f32) -> Option<Arc<RenderImage>> {
    let (width, height) = (place.width as f32, place.height as f32);
    image(place.width, place.height, scale, |x, y| hsb_to_rgb(hue, x.floor() / width, 1. - y.floor() / height))
}

fn mix(from: Color, to: Color, part: f32) -> Color {
    let channel = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * part + 0.5) as u8;
    Color { r: channel(from.r, to.r), g: channel(from.g, to.g), b: channel(from.b, to.b), a: channel(from.a, to.a) }
}

/// `HueSliderComponent.paintSlider`: its colors at their hues, from the component's left, while they start after its padding.
pub fn hues(place: Place, scale: f32) -> Option<Arc<RenderImage>> {
    const RED: Color = Color::rgb(255, 0, 0);
    let mut stops = vec![(0., RED)];
    let others = [(255, 200, 0), (255, 255, 0), (0, 255, 0), (0, 255, 255), (0, 0, 255), (255, 0, 255)];
    for (r, g, b) in others {
        let color = Color::rgb(r, g, b);
        stops.push((rgb_to_hsb(color)[0], color));
    }
    stops.push((1., RED));
    let width = slider_width(place);
    image(width, place.height - 2 * SLIDER_PADDING, scale, |x, _| {
        let part = (x + SLIDER_PADDING as f32) / width as f32;
        let next = stops.iter().position(|(at, _)| *at >= part).unwrap_or(stops.len() - 1).max(1);
        let ((from, first), (to, second)) = (stops[next - 1], stops[next]);
        mix(first, second, ((part - from) / (to - from)).clamp(0., 1.))
    })
}

/// `AlphaSliderComponent.paintSlider`: from nothing to the color over a checkered ground.
pub fn opacities(place: Place, color: Color, scale: f32) -> Option<Arc<RenderImage>> {
    let clear = Color { a: 0, ..Color::WHITE };
    let color = Color { a: 255, ..color };
    image(slider_width(place), place.height - 2 * SLIDER_PADDING, scale, |x, y| {
        let odd = (x as i32 / CHECKER + y as i32 / CHECKER) % 2 == 1;
        // The grid starts with a dark square, and every other row is shifted by one.
        let ground = if odd { LIGHT_GRAY } else { GRAY };
        mix(clear, color, ((x + SLIDER_PADDING as f32) / place.width as f32).clamp(0., 1.)).over(ground)
    })
}

fn paint_image(image: Option<Arc<RenderImage>>, bounds: Bounds<Pixels>, window: &mut Window) {
    if let Some(image) = image {
        window.paint_image(bounds, bounds, Default::default(), image, 0, false).ok();
    }
}

fn filled(color: Hsla) -> Paint {
    Paint { fill: Some(color), stroke: None, normalize: StrokeControl::Pure }
}

fn outlined(color: Hsla, width: f32) -> Paint {
    Paint { fill: None, stroke: Some(Stroke::new(color, width)), normalize: StrokeControl::Normalize }
}

fn origin(bounds: Bounds<Pixels>) -> (f32, f32) {
    (f32::from(bounds.origin.x), f32::from(bounds.origin.y))
}

/// Paints what may reach a little out of a component, as far as it is wide.
fn paint(segments: &[Segment], how: Paint, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    java2d::paint_path(segments, how, bounds, window, cx);
}

/// `SaturationBrightnessComponent.paintComponent`.
pub fn paint_square(bounds: Bounds<Pixels>, image: Option<Arc<RenderImage>>, hsb: [f32; 3], window: &mut Window, cx: &mut App) {
    paint_image(image, bounds, window);
    let [hue, saturation, brightness] = hsb;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (x, y) = ((saturation * width + 0.5).floor(), (height * (1. - brightness) + 0.5).floor());
    let inside = x < width && y < height;
    let under = hsla(hsb_to_rgb(hue, x / width, 1. - y / height));
    let color = if !inside || is_dark(under) { gpui::white() } else { gpui::black() };
    let (left, top) = origin(bounds);
    let circle = java2d::ellipse(left + x - RADIUS, top + y - RADIUS, 2. * RADIUS, 2. * RADIUS);
    paint(&circle, outlined(color, 1.), bounds, window, cx);
}

/// `SliderComponent.paintComponent`, its knob at a part of the way.
pub fn paint_slider(
    bounds: Bounds<Pixels>,
    image: Option<Arc<RenderImage>>,
    value: f32,
    focused: Option<Hsla>,
    knob_border: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let (left, top) = origin(bounds);
    let (width, height) = (f32::from(bounds.size.width) as i32, f32::from(bounds.size.height) as i32);
    if let Some(color) = focused {
        let inset = SLIDER_PADDING - FOCUS_WIDTH;
        let (across, down) = (width - inset - SLIDER_PADDING + FOCUS_WIDTH, height - inset - SLIDER_PADDING + FOCUS_WIDTH);
        let shape = java2d::round_rectangle(left + inset as f32, top + inset as f32, across as f32, down as f32, FOCUS_ARC, FOCUS_ARC);
        // Not smoothed: the hint is set for the knob only.
        paint(&shape, filled(color), bounds, window, cx);
    }
    let padding = px(SLIDER_PADDING as f32);
    let band = Bounds::new(
        bounds.origin + point(padding, padding),
        size(bounds.size.width - padding - padding, bounds.size.height - padding - padding),
    );
    paint_image(image, band, window);
    let along = (width - 2 * SLIDER_PADDING).max(0) as f32;
    let knob = SLIDER_PADDING + (value * along + 0.5).floor() as i32 - KNOB_WIDTH / 2;
    let (x, y) = (left + knob as f32, top + (SLIDER_PADDING / 2) as f32);
    let shape = java2d::round_rectangle(x, y, KNOB_WIDTH as f32, (height - SLIDER_PADDING) as f32, KNOB_ARC, KNOB_ARC);
    paint(&shape, filled(gpui::white()), bounds, window, cx);
    paint(&shape, outlined(knob_border, KNOB_STROKE), bounds, window, cx);
}

/// `ColorIndicator.paintComponent`.
pub fn paint_indicator(bounds: Bounds<Pixels>, color: Color, ring: Hsla, window: &mut Window, cx: &mut App) {
    let (left, top) = origin(bounds);
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let border = INDICATOR_BORDER;
    let circle = java2d::ellipse(left + border, top + border, width - 2. * border, height - 2. * border);
    paint(&circle, filled(hsla(color)), bounds, window, cx);
    paint(&circle, outlined(ring, INDICATOR_STROKE), bounds, window, cx);
}

/// `ButtonPanel.paintBorder`.
pub fn paint_format_border(bounds: Bounds<Pixels>, status: Status, window: &mut Window, cx: &mut App) {
    let gray = crate::color_util::gray();
    // `Color.brighter`.
    let bright = shift(gray, 1. / 0.7);
    let (inset, color, stroke) = match status {
        Status::Normal => return,
        Status::Hover => (0., bright, HOVER_STROKE),
        Status::Pressed => (1., gray, PRESSED_STROKE),
    };
    let (left, top) = origin(bounds);
    let less = inset + 1.;
    let (width, height) = (f32::from(bounds.size.width) - less, f32::from(bounds.size.height) - less);
    let shape = java2d::round_rectangle(left + inset, top + inset, width, height, FORMAT_ARC, FORMAT_ARC);
    paint(&shape, outlined(color, stroke), bounds, window, cx);
}

/// A recent color's colors besides its own.
#[derive(Clone, Copy)]
pub struct RecentLook {
    around: Option<Hsla>,
    ring: Hsla,
}

impl RecentLook {
    pub fn new(status: Status, focused: bool, theme: &Theme) -> Self {
        // `UIUtil.getFocusedBoundsColor`.
        let border = theme.color_or("Borders.color", 0x393B40);
        let around = match status {
            Status::Hover => Some(border),
            Status::Pressed => Some(shift(border, 0.7)),
            Status::Normal => focused.then(|| focused_fill(theme)),
        };
        Self { around, ring: ring(theme) }
    }
}

/// `ColorButton.paintComponent`.
pub fn paint_recent(bounds: Bounds<Pixels>, color: Color, look: RecentLook, window: &mut Window, cx: &mut App) {
    let (left, top) = origin(bounds);
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let shape =
        |inset: f32, arc: f32| java2d::round_rectangle(left + inset, top + inset, width - 2. * inset, height - 2. * inset, arc, arc);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        if let Some(around) = look.around {
            paint(&shape((BUTTON_BORDER / 2) as f32, BUTTON_ARC), filled(around), bounds, window, cx);
        }
        let brick = shape(BUTTON_BORDER as f32, COLOR_ARC);
        paint(&brick, filled(hsla(color)), bounds, window, cx);
        paint(&brick, outlined(look.ring, 1.), bounds, window, cx);
    });
}
