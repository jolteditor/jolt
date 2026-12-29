// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: `dotted_rectangle` is ported to Rust from platform/util/ui/src/com/intellij/util/ui/UIUtil.java.

//! Shapes painted as Java2D paints them with antialiasing: each pixel takes the share of its area
//! the shape covers (Marlin), and unless the stroke control is pure a stroke's points are first
//! normalized to the center of the device pixel they fall in (Marlin's `NormMode.ON_WITH_AA`);
//! `AAShapePipe` never normalizes a fill.
//! Strokes default to `BasicStroke`'s square caps and mitered joins.
//!
//! The shape is rasterized through the icons' SVG renderer, supersampled and averaged down to
//! device pixels (see `icon`), and painted as an image. Rendered shapes are cached.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use gpui::{App, Background, Bounds, DevicePixels, Global, Hsla, Pixels, Point, RenderImage, SvgSize, Window, point, px};

/// `GradientPaint` from the color `from` at `p0` to `to` at `p1`, for a box of `size` whose coordinates these are: the first
/// color before `p0`, the second one after `p1`.
///
/// Java2D's accelerated pipelines mix colors multiplied by their alpha, gpui mixes them as they are. For a color that fades out
/// it is the same if the transparent end has its color.
pub fn gradient_paint(size: (f32, f32), p0: (f32, f32), from: Hsla, p1: (f32, f32), to: Hsla) -> Background {
    let (from, to) = match (from.a == 0., to.a == 0.) {
        (true, false) => (to.alpha(0.), to),
        (false, true) => (from, from.alpha(0.)),
        _ => (from, to),
    };
    let direction = (p1.0 - p0.0, p1.1 - p0.1);
    let at = |point| gradient_stop(point, size, direction);
    gpui::linear_gradient(gradient_angle(size, direction), gpui::linear_color_stop(from, at(p0)), gpui::linear_color_stop(to, at(p1)))
}

/// The angle for which gpui's shaders draw a gradient in a direction: 0 to the top, clockwise. In a box that isn't square they
/// shrink the direction's part along the shorter side.
fn gradient_angle((width, height): (f32, f32), (dx, dy): (f32, f32)) -> f32 {
    let (dx, dy) = if width > height { (dx, dy * width / height) } else { (dx * height / width, dy) };
    dx.atan2(-dy).to_degrees()
}

/// How far along a gradient a point of a box is for gpui's shaders. They count from the box's center, and take the length of the
/// side that the gradient follows more for 1, which is less than the way across for a gradient at an angle.
fn gradient_stop(point: (f32, f32), (width, height): (f32, f32), (dx, dy): (f32, f32)) -> f32 {
    let extent = if dx.abs() > dy.abs() { width } else { height };
    0.5 + ((point.0 - width / 2.) * dx + (point.1 - height / 2.) * dy) / (dx.hypot(dy) * extent)
}

/// A path's segments, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    /// A cubic curve: its two control points and its end.
    Cubic([f32; 6]),
    Close,
}

/// `BasicStroke`'s end caps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}

/// `BasicStroke`'s joins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
}

/// A `BasicStroke` in a color.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub color: Hsla,
    pub width: f32,
    pub cap: Cap,
    pub join: Join,
    /// `BasicStroke`'s dash: on and off lengths, from the path's start (phase 0); each cap adds to
    /// its dash as it does to a line's end.
    pub dash: Option<[f32; 2]>,
}

impl Stroke {
    /// `new BasicStroke(width)`: square caps, mitered joins.
    pub fn new(color: Hsla, width: f32) -> Self {
        Self { color, width, cap: Cap::Square, join: Join::Miter, dash: None }
    }

    /// With `CAP_ROUND` and `JOIN_ROUND`.
    pub fn round(self) -> Self {
        Self { cap: Cap::Round, join: Join::Round, ..self }
    }

    /// Dashed: `on` long, `off` apart.
    pub fn dashed(self, on: f32, off: f32) -> Self {
        Self { dash: Some([on, off]), ..self }
    }
}

/// How a shape is drawn: filled, stroked, or both (fill first, as `fill` then `draw`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Paint {
    pub fill: Option<Hsla>,
    pub stroke: Option<Stroke>,
    /// `RenderingHints.KEY_STROKE_CONTROL`: whether the stroke's points snap to the centers of
    /// their pixels.
    pub normalize: StrokeControl,
}

/// `RenderingHints.KEY_STROKE_CONTROL` as a painter leaves it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeControl {
    /// `VALUE_STROKE_PURE`, or a shape that is only filled: never normalized.
    Pure,
    /// A painter that doesn't smooth shapes (`KEY_ANTIALIASING` is off): see [`normalizes`].
    Unsmoothed,
    /// `VALUE_STROKE_NORMALIZE` (`GraphicsUtil.setupAAPainting`), or no hint, with antialiasing: normalized at every scale.
    Normalize,
}

impl StrokeControl {
    /// Whether strokes at `scale` device pixels a pixel are normalized.
    pub fn applies(self, scale: f32) -> bool {
        match self {
            StrokeControl::Pure => false,
            StrokeControl::Unsmoothed => normalizes(scale),
            StrokeControl::Normalize => true,
        }
    }
}

/// `Ellipse2D`'s path: from its right middle, four cubic quarters going down first, closed.
pub fn ellipse(x: f32, y: f32, width: f32, height: f32) -> Vec<Segment> {
    // The control points' share of the radius that best approximates a quarter circle.
    const CONTROL: f32 = 0.552_284_8;
    let (p, n) = (0.5 + CONTROL * 0.5, 0.5 - CONTROL * 0.5);
    let at = |u: f32, v: f32| (x + u * width, y + v * height);
    let cubic = |c1: (f32, f32), c2: (f32, f32), end: (f32, f32)| {
        let (a, b, c) = (at(c1.0, c1.1), at(c2.0, c2.1), at(end.0, end.1));
        Segment::Cubic([a.0, a.1, b.0, b.1, c.0, c.1])
    };
    let start = at(1., 0.5);
    vec![
        Segment::Move(start.0, start.1),
        cubic((1., p), (p, 1.), (0.5, 1.)),
        cubic((n, 1.), (0., p), (0., 0.5)),
        cubic((0., n), (n, 0.), (0.5, 0.)),
        cubic((p, 0.), (1., n), (1., 0.5)),
        Segment::Close,
    ]
}

/// `RoundRectangle2D`'s path: a rectangle whose corners are quarter ellipses `arc_width` by
/// `arc_height` across (each at most the rectangle's size), drawn as cubic curves as `ellipse`
/// draws them; nothing for a negative size.
pub fn round_rectangle(x: f32, y: f32, width: f32, height: f32, arc_width: f32, arc_height: f32) -> Vec<Segment> {
    if width < 0. || height < 0. {
        return Vec::new();
    }
    const CONTROL: f32 = 0.552_284_8;
    let (rx, ry) = (arc_width.abs().min(width) / 2., arc_height.abs().min(height) / 2.);
    let (kx, ky) = (CONTROL * rx, CONTROL * ry);
    let (right, bottom) = (x + width, y + height);
    vec![
        Segment::Move(x + rx, y),
        Segment::Line(right - rx, y),
        Segment::Cubic([right - rx + kx, y, right, y + ry - ky, right, y + ry]),
        Segment::Line(right, bottom - ry),
        Segment::Cubic([right, bottom - ry + ky, right - rx + kx, bottom, right - rx, bottom]),
        Segment::Line(x + rx, bottom),
        Segment::Cubic([x + rx - kx, bottom, x, bottom - ry + ky, x, bottom - ry]),
        Segment::Line(x, y + ry),
        Segment::Cubic([x, y + ry - ky, x + rx - kx, y, x + rx, y]),
        Segment::Close,
    ]
}

/// An edge of a shape filled without antialiasing, in device pixels: the fill's coordinates are moved to a quarter of a pixel,
/// so that they round up from three quarters.
pub fn filled_edge(v: f32) -> f32 {
    (v + 0.25).floor()
}

/// An antialiased path's coordinate under normalization: the center of the device pixel it falls
/// in.
pub fn normalize(v: f32) -> f32 {
    v.floor() + 0.5
}

/// Whether strokes drawn without antialiasing at `scale` device pixels a pixel cover the pixels at their coordinates: at 1x only.
/// Above it a line a logical pixel wide is centered on its coordinate, and covers as many whole device pixels before it as after it.
pub fn normalizes(scale: f32) -> bool {
    scale == 1.
}

/// `Graphics.drawRect(0, 0, width - 1, height - 1)` with the default stroke (1 wide, default
/// hint, no antialiasing) around a box, as its edges' extents in logical pixels: normalized at 1x, each edge is the
/// row or column of pixels inside the box; above it the stroke straddles the outline, so the top
/// and left edges show their inner half (a device pixel at 2x) and the right and bottom ones lie
/// half a pixel in from the box's sides, a whole pixel wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectOutline {
    /// The top and left edges' width, from the box's sides.
    pub near: f32,
    /// How far the right and bottom edges lie in from the box's sides.
    pub far_inset: f32,
    /// The right and bottom edges' width.
    pub line: f32,
}

impl RectOutline {
    pub fn new(scale: f32) -> Self {
        if normalizes(scale) { Self { near: 1., far_inset: 0., line: 1. } } else { Self { near: 0.5, far_inset: 0.5, line: 1. } }
    }

    /// The edges as elements to lay over the box (absolutely placed in it).
    pub fn elements(self, color: Hsla) -> [gpui::Div; 4] {
        use gpui::{Styled as _, div, px};
        let Self { near, far_inset, line } = self;
        [
            div().absolute().left_0().top_0().right(px(far_inset)).h(px(near)).bg(color),
            div().absolute().left_0().top_0().bottom(px(far_inset)).w(px(near)).bg(color),
            div().absolute().top_0().right(px(far_inset)).bottom(px(far_inset)).w(px(line)).bg(color),
            div().absolute().left_0().right(px(far_inset)).bottom(px(far_inset)).h(px(line)).bg(color),
        ]
    }
}

/// Paints `segments` with `paint`, clipped to `clip` (in window coordinates).
pub fn paint_path(segments: &[Segment], paint: Paint, clip: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let scale = window.scale_factor();
    let left = (f32::from(clip.origin.x) * scale).round();
    let top = (f32::from(clip.origin.y) * scale).round();
    let width = (f32::from(clip.size.width) * scale).round() as i32;
    let height = (f32::from(clip.size.height) * scale).round() as i32;
    if width <= 0 || height <= 0 {
        return;
    }
    let fill = path_data(segments, scale, (left, top), false);
    let stroke = path_data(segments, scale, (left, top), paint.normalize.applies(scale));
    let svg = svg_document(&fill, &stroke, width, height, paint, scale);
    let Some(image) = rasterize(svg, width, height, cx) else { return };
    let bounds =
        Bounds::new(gpui::point(px(left / scale), px(top / scale)), gpui::size(px(width as f32 / scale), px(height as f32 / scale)));
    window.paint_image(bounds, bounds, Default::default(), image, 0, false).ok();
}

/// Fills `segments` in `color` with the even-odd rule (`Path2D.WIND_EVEN_ODD`), as a ring of two
/// closed paths, clipped to `clip`.
pub fn fill_even_odd(segments: &[Segment], color: Hsla, clip: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let scale = window.scale_factor();
    let left = (f32::from(clip.origin.x) * scale).round();
    let top = (f32::from(clip.origin.y) * scale).round();
    let width = (f32::from(clip.size.width) * scale).round() as i32;
    let height = (f32::from(clip.size.height) * scale).round() as i32;
    if width <= 0 || height <= 0 {
        return;
    }
    let d = path_data(segments, scale, (left, top), false);
    let rgba = color.to_rgb();
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><path d="{d}" fill="#{:02X}{:02X}{:02X}" fill-opacity="{}" fill-rule="evenodd"/></svg>"##,
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b),
        rgba.a.clamp(0., 1.)
    );
    let Some(image) = rasterize(svg, width, height, cx) else { return };
    let bounds =
        Bounds::new(gpui::point(px(left / scale), px(top / scale)), gpui::size(px(width as f32 / scale), px(height as f32 / scale)));
    window.paint_image(bounds, bounds, Default::default(), image, 0, false).ok();
}

/// Fills `segments` with the even-odd rule in a vertical `GradientPaint`: `start` at `from_y`,
/// `end` at `to_y` (window coordinates), each kept beyond its end, clipped to `clip`.
pub fn fill_even_odd_gradient(
    segments: &[Segment],
    (start, from_y): (Hsla, f32),
    (end, to_y): (Hsla, f32),
    clip: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if start == end {
        return fill_even_odd(segments, start, clip, window, cx);
    }
    let scale = window.scale_factor();
    let left = (f32::from(clip.origin.x) * scale).round();
    let top = (f32::from(clip.origin.y) * scale).round();
    let width = (f32::from(clip.size.width) * scale).round() as i32;
    let height = (f32::from(clip.size.height) * scale).round() as i32;
    if width <= 0 || height <= 0 {
        return;
    }
    let d = path_data(segments, scale, (left, top), false);
    let stop = |color: Hsla| {
        let rgba = color.to_rgb();
        let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        format!(
            r##"stop-color="#{:02X}{:02X}{:02X}" stop-opacity="{}""##,
            channel(rgba.r),
            channel(rgba.g),
            channel(rgba.b),
            rgba.a.clamp(0., 1.)
        )
    };
    let (y1, y2) = (from_y * scale - top, to_y * scale - top);
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><defs><linearGradient id="g" gradientUnits="userSpaceOnUse" x1="0" y1="{y1}" x2="0" y2="{y2}"><stop offset="0" {}/><stop offset="1" {}/></linearGradient></defs><path d="{d}" fill="url(#g)" fill-rule="evenodd"/></svg>"##,
        stop(start),
        stop(end)
    );
    let Some(image) = rasterize(svg, width, height, cx) else { return };
    let bounds =
        Bounds::new(gpui::point(px(left / scale), px(top / scale)), gpui::size(px(width as f32 / scale), px(height as f32 / scale)));
    window.paint_image(bounds, bounds, Default::default(), image, 0, false).ok();
}

/// A quadratic curve as the cubic one it is, from `from`.
pub fn quad(from: (f32, f32), control: (f32, f32), to: (f32, f32)) -> Segment {
    let c1 = (from.0 + 2. / 3. * (control.0 - from.0), from.1 + 2. / 3. * (control.1 - from.1));
    let c2 = (to.0 + 2. / 3. * (control.0 - to.0), to.1 + 2. / 3. * (control.1 - to.1));
    Segment::Cubic([c1.0, c1.1, c2.0, c2.1, to.0, to.1])
}

/// `segments` painted with `paint` into an image of `width` by `height` logical pixels at the
/// window's `scale`, the path's origin at the image's, as when the image goes at a whole device
/// pixel: for what is drawn from a painted component's pixels, such as its shadow.
pub fn render_path(segments: &[Segment], paint: Paint, width: f32, height: f32, scale: f32, cx: &mut App) -> Option<Arc<RenderImage>> {
    let (device_width, device_height) = ((width * scale).round() as i32, (height * scale).round() as i32);
    if device_width <= 0 || device_height <= 0 {
        return None;
    }
    let fill = path_data(segments, scale, (0., 0.), false);
    let stroke = path_data(segments, scale, (0., 0.), paint.normalize.applies(scale));
    rasterize(svg_document(&fill, &stroke, device_width, device_height, paint, scale), device_width, device_height, cx)
}

/// The SVG path data of `segments` in device pixels relative to `origin`, normalized: each end
/// point snaps, and a curve's control points move with the end they leave from or lead to.
fn path_data(segments: &[Segment], scale: f32, origin: (f32, f32), normalize_points: bool) -> String {
    let device = |x: f32, y: f32| (x * scale - origin.0, y * scale - origin.1);
    let snap = |x: f32, y: f32| {
        if normalize_points {
            // Normalized in the device space the window is in, not relative to the clip.
            ((normalize(x + origin.0) - origin.0) - x, (normalize(y + origin.1) - origin.1) - y)
        } else {
            (0., 0.)
        }
    };
    let mut d = String::new();
    let mut adjust = (0., 0.);
    for segment in segments {
        match *segment {
            Segment::Move(x, y) | Segment::Line(x, y) => {
                let (x, y) = device(x, y);
                adjust = snap(x, y);
                let command = if matches!(segment, Segment::Move(..)) { 'M' } else { 'L' };
                write!(d, "{command}{} {} ", x + adjust.0, y + adjust.1).ok();
            }
            Segment::Cubic([x1, y1, x2, y2, x3, y3]) => {
                let (c1x, c1y) = device(x1, y1);
                let (c2x, c2y) = device(x2, y2);
                let (ex, ey) = device(x3, y3);
                let first = (c1x + adjust.0, c1y + adjust.1);
                adjust = snap(ex, ey);
                write!(d, "C{} {} {} {} {} {} ", first.0, first.1, c2x + adjust.0, c2y + adjust.1, ex + adjust.0, ey + adjust.1).ok();
            }
            Segment::Close => d.push_str("Z "),
        }
    }
    d
}

/// A color as SVG has it, and its opacity.
pub(crate) fn svg_color(color: Hsla) -> (String, f32) {
    let rgba = color.to_rgb();
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    (format!("#{:02X}{:02X}{:02X}", channel(rgba.r), channel(rgba.g), channel(rgba.b)), rgba.a.clamp(0., 1.))
}

fn svg_document(fill_d: &str, stroke_d: &str, width: i32, height: i32, paint: Paint, scale: f32) -> String {
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#);
    if let Some(fill) = paint.fill {
        let (fill, opacity) = svg_color(fill);
        write!(svg, r#"<path d="{fill_d}" fill="{fill}" fill-opacity="{opacity}"/>"#).ok();
    }
    if let Some(stroke) = paint.stroke {
        let (color, opacity) = svg_color(stroke.color);
        let cap = match stroke.cap {
            Cap::Butt => "butt",
            Cap::Round => "round",
            Cap::Square => "square",
        };
        let join = match stroke.join {
            Join::Miter => "miter",
            Join::Round => "round",
            Join::Bevel => "bevel",
        };
        let dash = stroke.dash.map(|[on, off]| format!(r#" stroke-dasharray="{} {}""#, on * scale, off * scale)).unwrap_or_default();
        write!(
            svg,
            r#"<path d="{stroke_d}" fill="none" stroke="{color}" stroke-opacity="{opacity}" stroke-width="{}" stroke-linecap="{cap}" stroke-linejoin="{join}" stroke-miterlimit="10"{dash}/>"#,
            stroke.width * scale
        )
        .ok();
    }
    svg.push_str("</svg>");
    svg
}

/// Rendered shapes by their SVG document.
#[derive(Default)]
struct ShapeCache(HashMap<String, Option<Arc<RenderImage>>>);

impl Global for ShapeCache {}

/// The most shapes kept; the cache starts over past it.
const CACHE_LIMIT: usize = 512;

/// What an SVG document draws, `width` by `height` pixels large, kept for the next time.
pub(crate) fn rasterize(svg: String, width: i32, height: i32, cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(image) = cx.default_global::<ShapeCache>().0.get(&svg) {
        return image.clone();
    }
    let factor = crate::icon::supersampling(width.max(height));
    let renderer = cx.svg_renderer();
    let size = SvgSize::ExactSize(gpui::size(DevicePixels(width * factor), DevicePixels(height * factor)));
    let image = renderer
        .parse_svg(svg.as_bytes())
        .and_then(|parsed| renderer.render_parsed(&parsed, size))
        .map_err(|error| log::warn!("cannot render a shape: {error}"))
        .ok()
        .and_then(|image| if factor > 1 { crate::icon::average_down(&image, factor) } else { Some(image) });
    let cache = cx.default_global::<ShapeCache>();
    if cache.0.len() >= CACHE_LIMIT {
        cache.0.clear();
    }
    cache.0.insert(svg, image.clone());
    image
}

/// `Graphics.drawLine` across or down with a `BasicStroke` of a width and the default hints, no antialiasing: half the stroke to all
/// sides of the points (its square caps), or at 1x of the middles of their pixels.
pub fn draw_line(from: Point<Pixels>, to: Point<Pixels>, stroke: f32, color: Hsla, clip: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let middle = if normalizes(scale) { 0.5 } else { 0. };
    let (before, after) = (middle - stroke / 2., middle + stroke / 2.);
    let edge = |v: Pixels, by: f32| px(filled_edge((f32::from(v) + by) * scale) / scale);
    let first = point(edge(from.x.min(to.x), before), edge(from.y.min(to.y), before));
    let last = point(edge(from.x.max(to.x), after), edge(from.y.max(to.y), after));
    window.paint_quad(gpui::fill(Bounds::from_corners(first, last).intersect(&clip), color));
}

/// `Graphics.drawPolyline` with the default stroke and hints, no antialiasing, for lines that turn by right angles: there a
/// mitered corner is where the two lines' square caps end. A pixel is painted if its middle is in a line, whose points are a
/// quarter of a pixel past the pixels' edges (Java2D rounds them to there without antialiasing).
pub fn draw_polyline(points: &[(f32, f32)], color: Hsla, clip: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let half = scale / 2.;
    let mut runs: Vec<(i32, i32, i32)> = Vec::new();
    for (from, to) in points.iter().zip(points.iter().skip(1)) {
        let device = |v: f32| (v * scale).floor() + 0.25;
        let (x0, y0, x1, y1) = (device(from.0), device(from.1), device(to.0), device(to.1));
        let length = (x1 - x0).hypot(y1 - y0);
        if length == 0. {
            continue;
        }
        let (ux, uy) = ((x1 - x0) / length, (y1 - y0) / length);
        let reach = half * (ux.abs() + uy.abs());
        for row in (y0.min(y1) - reach).floor() as i32..(y0.max(y1) + reach).ceil() as i32 {
            let y = row as f32 + 0.5 - y0;
            // Where the row's middle is between the line's sides and its ends: `slope * x + offset` within a range.
            let (mut start, mut end) = (f32::MIN, f32::MAX);
            for (slope, offset, least, most) in [(-uy, y * ux, -half, half), (ux, y * uy, -half, length + half)] {
                if slope.abs() < 1e-6 {
                    if offset < least || offset > most {
                        end = f32::MIN;
                    }
                    continue;
                }
                let (a, b) = ((least - offset) / slope, (most - offset) / slope);
                start = start.max(a.min(b));
                end = end.min(a.max(b));
            }
            let (first, last) = ((x0 + start - 0.5).ceil(), (x0 + end - 0.5).ceil());
            if start < end && first < last {
                runs.push((row, first as i32, last as i32));
            }
        }
    }
    runs.sort_unstable();
    let mut merged: Vec<(i32, i32, i32)> = Vec::with_capacity(runs.len());
    for (row, first, last) in runs {
        match merged.last_mut() {
            Some(run) if run.0 == row && first <= run.2 => run.2 = run.2.max(last),
            _ => merged.push((row, first, last)),
        }
    }
    for (row, first, last) in merged {
        let at = |v: i32| px(v as f32 / scale);
        let run = Bounds::from_corners(point(at(first), at(row)), point(at(last), at(row + 1))).intersect(&clip);
        window.paint_quad(gpui::fill(run, color));
    }
}

/// `Graphics.fillPolygon` with the default hints, no antialiasing, of a convex polygon: a pixel is painted if its middle is inside, with
/// the corners a quarter of a pixel past the pixels' edges.
pub fn fill_polygon(points: &[(f32, f32)], color: Hsla, clip: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    for (row, first, last) in polygon_rows(points, scale) {
        let at = |v: i32| px(v as f32 / scale);
        let run = Bounds::from_corners(point(at(first), at(row)), point(at(last), at(row + 1))).intersect(&clip);
        window.paint_quad(gpui::fill(run, color));
    }
}

/// The device pixels of a polygon: each row with its first one and the one after its last.
fn polygon_rows(points: &[(f32, f32)], scale: f32) -> Vec<(i32, i32, i32)> {
    let device = |v: f32| (v * scale).floor() + 0.25;
    let points: Vec<_> = points.iter().map(|&(x, y)| (device(x), device(y))).collect();
    let top = points.iter().map(|point| point.1).fold(f32::MAX, f32::min);
    let bottom = points.iter().map(|point| point.1).fold(f32::MIN, f32::max);
    let mut rows = Vec::new();
    for row in top.floor() as i32..bottom.ceil() as i32 {
        let middle = row as f32 + 0.5;
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (from, to) in points.iter().zip(points.iter().cycle().skip(1)) {
            if (from.1 <= middle) != (to.1 <= middle) {
                let x = from.0 + (middle - from.1) / (to.1 - from.1) * (to.0 - from.0);
                (left, right) = (left.min(x), right.max(x));
            }
        }
        let (first, last) = ((left - 0.5).ceil(), (right - 0.5).ceil());
        if first < last {
            rows.push((row, first as i32, last as i32));
        }
    }
    rows
}

/// `Graphics.drawRect` in the same way: its right and bottom lines go through the rectangle's far sides.
pub fn draw_rect(rectangle: Bounds<Pixels>, stroke: f32, color: Hsla, clip: Bounds<Pixels>, window: &mut Window) {
    if rectangle.size.width < px(0.) || rectangle.size.height < px(0.) {
        return;
    }
    let (near, far) = (rectangle.origin, rectangle.bottom_right());
    let (top_right, bottom_left) = (point(far.x, near.y), point(near.x, far.y));
    for (from, to) in [(near, top_right), (near, bottom_left), (top_right, far), (bottom_left, far)] {
        draw_line(from, to, stroke, color, clip, window);
    }
}

/// `UIUtil.drawDottedRectangle`: every other pixel around a rectangle from its first to its last ones, for a frame in `color`.
pub fn dotted_rectangle(bounds: gpui::Bounds<Pixels>, color: gpui::Hsla, window: &mut Window) {
    let start = bounds.origin.map(|at| f32::from(at).round() as i32);
    let end = (start.x + f32::from(bounds.size.width) as i32 - 1, start.y + f32::from(bounds.size.height) as i32 - 1);
    for (x, y) in dots((start.x, start.y), end) {
        let dot = gpui::Bounds::new(gpui::point(px(x as f32), px(y as f32)), gpui::size(px(1.), px(1.)));
        window.paint_quad(gpui::fill(dot, color));
    }
}

/// The dots, on from one side to the next as far as each goes.
fn dots((x, y): (i32, i32), (x1, y1): (i32, i32)) -> Vec<(i32, i32)> {
    let mut dots = vec![];
    // Where the next side starts, a pixel nearer if the last dot was right at the corner's neighbor.
    let step = |at: i32, past: i32| if at == past { 1 } else { 2 };
    let mut at = x;
    while at <= x1 {
        dots.push((at, y));
        at += 2;
    }
    at = y + step(at, x1 + 1);
    while at <= y1 {
        dots.push((x1, at));
        at += 2;
    }
    at = x1 - step(at, y1 + 1);
    while at >= x {
        dots.push((at, y1));
        at -= 2;
    }
    at = y1 - step(at, x - 1);
    while at >= y {
        dots.push((x, at));
        at -= 2;
    }
    dots
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygons_have_the_pixels_whose_middles_are_inside() {
        // A tab's arrow head, three pixels high to each side.
        let rows = polygon_rows(&[(0., 6.), (0., 0.), (3., 3.)], 1.);
        assert_eq!(
            rows,
            [(0, 0, 0), (1, 0, 1), (2, 0, 2), (3, 0, 3), (4, 0, 2), (5, 0, 1)].into_iter().filter(|r| r.1 < r.2).collect::<Vec<_>>()
        );
    }

    #[test]
    fn gradients_have_their_colors_where_java_has_them() {
        assert_eq!(gradient_stop((0., 4.), (8., 16.), (0., 1.)), 0.25);
        assert_eq!(gradient_stop((8., 0.), (8., 16.), (1., 0.)), 1.);
        assert_eq!(gradient_angle((8., 16.), (1., 0.)), 90.);
        // A square's corner is farther from its center than its side.
        assert_eq!(gradient_stop((8., 8.), (16., 16.), (1., 1.)), 0.5);
        assert!((gradient_stop((16., 16.), (16., 16.), (1., 1.)) - (0.5 + 0.5_f32.sqrt())).abs() < 1e-5);
        assert_eq!(gradient_angle((16., 16.), (1., -1.)), 45.);
        // What the shaders make of the angle is the direction again.
        let angle = (gradient_angle((40., 10.), (4., 1.)) - 90.).to_radians();
        assert!(((angle.sin() * 10. / 40.) / angle.cos() - 0.25).abs() < 1e-5);
    }

    #[test]
    fn points_snap_to_their_pixels_centers() {
        assert_eq!((filled_edge(229.6), filled_edge(260.8)), (229., 261.));
        assert_eq!(normalize(420.), 420.5);
        assert_eq!(normalize(45.5), 45.5);
        assert_eq!(normalize(45.8), 45.5);
    }

    #[test]
    fn curve_control_points_move_with_their_ends() {
        let d = path_data(&[Segment::Move(1., 1.), Segment::Cubic([2., 1., 3., 2., 3., 3.])], 1., (0., 0.), true);
        assert_eq!(d, "M1.5 1.5 C2.5 1.5 3.5 2.5 3.5 3.5 ");
    }
}
