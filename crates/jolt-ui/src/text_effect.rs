// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/paint/EffectPainter2D.java.

//! Lines under and through text (`EffectPainter2D`), placed by the font's metrics
//! (`ide.text.effect.new.metrics`).

use gpui::{App, Bounds, FontWeight, Hsla, Pixels, SharedString, Window, fill, point, px, size};

use crate::FontMetrics;
use jolt_theme::EffectType;

use crate::java2d::{self, Paint, Segment, Stroke, StrokeControl};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    LineUnderscore,
    BoldLineUnderscore,
    WaveUnderscore,
    BoldDottedUnderscore,
    StrikeThrough,
}

impl Effect {
    /// `None` for one that isn't a line.
    pub fn of(effect_type: EffectType) -> Option<Self> {
        Some(match effect_type {
            EffectType::LineUnderscore => Self::LineUnderscore,
            EffectType::BoldLineUnderscore => Self::BoldLineUnderscore,
            EffectType::WaveUnderscore => Self::WaveUnderscore,
            EffectType::BoldDottedLine => Self::BoldDottedUnderscore,
            EffectType::Strikeout => Self::StrikeThrough,
            EffectType::Boxed | EffectType::Faded => return None,
        })
    }
}

/// The text's font and the space under its baseline.
#[derive(Clone, Copy)]
pub struct Metrics<'a> {
    pub family: &'a SharedString,
    pub font_size: Pixels,
    pub font: FontMetrics,
    pub descent: f32,
}

/// `UISettings.getDefFontSize`.
const DEFAULT_FONT_SIZE: f32 = if cfg!(target_os = "macos") { 13. } else { 12. };
/// `JBUIScale.DEF_SYSTEM_FONT_SIZE`.
const SYSTEM_FONT_SIZE: f32 = 12.;
/// `Cached.WAVE_UNDERSCORE.THIN_STROKE`.
const THIN_STROKE: f32 = 0.7;

/// `maybeScaleFontMetricsThickness`.
fn scaled_thickness(thickness: f32, font_size: f32) -> f32 {
    let mut scale = font_size / SYSTEM_FONT_SIZE;
    let normalized = font_size / DEFAULT_FONT_SIZE;
    if normalized > 1. {
        scale *= 1. / (normalized * normalized + 1.) + 0.5;
    }
    thickness.max(scale)
}

/// `paintUnderline`: the line's offset below the baseline and its thickness, on the screen's pixels
/// at `scale`.
fn underline(effect: Effect, metrics: Metrics, scale: f32) -> (f32, f32) {
    let font_size = f32::from(metrics.font_size);
    let device = 1. / scale;
    // A wave in a font no larger than the default is rounded up.
    let up = effect == Effect::WaveUnderscore && font_size / DEFAULT_FONT_SIZE <= 1.;
    let align = |value: f32| if up { (value * scale).ceil() } else { (value * scale).floor() } / scale;
    let (offset, thickness) = crate::fonts::underline_metrics(metrics.family, FontWeight::NORMAL)
        .map_or((device, 1.), |(offset, thickness)| (offset * font_size, thickness * font_size));
    let times = match effect {
        Effect::LineUnderscore | Effect::StrikeThrough => 1.,
        Effect::BoldLineUnderscore | Effect::BoldDottedUnderscore => 2.,
        Effect::WaveUnderscore => 3.,
    };
    let thickness = align(times * scaled_thickness(thickness, font_size)).max(device);
    let offset = (metrics.descent - thickness).min(offset.max(device));
    if offset < device {
        let offset = if metrics.descent > 3. * device { device } else { 0. };
        (offset, align(thickness.min(metrics.descent - offset)))
    } else {
        (align(offset), thickness)
    }
}

/// Paints `effect` from `left` to `right`, relative to `origin`, for text whose baseline is at
/// `baseline`. A pattern starts at `origin`, not at `left`, so that it goes on from one part of a
/// line to the next.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    effect: Effect,
    origin: f32,
    left: f32,
    right: f32,
    baseline: f32,
    color: Hsla,
    metrics: Metrics,
    window: &mut Window,
    cx: &mut App,
) {
    if right <= left || metrics.descent <= 0. {
        return;
    }
    let scale = window.scale_factor();
    let area = |y: f32, height: f32| Bounds::new(point(px(origin + left), px(y)), size(px(right - left), px(height)));
    match effect {
        Effect::StrikeThrough => {
            let (offset, thickness) = metrics.font.strikeout(metrics.family, metrics.font_size, scale);
            window.paint_quad(fill(area(baseline - offset, thickness), color));
        }
        Effect::LineUnderscore | Effect::BoldLineUnderscore => {
            let (offset, thickness) = underline(effect, metrics, scale);
            window.paint_quad(fill(area(baseline + offset, thickness), color));
        }
        Effect::BoldDottedUnderscore => {
            // `Cached.BOLD_DOTTED_UNDERSCORE`: dots as wide as they are high, as far apart.
            let (offset, dot) = underline(effect, metrics, scale);
            let first = (left / (2. * dot)).floor() as i32;
            let last = (right / (2. * dot)).ceil() as i32;
            let clip = area(baseline + offset, dot);
            window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                for index in first..last {
                    let x = origin + index as f32 * 2. * dot;
                    let radius = if dot <= 2. && scale <= 1. { 0. } else { dot / 2. };
                    window.paint_quad(
                        fill(Bounds::new(point(px(x), px(baseline + offset)), size(px(dot), px(dot))), color).corner_radii(px(radius)),
                    );
                }
            });
        }
        Effect::WaveUnderscore => {
            let (offset, height) = underline(effect, metrics, scale);
            let y = baseline + offset;
            let wave = Wave::new(height, scale);
            // `Cached.paint` repeats an image of the wave, which starts over in each.
            let mut start = left;
            while start < right {
                let image = (start / wave.image).floor() * wave.image;
                let end = right.min(image + wave.image);
                let path = wave.path(origin + image, y, start - image, end - image);
                let clip = Bounds::new(point(px(origin + start), px(y)), size(px(end - start), px(height)));
                // `HiDPIScaledGraphics` sets up `GraphicsUtil.setupAAPainting`.
                let paint = Paint { fill: None, stroke: Some(Stroke::new(color, wave.stroke)), normalize: StrokeControl::Normalize };
                java2d::paint_path(&path, paint, clip, window, cx);
                start = end;
            }
        }
    }
}

/// `Cached.WAVE_UNDERSCORE`: a wave in a line `height` high.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wave {
    period: f32,
    upper: f32,
    lower: f32,
    stroke: f32,
    curved: bool,
    /// How wide its image is (`createImage`).
    image: f32,
}

impl Wave {
    fn new(height: f32, scale: f32) -> Self {
        let period = (height - 1.).max(1.);
        let (mut lower, mut stroke) = (height - 1., 1.);
        let mut upper = lower - period;
        if height > 3. {
            stroke = height / 3.;
            if stroke > 1. {
                let fix = (stroke - 1.) / 2.;
                lower -= fix;
                upper += fix;
            }
        }
        // `paintImage` moves the wave down in a HiDPI screen's image (`HiDPIScaledGraphics`).
        if scale > 1. {
            lower += 0.5;
            upper += 0.5;
        }
        let curved = height + 2. >= 6.;
        Self { period, upper, lower, stroke: if curved { stroke } else { THIN_STROKE }, curved, image: ((period as i32) << 8) as f32 }
    }

    /// The part of an image's wave that reaches from `from` to `to`, the image at `x`, `y`.
    fn path(self, x: f32, y: f32, from: f32, to: f32) -> Vec<Segment> {
        let Self { period, upper, lower, .. } = self;
        let cycle = 2. * period;
        let first = ((from / cycle).floor() - 1.).max(0.) as i32;
        let last = (to / cycle).ceil() as i32 + 1;
        let at = |dx: f32, dy: f32| (x + dx, y + dy);
        let start = at(first as f32 * cycle, lower);
        let mut path = vec![Segment::Move(start.0, start.1)];
        for index in first..last {
            let dx = index as f32 * cycle;
            if self.curved {
                let (step, center) = (period / 2., (upper + lower) / 2.);
                let points = [(0., lower), (step, center), (2. * step, upper), (3. * step, center), (4. * step, lower)];
                for (part, control) in [lower, upper, upper, lower].into_iter().enumerate() {
                    let (a, b) = (points[part], points[part + 1]);
                    let control = at(dx + (part as f32 + 0.5) * step, control);
                    path.push(java2d::quad(at(dx + a.0, a.1), control, at(dx + b.0, b.1)));
                }
            } else {
                for (dx, dy) in [(dx + period, upper), (dx + cycle, lower)] {
                    let (x, y) = at(dx, dy);
                    path.push(Segment::Line(x, y));
                }
            }
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waves_are_as_high_as_their_line() {
        // The editor's 13 point font at 2x: a thin zigzag.
        let wave = Wave::new(3.5, 2.);
        assert_eq!((wave.period, wave.stroke, wave.curved, wave.image), (2.5, THIN_STROKE, false, 512.));
        assert!((wave.upper - 0.5833).abs() < 1e-3 && (wave.lower - 2.9167).abs() < 1e-3);
        // A larger font's is thicker and round.
        let wave = Wave::new(6., 1.);
        assert_eq!((wave.period, wave.stroke, wave.curved, wave.image), (5., 2., true, 1280.));
        assert_eq!((wave.upper, wave.lower), (0.5, 4.5));
    }

    #[test]
    fn a_wave_goes_on_where_another_part_ended() {
        let wave = Wave::new(3.5, 2.);
        let whole = wave.path(0., 0., 0., 100.);
        let part = wave.path(0., 0., 50., 100.);
        assert!(whole.ends_with(&part[1..]));
    }
}
