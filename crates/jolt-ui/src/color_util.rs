// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/util/ui/src/com/intellij/ui/ColorUtil.java.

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
}
