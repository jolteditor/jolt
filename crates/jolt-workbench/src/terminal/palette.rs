// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/terminal/src/com/intellij/terminal/TerminalColorPalette.kt
// - plugins/terminal/src/org/jetbrains/plugins/terminal/block/ui/TerminalUi.kt (defaultBackground, defaultForeground)
// - plugins/terminal/src/org/jetbrains/plugins/terminal/block/ui/TerminalUiUtils.kt (toTextAttributes, ensureContrastRatio)

//! The colors of a terminal, from the editor's color scheme.

use gpui::{Hsla, Rgba};
use jolt_terminal::{CellStyle, Color, Colors, Rgb};
use jolt_theme::EditorColorsScheme;

/// `BlockTerminalColors.KEYS`.
const KEYS: [&str; 16] = [
    "BLOCK_TERMINAL_BLACK",
    "BLOCK_TERMINAL_RED",
    "BLOCK_TERMINAL_GREEN",
    "BLOCK_TERMINAL_YELLOW",
    "BLOCK_TERMINAL_BLUE",
    "BLOCK_TERMINAL_MAGENTA",
    "BLOCK_TERMINAL_CYAN",
    "BLOCK_TERMINAL_WHITE",
    "BLOCK_TERMINAL_BLACK_BRIGHT",
    "BLOCK_TERMINAL_RED_BRIGHT",
    "BLOCK_TERMINAL_GREEN_BRIGHT",
    "BLOCK_TERMINAL_YELLOW_BRIGHT",
    "BLOCK_TERMINAL_BLUE_BRIGHT",
    "BLOCK_TERMINAL_MAGENTA_BRIGHT",
    "BLOCK_TERMINAL_CYAN_BRIGHT",
    "BLOCK_TERMINAL_WHITE_BRIGHT",
];

/// `TerminalContrastRatio.DEFAULT_VALUE`.
const CONTRAST: f32 = 4.5;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    /// Each as a foreground and as a background.
    ansi: [(Rgb, Rgb); 16],
    is_dark: bool,
}

/// The colors of a cell, without a background if it is the terminal's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CellColors {
    pub foreground: Rgb,
    pub background: Option<Rgb>,
}

fn rgb(color: jolt_theme::Color) -> Rgb {
    Rgb(color.r, color.g, color.b)
}

pub(super) fn hsla(Rgb(red, green, blue): Rgb) -> Hsla {
    let part = |part: u8| f32::from(part) / 255.;
    Rgba { r: part(red), g: part(green), b: part(blue), a: 1. }.into()
}

impl Palette {
    pub fn new(scheme: &EditorColorsScheme, is_dark: bool) -> Self {
        let background = scheme.color("BLOCK_TERMINAL_DEFAULT_BACKGROUND").or_else(|| scheme.color("CONSOLE_BACKGROUND_KEY"));
        let background = rgb(background.unwrap_or(scheme.default_background()));
        let foreground = scheme.color("BLOCK_TERMINAL_DEFAULT_FOREGROUND");
        let foreground = foreground.or_else(|| scheme.attributes_or_fallback("CONSOLE_NORMAL_OUTPUT")?.foreground);
        let foreground = rgb(foreground.unwrap_or(scheme.default_foreground()));
        let ansi = KEYS.map(|key| {
            let attributes = scheme.attributes_or_fallback(key);
            let own = attributes.and_then(|attributes| attributes.foreground);
            let behind = attributes.and_then(|attributes| attributes.background);
            (own.or(behind).map_or(foreground, rgb), behind.or(own).map_or(background, rgb))
        });
        Self { foreground, background, ansi, is_dark }
    }

    pub fn colors(&self) -> Colors {
        let Self { foreground, background, ansi, is_dark } = self.clone();
        Colors { foreground, background, ansi: ansi.map(|(color, _)| color), is_dark }
    }

    fn color(&self, color: Color, is_background: bool) -> Rgb {
        match color {
            Color::Default if is_background => self.background,
            Color::Default => self.foreground,
            Color::Rgb(color) => color,
            Color::Palette(index) => match self.ansi.get(usize::from(index)) {
                Some((_, background)) if is_background => *background,
                Some((foreground, _)) => *foreground,
                None => xterm(index),
            },
        }
    }

    /// `toTextAttributes`. `keeps_color` is for characters whose color has to match a background beside them.
    pub fn of(&self, style: &CellStyle, keeps_color: bool) -> CellColors {
        let (own, behind) = (self.color(style.foreground, false), self.color(style.background, true));
        let (foreground, background) = if style.inverse { (behind, own) } else { (own, behind) };
        let has_background = style.inverse || style.background != Color::Default;
        let shown = if style.hidden {
            background
        } else {
            let foreground = if style.faint { mixed(foreground, background) } else { foreground };
            let is_absolute = matches!((style.foreground, style.background), (Color::Rgb(_), Color::Rgb(_)));
            // `getRequiredContrastRatio`.
            let contrast = if style.faint { CONTRAST / 2. } else { CONTRAST };
            if keeps_color || is_absolute { foreground } else { with_contrast(background, foreground, contrast) }
        };
        CellColors { foreground: shown, background: has_background.then_some(background) }
    }
}

/// `shouldIgnoreContrastAdjustment`: Powerline symbols, box drawing and block elements.
pub(super) fn keeps_color(character: char) -> bool {
    matches!(character, '\u{E0A4}'..='\u{E0D6}' | '\u{2500}'..='\u{259F}')
}

/// Colors 16 to 255: a cube of 6 values per channel, and 24 grays.
fn xterm(index: u8) -> Rgb {
    if index >= 232 {
        let gray = 8 + 10 * (index - 232);
        return Rgb(gray, gray, gray);
    }
    let index = index - 16;
    let value = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
    Rgb(value(index / 36), value(index / 6 % 6), value(index % 6))
}

fn mixed(one: Rgb, other: Rgb) -> Rgb {
    let mix = |one: u8, other: u8| u8::midpoint(one, other);
    Rgb(mix(one.0, other.0), mix(one.1, other.1), mix(one.2, other.2))
}

/// `ColorUtil.getLuminance`.
fn luminance(Rgb(red, green, blue): Rgb) -> f32 {
    let linear = |part: u8| {
        let part = f32::from(part) / 255.;
        if part <= 0.03928 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
    };
    linear(red) * 0.2126 + linear(green) * 0.7152 + linear(blue) * 0.0722
}

/// `ColorUtil.getContrast`.
fn contrast(one: Rgb, other: Rgb) -> f32 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// `ensureContrastRatio`: makes a foreground lighter or darker until it can be read.
fn with_contrast(background: Rgb, foreground: Rgb, required: f32) -> Rgb {
    if contrast(foreground, background) >= required {
        return foreground;
    }
    let is_darker = luminance(foreground) < luminance(background);
    let moved = |to_dark: bool| {
        let limit = if to_dark { 0 } else { 255 };
        let step = |part: u8| {
            let step = (f32::from(part.abs_diff(limit)) * 0.1).ceil() as u8;
            if to_dark { part - step } else { part + step }
        };
        let mut color = foreground;
        while contrast(color, background) < required && color != Rgb(limit, limit, limit) {
            color = Rgb(step(color.0), step(color.1), step(color.2));
        }
        color
    };
    let first = moved(is_darker);
    if contrast(first, background) >= required {
        return first;
    }
    let other = moved(!is_darker);
    if contrast(first, background) > contrast(other, background) { first } else { other }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_can_be_read() {
        let black = Rgb(0, 0, 0);
        let dark = Rgb(0x1e, 0x1f, 0x22);
        assert_eq!(with_contrast(black, Rgb(200, 200, 200), CONTRAST), Rgb(200, 200, 200));
        let lighter = with_contrast(dark, Rgb(0, 0, 200), CONTRAST);
        assert!(contrast(lighter, dark) >= CONTRAST && lighter.2 > 200);
        let darker = with_contrast(Rgb(255, 255, 255), Rgb(250, 250, 0), CONTRAST);
        assert!(contrast(darker, Rgb(255, 255, 255)) >= CONTRAST && darker.0 < 250);
        assert_eq!((contrast(black, Rgb(255, 255, 255)) * 10.).round(), 210.);
    }

    #[test]
    fn the_256_colors() {
        assert_eq!([xterm(16), xterm(21), xterm(110), xterm(231)], [Rgb(0, 0, 0), Rgb(0, 0, 255), Rgb(135, 175, 215), Rgb(255, 255, 255)]);
        assert_eq!([xterm(232), xterm(255)], [Rgb(8, 8, 8), Rgb(238, 238, 238)]);
    }

    #[test]
    fn styles_change_colors() {
        let (white, black) = (Rgb(255, 255, 255), Rgb(0, 0, 0));
        let palette = Palette { foreground: white, background: black, ansi: [(white, black); 16], is_dark: true };
        let plain = CellStyle::default();
        assert_eq!(palette.of(&plain, false), CellColors { foreground: white, background: None });
        let inverse = CellStyle { inverse: true, ..plain };
        assert_eq!(palette.of(&inverse, false), CellColors { foreground: black, background: Some(white) });
        assert_eq!(palette.of(&CellStyle { hidden: true, ..plain }, false).foreground, black);
        assert_eq!(palette.of(&CellStyle { faint: true, ..plain }, false).foreground, Rgb(127, 127, 127));
        let gray = Color::Rgb(Rgb(20, 20, 20));
        assert_eq!(palette.of(&CellStyle { foreground: gray, ..plain }, true).foreground, Rgb(20, 20, 20));
        assert_ne!(palette.of(&CellStyle { foreground: gray, ..plain }, false).foreground, Rgb(20, 20, 20));
    }
}
