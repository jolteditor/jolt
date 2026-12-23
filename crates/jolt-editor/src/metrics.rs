// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/editor/impl/view/EditorView.java (measureMetrics, getLineHeight).

//! The editor's line metrics.

use gpui::{App, FontWeight, Pixels, SharedString, px};
use jolt_ui::FontMetrics;

/// `FontPreferences.DEFAULT_LINE_SPACING`.
/// `ide.new.ui.editor.normalized.line.height`.
const NORMALIZED_LINE_HEIGHT: f32 = 18.;
pub const DEFAULT_LINE_SPACING: f32 = 1.2;

#[derive(Clone, Copy, Debug)]
pub struct EditorMetrics {
    pub line_height: i32,
    /// Baseline offset from the top of a line.
    pub ascent: i32,
    pub descent: i32,
    /// The width of a space, the column width of a monospaced font.
    pub space_width: f32,
    /// How much larger the lines are than the New UI's usual ones (`EditorImpl.getScale`).
    pub scale: f32,
    pub font: FontMetrics,
}

impl EditorMetrics {
    /// Port of `EditorView.measureMetrics`: the line height is the font height scaled by the line
    /// spacing and rounded up (`getLineHeight`, with the Xcode and corrected-rounding registry
    /// options off, their defaults); the extra space goes half above, half below the text.
    pub fn new(family: &SharedString, size: Pixels, line_spacing: f32, cx: &App) -> Self {
        let font = FontMetrics::new(family, size, FontWeight::NORMAL, cx);
        let line_height = ((font.height as f32 * line_spacing).ceil() as i32).max(1);
        let descent = font.descent + (line_height - font.height) / 2;
        let text_system = cx.text_system();
        let id = text_system.resolve_font(&gpui::font(family.clone()));
        let space_width = text_system.advance(id, size, ' ').map(|a| f32::from(a.width)).unwrap_or(f32::from(size) * 0.6);
        Self {
            line_height,
            ascent: line_height - descent,
            descent,
            space_width,
            scale: line_height as f32 / line_spacing / NORMALIZED_LINE_HEIGHT,
            font,
        }
    }

    pub fn line_height_px(&self) -> Pixels {
        px(self.line_height as f32)
    }
}
