// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/ui/ColorUtil.java
// - platform/util/ui/src/com/intellij/ui/MixedColorProducer.java
// - platform/util/ui/src/com/intellij/ui/JBColor.java (GRAY)
// - platform/platform-api/src/com/intellij/ui/Grayer.java

//! Arithmetic on colors: contrast, mixing, blending and conversions (`ColorUtil`, `MixedColorProducer`).

use gpui::{Hsla, Rgba};
use jolt_theme::Color;

/// `JBColor.GRAY`, the same in all themes.
pub fn gray() -> Hsla {
    gpui::rgb(0x808080).into()
}

/// `JBColor.BLUE`.
pub fn blue(theme: &crate::Theme) -> Hsla {
    gpui::rgb(if theme.is_dark() { 0x589DF6 } else { 0x0000FF }).into()
}

/// What the theme's gray filter makes of a color in a disabled icon (`UIUtil.getGrayFilter`).
pub fn grayed(color: Hsla, theme: &crate::Theme) -> Hsla {
    filtered(color, &theme.gray_filter())
}

/// The color of a text in a component that draws itself grayed (`Grayer.setTextColor`).
pub fn grayed_text(color: Hsla, theme: &crate::Theme) -> Hsla {
    filtered(color, &theme.text_gray_filter())
}

fn filtered(color: Hsla, filter: &jolt_icons::GrayFilter) -> Hsla {
    let own = Rgba::from(color);
    let [r, g, b, a] = [own.r, own.g, own.b, own.a].map(|part| (part * 255.).round() as u8);
    let gray = filter.filter(Color::rgba(r, g, b, a));
    let [r, g, b, a] = [gray.r, gray.g, gray.b, gray.a].map(|part| f32::from(part) / 255.);
    Rgba { r, g, b, a }.into()
}

/// The color as a gray between its strongest and its weakest part (`IconUtil.desaturate`).
pub fn desaturated(color: Hsla) -> Hsla {
    let own = Rgba::from(color);
    let [r, g, b] = channels(color);
    let gray = f32::from(jolt_icons::gray_of(r, g, b)) / 255.;
    Rgba { r: gray, g: gray, b: gray, a: own.a }.into()
}

/// `ColorUtil.isDark`, by the color's luminance.
pub fn is_dark(color: Hsla) -> bool {
    let [r, g, b] = channels(color);
    contrast(Color::rgb(r, g, b), Color::BLACK) < 4.5
}

/// WCAG's relative luminance (`ColorUtil.getLuminance`).
fn luminance(color: Color) -> f64 {
    let linear = |channel: u8| {
        let value = f64::from(channel) / 255.;
        if value <= 0.03928 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    linear(color.r) * 0.2126 + linear(color.g) * 0.7152 + linear(color.b) * 0.0722
}

/// WCAG's contrast ratio, from 1 to 21 (`ColorUtil.getContrast`).
pub fn contrast(one: Color, other: Color) -> f64 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// ColorUtil.blendColorsInRgb blends squared byte values and returns an opaque color.
pub fn blend_colors_in_rgb(background: Hsla, foreground: Hsla, value: f64) -> Hsla {
    let (a, b) = (background.to_rgb(), foreground.to_rgb());
    let channel = |x: f32, y: f32| {
        let x = (f64::from(x) * 255.).round();
        let y = (f64::from(y) * 255.).round();
        (x * x * (1. - value) + y * y * value).sqrt().round().clamp(0., 255.) as f32 / 255.
    };
    Rgba { r: channel(a.r, b.r), g: channel(a.g, b.g), b: channel(a.b, b.b), a: 1. }.into()
}

/// A color's hue, saturation and brightness, each from 0 to 1 (`Color.RGBtoHSB`): gray has the hue 0.
pub fn rgb_to_hsb(color: Color) -> [f32; 3] {
    let channels = [color.r, color.g, color.b];
    let [r, g, b] = channels.map(f32::from);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let saturation = if most > 0. { (most - least) / most } else { 0. };
    if saturation == 0. {
        return [0., 0., most / 255.];
    }
    // How far each channel is from the most, a sixth of the circle for each pair.
    let [r, g, b] = [r, g, b].map(|channel| (most - channel) / (most - least));
    let sixths = if r == 0. {
        b - g
    } else if g == 0. {
        2. + r - b
    } else {
        4. + g - r
    };
    let hue = sixths / 6.;
    [if hue < 0. { hue + 1. } else { hue }, saturation, most / 255.]
}

/// The opaque color of a hue, a saturation and a brightness (`Color.HSBtoRGB`).
pub fn hsb_to_rgb(hue: f32, saturation: f32, brightness: f32) -> Color {
    let channel = |value: f32| (value * 255. + 0.5) as u8;
    let sixths = (hue - hue.floor()) * 6.;
    let part = sixths - sixths.floor();
    let most = channel(brightness);
    let least = channel(brightness * (1. - saturation));
    let falling = channel(brightness * (1. - saturation * part));
    let rising = channel(brightness * (1. - saturation * (1. - part)));
    match sixths as u8 {
        _ if saturation == 0. => Color::rgb(most, most, most),
        0 => Color::rgb(most, rising, least),
        1 => Color::rgb(falling, most, least),
        2 => Color::rgb(least, most, rising),
        3 => Color::rgb(least, falling, most),
        4 => Color::rgb(rising, least, most),
        _ => Color::rgb(most, least, falling),
    }
}

/// A color's channels as bytes, red, green, blue and alpha (`Color.getRGB`).
fn bytes(color: Hsla) -> [i32; 4] {
    let rgba = color.to_rgb();
    [rgba.r, rgba.g, rgba.b, rgba.a].map(|v| (v * 255.).round().clamp(0., 255.) as i32)
}

/// A color's red, green and blue.
pub fn channels(color: Hsla) -> [u8; 3] {
    let [r, g, b, _] = bytes(color);
    [r as u8, g as u8, b as u8]
}

/// `ColorUtil.shift`, and with a factor of 0.7 `Color.darker`: each channel times a factor, cut to a byte.
pub fn shift(color: Hsla, factor: f64) -> Hsla {
    let [r, g, b, a] = bytes(color);
    let channel = |value: i32| (f64::from(value) * factor).min(255.) as i32;
    from_bytes([channel(r), channel(g), channel(b), a])
}

/// `Color.brighter`, which makes gray of black.
pub fn brighter(color: Hsla) -> Hsla {
    const FACTOR: f64 = 0.7;
    const LEAST: i32 = 3;
    let [r, g, b, a] = bytes(color);
    if [r, g, b] == [0; 3] {
        return from_bytes([LEAST, LEAST, LEAST, a]);
    }
    let channel = |value: i32| {
        let value = if (1..LEAST).contains(&value) { LEAST } else { value };
        (f64::from(value) / FACTOR).min(255.) as i32
    };
    from_bytes([channel(r), channel(g), channel(b), a])
}

fn from_bytes([r, g, b, a]: [i32; 4]) -> Hsla {
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a: a as f32 / 255. }.into()
}

/// A color's channels in Apple's "Generic RGB", as macOS has them in RTF (`RtfTransferableData.getAdjustedColorComponents`);
/// elsewhere just its own.
#[cfg(target_os = "macos")]
pub fn generic_rgb(color: Color) -> [u8; 3] {
    use objc2_core_graphics::{CGColor, CGColorRenderingIntent, CGColorSpace, kCGColorSpaceGenericRGB, kCGColorSpaceSRGB};
    let own = [color.r, color.g, color.b];
    let [r, g, b] = own.map(|channel| f64::from(channel) / 255.);
    let components = [r, g, b, 1.];
    // SAFETY: both spaces have three channels and the alpha, which are read from the live color.
    unsafe {
        let from = CGColorSpace::with_name(Some(kCGColorSpaceSRGB));
        let to = CGColorSpace::with_name(Some(kCGColorSpaceGenericRGB));
        let color = CGColor::new(from.as_deref(), components.as_ptr());
        let color = CGColor::new_copy_by_matching_to_color_space(
            to.as_deref(),
            CGColorRenderingIntent::RenderingIntentDefault,
            color.as_deref(),
            None,
        );
        let Some(color) = color.filter(|color| CGColor::number_of_components(Some(color)) == 4) else { return own };
        let channels = std::slice::from_raw_parts(CGColor::components(Some(&color)), 3);
        [0, 1, 2].map(|index| (channels[index] * 255. + 0.5) as u8)
    }
}

#[cfg(not(target_os = "macos"))]
pub fn generic_rgb(color: Color) -> [u8; 3] {
    [color.r, color.g, color.b]
}

/// `ColorUtil.mix` (`MixedColorProducer.produce`): each channel `balance` of the way from
/// `first` to `second`, rounded.
pub fn mix(first: Hsla, second: Hsla, balance: f64) -> Hsla {
    if balance <= 0. {
        return first;
    }
    if balance >= 1. {
        return second;
    }
    let (a, b) = (bytes(first), bytes(second));
    let channel = |i: usize| if a[i] == b[i] { a[i] } else { a[i] + (balance * f64::from(b[i] - a[i])).round() as i32 };
    from_bytes([channel(0), channel(1), channel(2), channel(3)])
}

/// `ColorUtil.alphaBlending`: `foreground` over `background`, in integer arithmetic.
pub fn alpha_blending(foreground: Hsla, background: Hsla) -> Hsla {
    from_bytes(blend(bytes(foreground), bytes(background)))
}

/// [`alpha_blending`] of a scheme's colors.
pub fn over(foreground: Color, background: Color) -> Color {
    let channels = |color: Color| [color.r, color.g, color.b, color.a].map(i32::from);
    let [r, g, b, a] = blend(channels(foreground), channels(background)).map(|channel| channel as u8);
    Color::rgba(r, g, b, a)
}

fn blend(f: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let component = |fc: i32, fa: i32, bc: i32, ba: i32| {
        let denominator = 255 * 255 - (255 - fa) * (255 - ba);
        if denominator == 0 { 0 } else { (255 * fa * fc + (255 - fa) * ba * bc) / denominator }
    };
    [
        component(f[0], f[3], b[0], b[3]),
        component(f[1], f[3], b[1], b[3]),
        component(f[2], f[3], b[2], b[3]),
        (255 * 255 - (255 - b[3]) * (255 - f[3])) / 255,
    ]
}

/// `Color.RGBtoHSB`: hue, saturation and brightness.
fn to_hsb(color: Hsla) -> [f32; 3] {
    let [r, g, b, _] = bytes(color).map(|v| v as f32);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max == min {
        return [0., 0., max / 255.];
    }
    let part = |v: f32| (max - v) / (max - min);
    let hue = if r == max {
        part(b) - part(g)
    } else if g == max {
        2. + part(r) - part(b)
    } else {
        4. + part(g) - part(r)
    } / 6.;
    [hue.rem_euclid(1.), (max - min) / max, max / 255.]
}

/// `Color.getHSBColor`.
fn from_hsb([hue, saturation, brightness]: [f32; 3]) -> Hsla {
    let sector = hue.rem_euclid(1.) * 6.;
    let f = sector.fract();
    let p = brightness * (1. - saturation);
    let q = brightness * (1. - saturation * f);
    let t = brightness * (1. - saturation * (1. - f));
    let (r, g, b) = match sector as i32 {
        0 => (brightness, t, p),
        1 => (q, brightness, p),
        2 => (p, brightness, t),
        3 => (p, q, brightness),
        4 => (t, p, brightness),
        _ => (brightness, p, q),
    };
    from_bytes([r, g, b, 1.].map(|v| (v * 255. + 0.5) as i32))
}

/// `ColorUtil.tuneSaturationEspeciallyGrey` for one step: a color's saturation times `factor`; black and
/// white tones, which have none, become greyer.
pub fn tune_saturation_especially_grey(color: Hsla, factor: f32) -> Hsla {
    let [r, g, b, _] = bytes(color);
    let mut hsb = to_hsb(color);
    if r == g && g == b {
        let shift = match g {
            ..=64 => 1. - factor,
            192.. => factor - 1.,
            _ => return color,
        };
        hsb[2] = (hsb[2] + shift / 1.5).clamp(0., 1.);
    } else {
        hsb[1] = (hsb[1] * factor).clamp(0., 1.);
    }
    from_hsb(hsb)
}

/// `foreground` over `background` at `opacity` percent, rounded down
/// (`JBHtmlPaneStyleSheetRulesProvider.mixColors`).
pub fn mix_percent(background: Hsla, foreground: Hsla, opacity: i32) -> Hsla {
    let opacity = opacity.clamp(0, 100);
    let (a, b) = (bytes(background), bytes(foreground));
    let channel = |i: usize| ((100 - opacity) * a[i] + opacity * b[i]) / 100;
    from_bytes([channel(0), channel(1), channel(2), 255])
}

/// `ColorUtil.dimmer`: each channel four fifths of the way from white.
pub fn dimmer(color: Hsla) -> Hsla {
    let rgb = color.to_rgb();
    let channel = |value: f32| value * 0.8 + 0.2;
    Rgba { r: channel(rgb.r), g: channel(rgb.g), b: channel(rgb.b), a: 1. }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturation_is_tuned_as_java_does() {
        let color = |rgb: u32| Hsla::from(gpui::rgb(rgb));
        let tuned = |rgb| u32::from(tune_saturation_especially_grey(color(rgb), 0.65).to_rgb()) >> 8;
        assert_eq!(tuned(0xFF0000), 0xFF5959);
        assert_eq!(tuned(0x000000), 0x3C3C3C);
        assert_eq!(tuned(0x808080), 0x808080);
        assert_eq!(tuned(0xFFFFFF), 0xC4C4C4);
        assert_eq!(u32::from(mix_percent(color(0x27282B), color(0x73767C), 26).to_rgb()) >> 8, 0x3A3C40);
    }

    #[test]
    fn blend_rounds_the_root_mean_square_per_channel_and_discards_alpha() {
        let a = gpui::rgba(0xff000000).into();
        let b = gpui::rgba(0x00ff0000).into();
        let result = blend_colors_in_rgb(a, b, 0.5);
        assert_eq!(u32::from(result.to_rgb()), 0xb4b400ff);
    }

    #[test]
    fn mix_and_alpha_blending_round_as_java_does() {
        let black = gpui::rgba(0x000000ff).into();
        let white = gpui::rgba(0xffffffff).into();
        assert_eq!(u32::from(mix(black, white, 0.5).to_rgb()), 0x808080ff);
        // Islands Dark's `DIFF_LINE_NUMBERS_COLOR` over a fill.
        let number = gpui::rgba(0xffffff3b).into();
        let fill = gpui::rgba(0x25323eff).into();
        assert_eq!(u32::from(alpha_blending(number, fill).to_rgb()), 0x57616aff);
    }
}
