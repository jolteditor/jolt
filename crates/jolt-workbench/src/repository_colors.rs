// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/platform/vcs/impl/shared/ui/RepositoryColorsApi.kt
// - platform/vcs-impl/shared/src/com/intellij/platform/vcs/impl/shared/ui/RepositoryColorStripe.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/VcsLogColorManagerFactory.kt

//! The colors that tell repositories, or the paths a file had, apart, and the stripe that shows them.

use gpui::{Hsla, Styled as _, div, px, rgb};
use jolt_ui::Theme;
use jolt_ui::color_util::{channels, hsb_to_rgb, mix, rgb_to_hsb};

/// `RepositoryColors.NEW_UI_REPOSITORY_COLORS`, in light and in dark themes.
const COLORS: [(u32, u32); 14] = [
    (0xFF6285, 0x865762),
    (0x89C398, 0x436946),
    (0x6D5FF3, 0x5B53AF),
    (0xF2B181, 0x825845),
    (0x32E0D9, 0x389895),
    (0xFED277, 0x826A41),
    (0xF95CFF, 0x88458A),
    (0xBE906D, 0x947259),
    (0x4FF2B7, 0x178E63),
    (0xA177F4, 0x583D7A),
    (0x3FB3B8, 0x227985),
    (0xB979B9, 0x875887),
    (0xECCA88, 0x8C7B58),
    (0xC9CCD6, 0x5A5D6B),
];

/// `VcsLogColorManagerFactory.NEW_UI_ROOT_COLORS_OPENED_STATE`: behind the names.
const OPENED_COLORS: [(u32, u32); 14] = [
    (0xFFE3EA, 0x603239),
    (0xE3F7E7, 0x375239),
    (0xE3E1F7, 0x383275),
    (0xFFEFE3, 0x614438),
    (0xD5ECEB, 0x1D4D4A),
    (0xFFF5DB, 0x5E4D33),
    (0xFEE4FF, 0x562B58),
    (0xE8E2DD, 0x624E3F),
    (0xD5F2E8, 0x0D573C),
    (0xEFE5FF, 0x3B3147),
    (0xDAF4F5, 0x204145),
    (0xECE0EC, 0x503250),
    (0xFDF0D7, 0x594D36),
    (0xEBECF0, 0x494B57),
];

/// The color of the one at `index` of `count`; `is_opened` where a name shows on it (`generateColorFor`).
pub(crate) fn color(index: usize, count: usize, is_opened: bool, theme: &Theme) -> Hsla {
    let colors = if is_opened { &OPENED_COLORS } else { &COLORS };
    let is_dark = theme.is_dark();
    let of_palette = |index: usize| -> Hsla {
        let (light, dark) = colors[index % colors.len()];
        rgb(if is_dark { dark } else { light }).into()
    };
    if index < colors.len() {
        return of_palette(index);
    }
    let rounds = (count / colors.len()).max(1);
    let balance = (index / colors.len()) as f64 / rounds as f64;
    let tones = ((balance - 0.5).abs() * 2. * rounds as f64 + 1.) as i32;
    let mixed = mix(of_palette(index), of_palette(index + 1), balance);
    if is_dark { with_brightness(mixed, 2 * tones, 1.1) } else { with_brightness(mixed, tones, 1. / 1.1) }
}

/// `ColorUtil.hackBrightness`.
fn with_brightness(color: Hsla, times: i32, factor: f32) -> Hsla {
    let [r, g, b] = channels(color);
    let [hue, saturation, brightness] = rgb_to_hsb(jolt_theme::Color::rgb(r, g, b));
    let brightness = (0..times).fold(brightness, |brightness, _| (brightness * factor).clamp(0., 1.));
    jolt_ui::hsla(hsb_to_rgb(hue, saturation, brightness))
}

/// `RepositoryColorStripe`: the stripe's place in its row.
pub(crate) const LEFT_GAP: f32 = 2.;
const WIDTH: f32 = 4.;
const ARC: f32 = 4.;
const BOTTOM_GAP: f32 = 2.;

/// A row's part of the stripe (`RepositoryColorStripe.paintSegment`), joined with the row above and the one below where they have
/// the same color; as wide as a stripe is, or `width`.
pub(crate) fn stripe(color: Hsla, width: Option<f32>, joins_above: bool, joins_below: bool) -> gpui::Div {
    let mut stripe = div().absolute().left(px(LEFT_GAP)).top_0().w(px(width.unwrap_or(WIDTH))).bg(color);
    if !joins_above {
        stripe = stripe.rounded_t(px(ARC / 2.));
    }
    if joins_below { stripe.bottom_0() } else { stripe.bottom(px(BOTTOM_GAP)).rounded_b(px(ARC / 2.)) }
}
