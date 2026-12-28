//! UI text laid out the way Java2D lays it out with integer font metrics (`FRACTIONALMETRICS_OFF`,
//! which IntelliJ's UI uses on a default screen at 1x; on a Retina one it uses fractional ones,
//! see `fonts::detect_ui_fractional_metrics`): each glyph advances by its advance rounded to whole pixels, so
//! Inter's "9888 results" at 13 is 79 pixels wide where its exact advances sum to 77.6. gpui places
//! glyphs at their exact advances, leaving long UI strings several pixels narrower than IntelliJ's.
//!
//! [`IntegerMetricsTextSystem`] wraps the platform's text system and lays UI text out from its
//! glyphs' advances, as Java2D does: on whole-pixel or on exact ones, as the order of the font's
//! features says (`Metrics::of`), fallback glyphs in that text included. Either way without kerning: Java2D lays
//! UI text out without it, and CoreText kerns a line even when its features turn `kern` off.
//! Other text, the editor's, keeps the platform's layout.
//!
//! It also rasterizes the text of fonts marked with `fonts::image_text_font` as Java2D draws text
//! into an image: without the font smoothing (glyph dilation) of text on screen.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};

use anyhow::Result;
use gpui::{
    Bounds, DevicePixels, Font, FontData, FontFeatures, FontId, FontMetrics, FontRun, GenericFontFamily, GlyphId, Hsla, LineLayout,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, ShapedGlyphs, SharedString, Size, TextRenderingMode, px,
};

use crate::fonts::{fractional_ui_font_features, image_text_mark, integer_ui_font_features, rounded_ui_font_features};

/// How Java2D advances the glyphs of a UI font.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Metrics {
    /// `FRACTIONALMETRICS_OFF`: each advance rounded to whole pixels.
    Integer,
    /// `FRACTIONALMETRICS_ON`: the exact advances.
    Fractional,
    /// The UI's text with fractional metrics (a Retina default screen): the exact advances, the
    /// line as wide as Swing lays it out, `FontMetrics.stringWidth`'s rounded sum.
    UiFractional,
}

impl Metrics {
    /// Those of a font with these features; none for text that isn't the UI's.
    fn of(features: &FontFeatures) -> Option<Self> {
        if *features == integer_ui_font_features() {
            Some(Self::Integer)
        } else if *features == fractional_ui_font_features() {
            Some(Self::Fractional)
        } else if *features == rounded_ui_font_features() {
            Some(Self::UiFractional)
        } else {
            None
        }
    }
}

pub struct IntegerMetricsTextSystem {
    inner: Arc<dyn PlatformTextSystem>,
    /// The fonts of UI text, laid out from their advances.
    ui_fonts: RwLock<HashMap<FontId, Metrics>>,
    /// The fonts of text drawn as into an image, unsmoothed.
    image_fonts: RwLock<HashSet<FontId>>,
    units_per_em: RwLock<HashMap<FontId, f32>>,
}

impl IntegerMetricsTextSystem {
    pub fn new(inner: Arc<dyn PlatformTextSystem>) -> Self {
        Self { inner, ui_fonts: RwLock::default(), image_fonts: RwLock::default(), units_per_em: RwLock::default() }
    }

    fn units_per_em(&self, font_id: FontId) -> f32 {
        if let Some(units) = self.units_per_em.read().unwrap().get(&font_id) {
            return *units;
        }
        let units = self.inner.font_metrics(font_id).units_per_em as f32;
        self.units_per_em.write().unwrap().insert(font_id, units);
        units
    }

    /// The glyph's parameters as Java2D draws it: unsmoothed (no dilation) for a font of image
    /// text; and any text (the UI's, the editor's) on a screen above 1x without dilation and on the
    /// whole device pixel its position falls in (Java2D draws a glyph's image at its position's
    /// device pixel, where gpui would shift it by a fraction of one).
    fn smoothing(&self, params: &RenderGlyphParams) -> RenderGlyphParams {
        let mut params = params.clone();
        if self.image_fonts.read().unwrap().contains(&params.font_id) {
            params.dilation = 0;
        }
        if params.scale_factor > 1. {
            params.dilation = 0;
            params.subpixel_variant.x = 0;
        }
        params
    }

    /// A glyph's advance at `font_size`, rounded to whole pixels for integer metrics as
    /// `FontMetrics.charWidth` gives it.
    fn advance(&self, font_id: FontId, glyph_id: GlyphId, font_size: Pixels, metrics: Metrics) -> f32 {
        let advance = self.inner.advance(font_id, glyph_id).map_or(0., |advance| advance.width);
        let advance = advance / self.units_per_em(font_id) * f32::from(font_size);
        match metrics {
            Metrics::Integer => crate::text_metrics::whole_pixels(advance),
            Metrics::Fractional | Metrics::UiFractional => advance,
        }
    }
}

impl PlatformTextSystem for IntegerMetricsTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.inner.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        let id = self.inner.font_id(descriptor)?;
        let (image_text, features) = image_text_mark(&descriptor.features);
        if image_text {
            self.image_fonts.write().unwrap().insert(id);
        }
        if let Some(metrics) = Metrics::of(&features) {
            self.ui_fonts.write().unwrap().insert(id, metrics);
        }
        Ok(id)
    }

    fn generic_font_family(&self, family: GenericFontFamily) -> Option<SharedString> {
        self.inner.generic_font_family(family)
    }

    fn font_data(&self, font_id: FontId) -> Option<FontData> {
        self.inner.font_data(font_id)
    }

    fn fallback_font(&self, font_id: FontId, character: char, excluded: &[FontId]) -> Option<FontId> {
        self.inner.fallback_font(font_id, character, excluded)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.inner.prewarm_fonts(font_ids)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(&self.smoothing(params))
    }

    fn rasterize_glyph(&self, params: &RenderGlyphParams, raster_bounds: Bounds<DevicePixels>) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(&self.smoothing(params), raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let layout = self.inner.layout_line(text, font_size, runs);
        // The text's byte ranges that are UI text, by the fonts their runs asked for.
        let ui_ranges: Vec<(usize, usize, Metrics)> = {
            let ui_fonts = self.ui_fonts.read().unwrap();
            let mut start = 0;
            let mut ranges = Vec::new();
            for run in runs {
                if let Some(&metrics) = ui_fonts.get(&run.font_id) {
                    ranges.push((start, start + run.len, metrics));
                }
                start += run.len;
            }
            ranges
        };
        if ui_ranges.is_empty() {
            return layout;
        }
        let metrics_at =
            |index: usize| ui_ranges.iter().find(|&&(start, end, _)| (start..end).contains(&index)).map(|&(_, _, metrics)| metrics);
        let all_ui_fractional = ui_ranges.iter().all(|&(_, _, metrics)| metrics == Metrics::UiFractional);
        let mut layout = advance_layout(layout, |font_id, glyph_id, index| {
            metrics_at(index).map(|metrics| self.advance(font_id, glyph_id, font_size, metrics))
        });
        if all_ui_fractional && ui_ranges.iter().map(|&(start, end, _)| end - start).sum::<usize>() == text.len() {
            layout.width = px((f32::from(layout.width) + 0.5).floor());
        }
        layout
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        // An image's text has no place on the screen to be smoothed for: ClearType would colour its edges.
        if self.image_fonts.read().unwrap().contains(&font_id) {
            return TextRenderingMode::Grayscale;
        }
        self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

/// Places the glyphs of `layout` one after another by the advance `advance` gives each (from its
/// font, its id and its index in the text); a glyph it gives none keeps the advance it had. The
/// line's width follows.
fn advance_layout(mut layout: LineLayout, advance: impl Fn(FontId, GlyphId, usize) -> Option<f32>) -> LineLayout {
    // The exact positions, in paint order, to keep the advances of the glyphs left as they are.
    let exact: Vec<f32> = layout.runs.iter().flat_map(|run| run.glyphs.iter().map(|glyph| f32::from(glyph.position.x))).collect();
    let mut x = 0.;
    let mut k = 0;
    for run in &mut layout.runs {
        let mut glyphs = std::mem::take(&mut run.glyphs).into_vec();
        for glyph in &mut glyphs {
            let advance = advance(run.font_id, glyph.id, glyph.index)
                .unwrap_or_else(|| exact.get(k + 1).copied().unwrap_or(f32::from(layout.width)) - exact[k]);
            glyph.position.x = px(x);
            x += advance;
            k += 1;
        }
        run.glyphs = ShapedGlyphs::from_vec(glyphs);
    }
    layout.width = px(x);
    layout
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Point, ShapedGlyph, ShapedRun};

    fn glyph(id: u32, index: usize, x: f32) -> ShapedGlyph {
        ShapedGlyph { id: GlyphId(id), position: Point { x: px(x), y: px(0.) }, index, is_emoji: false }
    }

    /// The text system keeps what it decided for a font, so a font with other metrics must be another one.
    #[test]
    fn the_features_tell_the_metrics() {
        let marked = |features| Metrics::of(&features);
        assert!(marked(integer_ui_font_features()) == Some(Metrics::Integer));
        assert!(marked(rounded_ui_font_features()) == Some(Metrics::UiFractional));
        assert!(marked(fractional_ui_font_features()) == Some(Metrics::Fractional));
        assert!(marked(FontFeatures::default()).is_none());
        let ui = if crate::fonts::ui_fractional_metrics() { Metrics::UiFractional } else { Metrics::Integer };
        assert!(marked(crate::fonts::ui_font_features()) == Some(ui));
    }

    #[test]
    fn advances_ui_glyphs_and_keeps_the_rest() {
        let layout = LineLayout {
            font_size: px(13.),
            width: px(30.4),
            ascent: px(10.),
            descent: px(3.),
            runs: vec![
                ShapedRun {
                    font_id: FontId(0),
                    glyphs: ShapedGlyphs::from_vec(vec![glyph(1, 0, 0.), glyph(2, 1, 7.6), glyph(3, 2, 15.2)]),
                },
                ShapedRun { font_id: FontId(1), glyphs: ShapedGlyphs::from_vec(vec![glyph(4, 3, 22.8)]) },
            ],
            len: 4,
        };
        // Every glyph advances 7.6 pixels exactly; the UI ones, the first three, by 8.
        let layout = advance_layout(layout, |_, _, index| (index < 3).then_some(8.));
        let xs: Vec<f32> = layout.runs.iter().flat_map(|run| run.glyphs.iter().map(|g| f32::from(g.position.x))).collect();
        assert_eq!(xs, vec![0., 8., 16., 24.]);
        assert!((f32::from(layout.width) - 31.6).abs() < 0.001);
    }
}
