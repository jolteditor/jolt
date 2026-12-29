// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/SimpleColoredComponent.java (getTextBaseLine)
// - platform/platform-api/src/com/intellij/ui/paint/EffectPainter2D.java
// - platform/util/ui/src/com/intellij/util/ui/UIUtil.java (getStringY)

//! Where Swing puts text. IntelliJ lays text out with Java's integer font metrics and places
//! baselines with a few fixed formulas; these reproduce them so gpui text lands on the same pixels.

use gpui::{App, FontWeight, Pixels, SharedString, px};

/// The room a text pane has for its caret at the right of its text, shown or not (`Caret.width`, as Swing's text UI sizes
/// the pane and lays its lines out).
pub const TEXT_PANE_CARET_WIDTH: f32 = 1.;

/// A font's metrics in whole pixels, rounded as Java's font metrics round them: a value is rounded
/// up once its fraction reaches 0.05 (`(int) (value + 0.95)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontMetrics {
    pub ascent: i32,
    pub descent: i32,
    pub leading: i32,
    /// `FontMetrics.getHeight()`: ascent + descent + leading.
    pub height: i32,
    exact_ascent: f32,
    exact_descent: f32,
}

impl FontMetrics {
    pub fn new(family: &SharedString, size: Pixels, weight: FontWeight, cx: &App) -> Self {
        let font = gpui::Font { weight, ..gpui::font(family.clone()) };
        let text_system = cx.text_system();
        let id = text_system.resolve_font(&font);
        let ascent = f32::from(text_system.ascent(id, size)).abs();
        let descent = f32::from(text_system.descent(id, size)).abs();
        // gpui does not expose the line gap; the bundled fonts (Inter, JetBrains Mono) have none.
        Self::from_exact(ascent, descent, 0.)
    }

    fn from_exact(ascent: f32, descent: f32, leading: f32) -> Self {
        let round = |value: f32| (value + 0.95) as i32;
        let rounded_ascent = round(ascent);
        let rounded_descent = round(descent);
        let leading_int = round(descent + leading) - rounded_descent;
        Self {
            ascent: rounded_ascent,
            descent: rounded_descent,
            leading: leading_int,
            height: rounded_ascent + rounded_descent + leading_int,
            exact_ascent: ascent,
            exact_descent: descent,
        }
    }

    /// `EditorView.measureMetrics`: how high an editor's line is with lines `spacing` apart, and where its baseline is. The room that
    /// adds goes half above the text and half below.
    pub fn spaced_line(&self, spacing: f32) -> (i32, i32) {
        let height = ((self.height as f32 * spacing).ceil() as i32).max(1);
        (height, height - self.descent - (height - self.height) / 2)
    }

    /// `EffectPainter2D.paintUnderline` for `LINE_UNDERSCORE` with `ide.text.effect.new.metrics`:
    /// the line's offset below the baseline and its thickness, from the font's underline at
    /// `size` ([`crate::fonts::underline_metrics`]), at least one of the screen's pixels at `scale` each, the offset kept
    /// inside `height`, both rounded down to such pixels.
    pub fn underline(family: &str, size: Pixels, weight: FontWeight, height: f32, scale: f32) -> (f32, f32) {
        let size = f32::from(size);
        let pixel = 1. / scale;
        let align = |value: f32| (value * scale).floor() / scale;
        let (offset, thickness) = crate::fonts::underline_metrics(family, weight).map_or((1., 1.), |(o, t)| (o * size, t * size));
        let thickness = align(thickness).max(pixel);
        let offset = offset.max(pixel).min(height - thickness);
        if offset < pixel {
            let offset = if height > 3. * pixel { pixel } else { 0. };
            return (offset, align(thickness.min(height - offset)));
        }
        (align(offset), thickness)
    }

    /// `EffectPainter2D.STRIKE_THROUGH` with `ide.text.effect.new.metrics`: the line's offset above the baseline and
    /// its thickness at `size`, rounded down to the screen's pixels at `scale`. A font without metrics of its own has
    /// its ascent over 2.5 and a twelfth of its size.
    pub fn strikeout(&self, family: &str, size: Pixels, scale: f32) -> (f32, f32) {
        let size = f32::from(size);
        let (offset, thickness) = crate::fonts::strikeout_metrics(family, FontWeight::NORMAL)
            .map_or((self.exact_ascent / 2.5, size / 12.), |(offset, thickness)| (offset * size, thickness * size));
        let align = |value: f32| (value * scale).floor() / scale;
        (align(offset), align(thickness).max(1. / scale))
    }

    /// The baseline of a `JLabel`'s text centered in a view `height` tall from `y`: Swing's
    /// `layoutCompoundLabel` halves the view and the text heights each as an integer, so an odd
    /// leftover pixel goes above the text, not below it as plain centering would put it.
    pub fn label_baseline(&self, y: i32, height: i32) -> i32 {
        y + height / 2 - self.height / 2 + self.ascent
    }

    /// The baseline of a text field `height` tall (`BasicTextUI.getBaseline`, `FieldView.adjustAllocation`): the line's height is
    /// taken from the field's, and half of what is left goes above it.
    pub fn field_baseline(&self, height: i32) -> i32 {
        (height - self.height) / 2 + self.ascent
    }

    /// `SimpleColoredComponent.getTextBaseLine` on the JetBrains Runtime: the baseline of text in a
    /// component `height` tall (trees, lists, tabs, breadcrumbs).
    pub fn colored_component_baseline(&self, height: i32) -> i32 {
        (height - self.height + 1).div_euclid(2) + self.ascent + self.leading
    }

    /// `UIUtil.getStringY`, plus the leading `TextPanel` adds on the JetBrains Runtime: the
    /// baseline of text centered by its logical bounds in a component `height` tall.
    pub fn string_y(&self, height: i32) -> i32 {
        let center = (height / 2) as f32;
        let bounds_height = self.exact_ascent + self.exact_descent;
        (center - bounds_height / 2. + self.exact_ascent) as i32 + self.leading
    }

    /// The line height to give gpui text placed with [`Self::top_for_baseline`]: with it the baseline is [`Self::ascent`] below the top.
    ///
    /// gpui puts the baseline at `top + (line_height - ascent - descent) / 2 + ascent`, and rounds the top and the height to the
    /// screen's pixels each on its own. The top is a whole pixel, and the height is halved, so that the baseline is never more than a
    /// quarter of the screen's pixels off, and the glyphs are on it on every screen.
    pub fn line_height(&self) -> Pixels {
        px(2. * self.ascent as f32 - self.exact_ascent + self.exact_descent)
    }

    /// The top and the line height of a gpui text line with its baseline at `baseline`.
    pub fn whole_line(&self, baseline: i32) -> (Pixels, Pixels) {
        (self.top_for_baseline(baseline), self.line_height())
    }

    /// The top of a gpui text line of [`Self::line_height`] whose baseline is at `baseline`.
    pub fn top_for_baseline(&self, baseline: i32) -> Pixels {
        px((baseline - self.ascent) as f32)
    }

    /// The height of the glyphs, for lines of text in a flow of gpui's.
    pub fn glyph_height(&self) -> Pixels {
        px(((self.exact_ascent + self.exact_descent) * 2.).floor() / 2.)
    }
}

/// Where something `size` long starts in the middle of `room` (`SwingUtilities.layoutCompoundLabel`): each is halved to whole
/// pixels. A label's text and a button's are placed by it, across and down ([`FontMetrics::label_baseline`]).
pub fn centered(room: f32, size: f32) -> f32 {
    (room / 2.).trunc() - (size / 2.).trunc()
}

/// What UI text is measured with: a window, or the app before there is one (a dialog's size, when
/// it is the first window).
pub trait TextSource {
    fn fonts(&self) -> &gpui::TextSystem;
}

impl TextSource for gpui::Window {
    fn fonts(&self) -> &gpui::TextSystem {
        self.text_system()
    }
}

impl TextSource for gpui::App {
    fn fonts(&self) -> &gpui::TextSystem {
        self.text_system()
    }
}

/// The place between characters closest to `x`. `closest_index_for_x` takes the whole last character for the line's end.
pub fn closest_index(line: &gpui::LineLayout, x: Pixels) -> usize {
    match line.runs.iter().rev().find_map(|run| run.glyphs.last()) {
        Some(last) if x >= last.position.x && x < (last.position.x + line.width) / 2. => last.index,
        _ => line.closest_index_for_x(x),
    }
}

/// `FontMetrics.stringWidth` with the metrics IntelliJ's UI uses. With integer metrics
/// (`FRACTIONALMETRICS_OFF`, a default screen at 1x on macOS) each glyph's advance is rounded to
/// whole pixels, then summed: Inter's "9888 results" at 13 is 8+8+8+8+4+5+8+7+8+3+5+7 = 79, where
/// its exact advances sum to 77.6. With fractional ones (a Retina default screen,
/// `fonts::ui_fractional_metrics`) the exact advances are summed and the sum rounded
/// (`FontDesignMetrics.stringWidth`).
pub fn java_string_width(text: &str, font: &gpui::Font, size: Pixels, window: &impl TextSource) -> Pixels {
    let width = f32::from(java_advances_width(text, font, size, window));
    px(if crate::fonts::ui_fractional_metrics() { (width + 0.5).floor() } else { width })
}

/// [`java_string_width`] before it is rounded.
pub fn java_advances_width(text: &str, font: &gpui::Font, size: Pixels, window: &impl TextSource) -> Pixels {
    let id = window.fonts().resolve_font(font);
    px(text.chars().map(|ch| java_char_advance(ch, id, font, size, window)).sum())
}

/// The glyphs that `text`, one line, shows in `font` (`Font.layoutGlyphVector`).
pub fn glyphs(text: &str, font: &gpui::Font, window: &gpui::Window) -> Vec<gpui::GlyphId> {
    let run = gpui::TextRun { len: text.len(), font: font.clone(), ..gpui::TextRun::default() };
    let line = window.text_system().shape_line(text.to_owned().into(), px(13.), &[run], None);
    line.runs.iter().flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id)).collect()
}

/// `FontMetrics.stringWidth` for a component whose font render context has no fractional metrics
/// hint (`FRACTIONALMETRICS_DEFAULT`, integer): one no look and feel delegate set up, such as an
/// `ActionButtonWithText`. Each glyph's advance is rounded to whole pixels, then summed, whatever
/// the UI's own metrics (a `JLabel`'s are fractional on a Retina default screen).
pub fn integer_string_width(text: &str, font: &gpui::Font, size: Pixels, window: &impl TextSource) -> Pixels {
    let id = window.fonts().resolve_font(font);
    px(text
        .chars()
        .map(|ch| {
            let exact = match window.fonts().advance(id, size, ch) {
                Ok(advance) => f32::from(advance.width),
                Err(_) => fallback::advance(font, size, ch).unwrap_or(0.),
            };
            whole_pixels(exact)
        })
        .sum())
}

/// A `TextLayout`'s advance for UI text (`SimpleColoredComponent.computeTextWidth` sums these as
/// floats and rounds the total up): the advances' sum, which isn't rounded when the UI uses
/// fractional metrics (with integer ones each advance is whole already).
pub fn java_text_width(text: &str, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> f32 {
    let id = window.text_system().resolve_font(font);
    text.chars().map(|ch| java_char_advance(ch, id, font, size, window)).sum()
}

/// An advance rounded to whole pixels, as `FontMetrics.charWidth` gives it with integer metrics. Inter's "h" at 11 is 6.5 wide,
/// so 7, where single precision makes it 6.4999995.
pub(crate) fn whole_pixels(advance: f32) -> f32 {
    ((advance * 1024.).round() / 1024. + 0.5).floor()
}

/// A character's advance in a line of UI text: as `FontMetrics.charWidth` gives it with integer
/// metrics, its glyph's advance rounded to whole pixels; with fractional ones, exact. The glyph is
/// the font's, or for a character the font has no glyph for, the glyph of the font the platform
/// substitutes (Java asks CoreText on macOS: Inter has no glyph for the mnemonic marker U+001B,
/// for which CoreText picks Hiragino Sans).
fn java_char_advance(ch: char, id: gpui::FontId, font: &gpui::Font, size: Pixels, window: &impl TextSource) -> f32 {
    let exact = match window.fonts().advance(id, size, ch) {
        Ok(advance) => f32::from(advance.width),
        Err(_) => fallback::advance(font, size, ch).unwrap_or(0.),
    };
    if crate::fonts::ui_fractional_metrics() { exact } else { whole_pixels(exact) }
}

#[cfg(target_os = "macos")]
mod fallback {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ptr::NonNull;

    use objc2_core_foundation::{CFData, CFRange, CFRetained, CFString, CGSize};
    use objc2_core_text::{CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorFromData, CTFontOrientation, CTFontSymbolicTraits};

    /// A bundled face: its family, whether it is bold and italic, and its descriptor.
    struct Face {
        family: String,
        bold: bool,
        italic: bool,
        descriptor: CFRetained<CTFontDescriptor>,
    }

    /// An advance found: the family, the weight's bits, italic, the size's bits and the character.
    type AdvanceKey = (gpui::SharedString, u32, bool, u32, char);

    thread_local! {
        static FACES: RefCell<Option<Vec<Face>>> = const { RefCell::new(None) };
        static ADVANCES: RefCell<HashMap<AdvanceKey, Option<f32>>> = RefCell::new(HashMap::new());
    }

    fn load_faces() -> Vec<Face> {
        crate::fonts::bundled_files()
            .iter()
            .filter_map(|bytes| {
                let data = CFData::from_static_bytes(bytes);
                let descriptor = unsafe { CTFontManagerCreateFontDescriptorFromData(&data) }?;
                let font = unsafe { CTFont::with_font_descriptor(&descriptor, 13., std::ptr::null()) };
                let traits = unsafe { font.symbolic_traits() };
                Some(Face {
                    family: unsafe { font.family_name() }.to_string(),
                    bold: traits.contains(CTFontSymbolicTraits::TraitBold),
                    italic: traits.contains(CTFontSymbolicTraits::TraitItalic),
                    descriptor,
                })
            })
            .collect()
    }

    /// The font CoreText substitutes for `ch` (`CTFontCreateForString`), from the font as gpui
    /// has it (a bundled face from its bytes, as gpui loads it, else the font by name), and its
    /// glyph's advance there.
    pub(super) fn advance(font: &gpui::Font, size: gpui::Pixels, ch: char) -> Option<f32> {
        let key = (font.family.clone(), font.weight.0.to_bits(), font.style != gpui::FontStyle::Normal, f32::from(size).to_bits(), ch);
        if let Some(advance) = ADVANCES.with_borrow(|advances| advances.get(&key).copied()) {
            return advance;
        }
        let advance = substitute_advance(font, size, ch);
        ADVANCES.with_borrow_mut(|advances| advances.insert(key, advance));
        advance
    }

    fn substitute_advance(font: &gpui::Font, size: gpui::Pixels, ch: char) -> Option<f32> {
        let size = f32::from(size) as f64;
        let bold = font.weight >= gpui::FontWeight::SEMIBOLD;
        let italic = font.style != gpui::FontStyle::Normal;
        let base = FACES.with_borrow_mut(|faces| {
            let faces = faces.get_or_insert_with(load_faces);
            let family: Vec<&Face> = faces.iter().filter(|face| face.family == font.family.as_ref()).collect();
            let face = family.iter().find(|face| face.bold == bold && face.italic == italic).or(family.first());
            face.map(|face| unsafe { CTFont::with_font_descriptor(&face.descriptor, size, std::ptr::null()) })
        });
        let base = base.unwrap_or_else(|| unsafe { CTFont::with_name(&CFString::from_str(&font.family), size, std::ptr::null()) });
        let mut units = [0u16; 2];
        let units = ch.encode_utf16(&mut units);
        let text = CFString::from_str(&ch.to_string());
        let substitute = unsafe { base.for_string(&text, CFRange { location: 0, length: units.len() as isize }) };
        let mut glyphs = [0u16; 2];
        let found = unsafe {
            substitute.glyphs_for_characters(
                NonNull::new_unchecked(units.as_mut_ptr()),
                NonNull::new_unchecked(glyphs.as_mut_ptr()),
                units.len() as isize,
            )
        };
        if !found {
            return None;
        }
        let mut advance = CGSize::default();
        unsafe {
            substitute.advances_for_glyphs(CTFontOrientation::Horizontal, NonNull::new_unchecked(glyphs.as_mut_ptr()), &mut advance, 1)
        };
        Some(advance.width as f32)
    }
}

/// Elsewhere Java's composite fonts pick the substitute; not ported (see `docs/features.md`).
#[cfg(not(target_os = "macos"))]
mod fallback {
    pub(super) fn advance(_: &gpui::Font, _: gpui::Pixels, _: char) -> Option<f32> {
        None
    }
}

/// `GlyphVector.getPixelBounds` with the UI's metrics: the text's ink, each glyph where the
/// advances before it end (rounded ones with integer metrics), rounded out to whole pixels; y down from the baseline. None for text
/// without ink.
pub fn pixel_bounds(text: &str, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> Option<gpui::Bounds<f32>> {
    let text_system = window.text_system();
    let id = text_system.resolve_font(font);
    let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut x = 0.;
    for ch in text.chars() {
        // The glyph's box in font units scaled to the size, y up from the baseline.
        if let Ok(glyph) = text_system.typographic_bounds(id, size, ch)
            && glyph.size.width > px(0.)
            && glyph.size.height > px(0.)
        {
            let (gx, gy) = (f32::from(glyph.origin.x), f32::from(glyph.origin.y));
            left = left.min(x + gx);
            right = right.max(x + gx + f32::from(glyph.size.width));
            top = top.min(-(gy + f32::from(glyph.size.height)));
            bottom = bottom.max(-gy);
        }
        x += java_char_advance(ch, id, font, size, window);
    }
    (left <= right).then(|| {
        let (left, top) = (left.floor(), top.floor());
        gpui::Bounds::new(gpui::point(left, top), gpui::size(right.ceil() - left, bottom.ceil() - top))
    })
}

/// `text` with "..." in place of its middle if it is longer than that, with `suffix` characters of its end
/// (`StringUtil.shortenTextWithEllipsis`).
pub fn shorten_with_ellipsis(text: &str, longest: usize, suffix: usize) -> String {
    const DOTS: &str = "...";
    let count = text.chars().count();
    if count <= longest {
        return text.to_owned();
    }
    let prefix = longest.saturating_sub(suffix + DOTS.len());
    text.chars().take(prefix).chain(DOTS.chars()).chain(text.chars().skip(count - suffix)).collect()
}

/// Text wider than `available` with "…" in place of what doesn't fit of its middle; what is before that takes `ratio` of the room
/// (`SwingTextTrimmer.createCenterTrimmer`).
pub fn trim_center(text: &str, ratio: f32, available: f32, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> String {
    const ELLIPSIS: &str = "\u{2026}";
    let width = |text: &str| f32::from(java_string_width(text, font, size, window));
    if available <= 0. {
        return String::new();
    }
    if width(text) <= available {
        return text.to_owned();
    }
    let ellipsis = width(ELLIPSIS);
    if available <= ellipsis {
        return ELLIPSIS.to_owned();
    }
    let places: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
    let room = ((available - ellipsis) * ratio).trunc();
    let kept = places.partition_point(|end| width(&text[..*end]) <= room).saturating_sub(1);
    let start = format!("{}{ELLIPSIS}", &text[..places[kept]]);
    let room = available - width(&start);
    let end = places.partition_point(|from| width(&text[*from..]) > room);
    format!("{start}{}", &text[places[end.min(places.len() - 1)]..])
}

/// Text clipped as Swing's `layoutCompoundLabel` shows text too wide for its label (which the
/// editor's placeholder uses): text wider than `available` keeps the characters that fit once
/// room for "..." is taken, then the "...".
pub fn clip_string(text: &str, available: f32, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> String {
    clip_string_by(text, available, &|text| f32::from(java_string_width(text, font, size, window)))
}

/// [`clip_string`] with another way to measure.
pub fn clip_string_by(text: &str, available: f32, width: &impl Fn(&str) -> f32) -> String {
    const CLIP: &str = "...";
    if width(text) <= available {
        return text.to_owned();
    }
    let room = available - width(CLIP);
    if room <= 0. {
        return CLIP.to_owned();
    }
    let mut used = 0.;
    let mut end = text.len();
    for (index, ch) in text.char_indices() {
        used += width(ch.encode_utf8(&mut [0; 4]));
        if used > room {
            end = index;
            break;
        }
    }
    format!("{}{CLIP}", &text[..end])
}

/// `FontMetrics.stringWidth` with fractional metrics: the advance sum rounded to the nearest pixel.
pub fn string_width(advance: Pixels) -> Pixels {
    px((f32::from(advance) + 0.5).floor())
}

/// `FontMetrics.stringWidth` in a painter that sets up its graphics through
/// `UISettings.setupAntialiasing`, whose font is [`crate::fonts::painter_font`]: with fractional
/// metrics where that painter has them, with integer ones elsewhere.
pub fn painter_string_width(text: &str, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> Pixels {
    if !crate::fonts::painter_fractional_metrics() {
        return java_string_width(text, font, size, window);
    }
    fractional_string_width(text, font, size, window)
}

/// `FontMetrics.stringWidth` with fractional metrics (`GraphicsUtil.fontMetrics`), for a font laid
/// out with them (`fonts::fractional_ui_font`): the exact advances' sum, rounded.
pub fn fractional_string_width(text: &str, font: &gpui::Font, size: Pixels, window: &gpui::Window) -> Pixels {
    let run = gpui::TextRun {
        len: text.len(),
        font: font.clone(),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    string_width(window.text_system().shape_line(text.to_string().into(), size, &[run], None).width)
}

#[cfg(test)]
// Inter's descent at 13 pixels is 3.14, not an approximation of pi.
#[allow(clippy::approx_constant)]
mod tests {
    use super::*;

    #[test]
    fn rounds_like_java() {
        // Inter at 13: ascent 12.59, descent 3.14.
        let metrics = FontMetrics::from_exact(12.59, 3.14, 0.);
        assert_eq!((metrics.ascent, metrics.descent, metrics.height), (13, 4, 17));
        let metrics = FontMetrics::from_exact(12.04, 3.04, 0.);
        assert_eq!((metrics.ascent, metrics.descent), (12, 3));
    }

    /// Text is on its baseline at every size and scale, as gpui rounds (`TextLayout::measurement`, `LineLayout::baseline_offset`).
    #[test]
    fn text_is_on_its_baseline() {
        let snap = |value: f32, scale: f32| (value * scale - 0.5).ceil() / scale;
        // Inter and JetBrains Mono.
        for (ascent, descent) in [(2728. / 2816., 680. / 2816.), (1.02, 0.3)] {
            for size in 9..=40 {
                let (ascent, descent) = (ascent * size as f32, descent * size as f32);
                let metrics = FontMetrics::from_exact(ascent, descent, 0.);
                for scale in [1., 2., 3.] {
                    let (top, height) = metrics.whole_line(50);
                    let (top, height) = (snap(top.into(), scale), snap(height.into(), scale));
                    let baseline = top + (height - ascent - descent) / 2. + ascent;
                    assert_eq!(snap(baseline, scale), 50., "{size} at {scale}");
                }
            }
        }
    }

    #[test]
    fn advances_round_to_whole_pixels() {
        // Inter's "h": 1664 of its 2816 units.
        assert_eq!(whole_pixels(1664. / 2816. * 11.), 7.);
        assert_eq!([6.49, 6.51].map(whole_pixels), [6., 7.]);
    }

    #[test]
    fn baselines() {
        let metrics = FontMetrics::from_exact(12.59, 3.14, 0.);
        // (24 - 17 + 1) / 2 + 13
        assert_eq!(metrics.colored_component_baseline(24), 17);
        // 29 / 2 = 14; 14 - 7.865 + 12.59 = 18.7
        assert_eq!(metrics.string_y(29), 18);
    }
}
