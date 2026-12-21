// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/ui/ColorUtil.java
// - platform/util/ui/src/com/intellij/ui/MixedColorProducer.java

use gpui::{Hsla, Rgba};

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

/// A color's channels as bytes, red, green, blue and alpha (`Color.getRGB`).
fn bytes(color: Hsla) -> [i32; 4] {
    let rgba = color.to_rgb();
    [rgba.r, rgba.g, rgba.b, rgba.a].map(|v| (v * 255.).round().clamp(0., 255.) as i32)
}

fn from_bytes([r, g, b, a]: [i32; 4]) -> Hsla {
    Rgba { r: r as f32 / 255., g: g as f32 / 255., b: b as f32 / 255., a: a as f32 / 255. }.into()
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
    let (f, b) = (bytes(foreground), bytes(background));
    let component = |fc: i32, fa: i32, bc: i32, ba: i32| {
        let denominator = 255 * 255 - (255 - fa) * (255 - ba);
        if denominator == 0 { 0 } else { (255 * fa * fc + (255 - fa) * ba * bc) / denominator }
    };
    from_bytes([
        component(f[0], f[3], b[0], b[3]),
        component(f[1], f[3], b[1], b[3]),
        component(f[2], f[3], b[2], b[3]),
        (255 * 255 - (255 - b[3]) * (255 - f[3])) / 255,
    ])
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
