// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorView.java (measureMetrics, getLineHeight).

//! The editor's line metrics.

use gpui::{App, FontWeight, Pixels, SharedString, px};
use jolt_ui::{FontMetrics, Theme};

/// `ide.new.ui.editor.normalized.line.height`.
const NORMALIZED_LINE_HEIGHT: f32 = 18.;
/// `FontPreferences.DEFAULT_LINE_SPACING`.
const DEFAULT_LINE_SPACING: f32 = 1.2;

/// The ranges of both spacings (`EditorFontsConstants`).
pub const LINE_SPACING_RANGE: (f32, f32) = (0.6, 3.);
pub const LETTER_SPACING_RANGE: (f32, f32) = (-0.5, 1.);

/// How far lines and letters are apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    /// The line height, as a factor of the font's.
    pub line: f32,
    /// What is added to a letter's width, as a fraction of the font size.
    pub letter: f32,
}

impl Spacing {
    /// The font's own.
    pub const NONE: Self = Self { line: 1., letter: 0. };

    /// The editor font's, by the settings or the color scheme.
    pub fn of(theme: &Theme) -> Self {
        let letter = theme.editor_letter_spacing.or_else(|| theme.editor_scheme().letter_spacing()).filter(|letter| !letter.is_nan());
        Self {
            line: theme.editor_line_spacing.or_else(|| theme.editor_scheme().line_spacing()).unwrap_or(DEFAULT_LINE_SPACING),
            // `checkAndFixEditorLetterSpacing`.
            letter: letter.unwrap_or(0.).clamp(LETTER_SPACING_RANGE.0, LETTER_SPACING_RANGE.1),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EditorMetrics {
    pub line_height: i32,
    /// Baseline offset from the top of a line.
    pub ascent: i32,
    pub descent: i32,
    /// How high an H is.
    pub cap_height: i32,
    /// The width of a space, the column width of a monospaced font.
    pub space_width: f32,
    /// The width of the widest letter (`EditorView.getMaxCharWidth`), which lines are estimated with.
    pub letter_width: f32,
    /// What of it, and of each letter's width, is the spacing between letters.
    pub letter_spacing: f32,
    /// How far the background of a line break reaches past the line's end (`EditorPainter.stubWidth`): an M's width,
    /// without the spacing.
    pub stub_width: f32,
    /// How much larger the lines are than the New UI's usual ones (`EditorImpl.getScale`).
    pub scale: f32,
    pub font: FontMetrics,
}

impl EditorMetrics {
    /// Port of `EditorView.measureMetrics`: the line height is the font height scaled by the line
    /// spacing and rounded up (`getLineHeight`, with the Xcode and corrected-rounding registry
    /// options off, their defaults); the extra space goes half above, half below the text.
    pub fn new(family: &SharedString, size: Pixels, spacing: Spacing, cx: &App) -> Self {
        let font = FontMetrics::new(family, size, FontWeight::NORMAL, cx);
        let line_height = ((font.height as f32 * spacing.line).ceil() as i32).max(1);
        let descent = font.descent + (line_height - font.height) / 2;
        let text_system = cx.text_system();
        let id = text_system.resolve_font(&gpui::font(family.clone()));
        // `letterSpacingPixels`, with fractional metrics.
        let letter_spacing = spacing.letter * f32::from(size);
        let space_width = text_system.advance(id, size, ' ').map(|a| f32::from(a.width)).unwrap_or(f32::from(size) * 0.6);
        let stub_width = text_system.advance(id, size, 'M').map_or(space_width, |advance| f32::from(advance.width));
        let space_width = Some(space_width + letter_spacing).filter(|width| *width > 0.).unwrap_or(1.);
        let cap_height = text_system.typographic_bounds(id, size, 'H').map_or(0, |bounds| f32::from(bounds.size.height) as i32);
        let bold_italic = text_system.resolve_font(&gpui::font(family.clone()).bold().italic());
        let letter_width = text_system.advance(bold_italic, size, 'W').map_or(space_width, |a| f32::from(a.width) + letter_spacing);
        Self {
            line_height,
            ascent: line_height - descent,
            descent,
            cap_height,
            space_width,
            letter_width,
            letter_spacing,
            stub_width,
            scale: line_height as f32 / spacing.line / NORMALIZED_LINE_HEIGHT,
            font,
        }
    }

    pub fn line_height_px(&self) -> Pixels {
        px(self.line_height as f32)
    }
}
