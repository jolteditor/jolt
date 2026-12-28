//! Fonts bundled with Jolt, both licensed under the SIL Open Font License 1.1 (see the `OFL.txt` next
//! to each): Inter, the New UI's UI font, and JetBrains Mono, IntelliJ's default editor font.

use std::borrow::Cow;

use gpui::{App, FontFeatureTag, GenericFontFamily, Pixels, SharedString, px};

/// The family name of the bundled UI font. The New UI uses Inter at 13 (`LafManagerImpl.useInterFont`).
pub const UI_FONT_FAMILY: &str = "Inter";

/// The family name of the bundled editor font.
pub const EDITOR_FONT_FAMILY: &str = "JetBrains Mono";

/// The family of Java's logical font `Font.SANS_SERIF`. On Linux Java asks fontconfig, which has the desktop's.
pub fn sans_serif(cx: &App) -> SharedString {
    if cfg!(target_os = "macos") {
        "Lucida Grande".into()
    } else if cfg!(target_os = "windows") {
        "Arial".into()
    } else {
        cx.text_system().generic_font_family(GenericFontFamily::SansSerif).unwrap_or(UI_FONT_FAMILY.into())
    }
}

/// The family of Java's logical font `Font.MONOSPACED`. On Linux Java asks fontconfig too.
pub fn monospaced(cx: &App) -> SharedString {
    if cfg!(target_os = "macos") {
        "Menlo".into()
    } else if cfg!(target_os = "windows") {
        "Courier New".into()
    } else {
        cx.text_system().generic_font_family(GenericFontFamily::Monospace).unwrap_or(EDITOR_FONT_FAMILY.into())
    }
}

/// `JBUIScale.DEF_SYSTEM_FONT_SIZE`, which `computeSystemFontDataForMacOs` changes: what `getFontScale` is relative to.
pub const SYSTEM_FONT_SIZE: f32 = if cfg!(target_os = "macos") { 13. } else { 12. };

/// `JBUIScale.getFontScale`: how much larger than the system's font one of `size` is, by which what goes with it grows.
pub fn font_scale(size: gpui::Pixels) -> f32 {
    f32::from(size) / SYSTEM_FONT_SIZE
}

const FONTS: &[&[u8]] = &[
    include_bytes!("../fonts/inter/Inter-Regular.otf"),
    include_bytes!("../fonts/inter/Inter-Italic.otf"),
    include_bytes!("../fonts/inter/Inter-SemiBold.otf"),
    include_bytes!("../fonts/inter/Inter-SemiBoldItalic.otf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Thin.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ThinItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraLight.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraLightItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Light.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-LightItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Regular.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Italic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Medium.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-MediumItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-SemiBold.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-SemiBoldItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Bold.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-BoldItalic.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraBold.ttf"),
    include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraBoldItalic.ttf"),
];

/// The bundled fonts' files.
pub(crate) fn bundled_files() -> &'static [&'static [u8]] {
    FONTS
}

/// The bundled editor font's files, by weight (100 to 800), not italic: their OpenType features
/// are read from them.
const EDITOR_FONT_WEIGHTS: &[(u16, &[u8])] = &[
    (100, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Thin.ttf")),
    (200, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraLight.ttf")),
    (300, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Light.ttf")),
    (400, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Regular.ttf")),
    (500, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Medium.ttf")),
    (600, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-SemiBold.ttf")),
    (700, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-Bold.ttf")),
    (800, include_bytes!("../fonts/jetbrains-mono/JetBrainsMono-ExtraBold.ttf")),
];

/// The subfamilies of a bundled family that are not italic, with their weights, lightest first
/// (`FontFamilyService.getSubFamilies`); none for other families.
pub fn bundled_subfamilies(family: &str) -> Vec<(&'static str, u16)> {
    if family != EDITOR_FONT_FAMILY {
        return Vec::new();
    }
    const NAMES: [&str; 8] = ["Thin", "ExtraLight", "Light", "Regular", "Medium", "SemiBold", "Bold", "ExtraBold"];
    NAMES.iter().zip(EDITOR_FONT_WEIGHTS).map(|(name, (weight, _))| (*name, *weight)).collect()
}

/// The OpenType substitution features (`GSUB`) of a bundled family's regular font, by tag; none
/// for other families (`JBR.getFontExtensions().getAvailableFeatures`).
pub fn bundled_features(family: &str) -> Vec<String> {
    if family != EDITOR_FONT_FAMILY {
        return Vec::new();
    }
    EDITOR_FONT_WEIGHTS.iter().find(|(weight, _)| *weight == 400).map(|(_, data)| gsub_features(data)).unwrap_or_default()
}

/// The feature tags of a font's `GSUB` table (its FeatureList), each once.
pub fn gsub_features(font: &[u8]) -> Vec<String> {
    let u16_at = |offset: usize| font.get(offset..offset + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let u32_at = |offset: usize| font.get(offset..offset + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let Some(tables) = u16_at(4) else { return Vec::new() };
    let gsub = (0..tables).find_map(|index| {
        let record = 12 + 16 * index;
        (font.get(record..record + 4) == Some(b"GSUB")).then(|| u32_at(record + 8)).flatten()
    });
    let Some(gsub) = gsub else { return Vec::new() };
    let Some(list) = u16_at(gsub + 6).map(|offset| gsub + offset) else { return Vec::new() };
    let count = u16_at(list).unwrap_or(0);
    let mut tags: Vec<String> = Vec::new();
    for index in 0..count {
        let record = list + 2 + 6 * index;
        if let Some(tag) = font.get(record..record + 4).and_then(|tag| std::str::from_utf8(tag).ok())
            && !tags.iter().any(|known| known == tag)
        {
            tags.push(tag.to_owned());
        }
    }
    tags
}

/// A table's offset in a font file, from its table directory.
fn table(font: &[u8], tag: &[u8; 4]) -> Option<usize> {
    let tables = font.get(4..6).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)?;
    (0..tables).find_map(|index| {
        let record = 12 + 16 * index;
        (font.get(record..record + 4) == Some(tag.as_slice()))
            .then(|| font.get(record + 8..record + 12).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize))
            .flatten()
    })
}

/// A font's underline in ems as Java's `LineMetrics` gives it (`getUnderlineOffset` and
/// `getUnderlineThickness`): its offset below the baseline and its thickness. On macOS the JDK's
/// fonts (`CFont`) keep its generic style metrics, a twelfth of the size thick and that over 1.5
/// below the baseline, whatever the font says; elsewhere they come from a TrueType or OpenType
/// font's `post` table over its `head` table's units per em, a negative thickness taken as 0.05
/// and an offset beyond 2 ems as 0.1. None for a family Jolt doesn't bundle, off macOS.
pub fn underline_metrics(family: &str, weight: gpui::FontWeight) -> Option<(f32, f32)> {
    if cfg!(target_os = "macos") {
        let thickness = 1. / 12.;
        return Some((thickness / 1.5, thickness));
    }
    let font = bundled(family, weight)?;
    let i16_at = |offset: usize| font.get(offset..offset + 2).map(|b| i16::from_be_bytes([b[0], b[1]]) as f32);
    let units_per_em = font.get(table(font, b"head")? + 18..).and_then(|b| b.get(..2)).map(|b| u16::from_be_bytes([b[0], b[1]]) as f32)?;
    let post = table(font, b"post")?;
    let (position, thickness) = (i16_at(post + 8)?, i16_at(post + 10)?);
    let thickness = if thickness < 0. { 0.05 } else { thickness / units_per_em };
    let offset = -position / units_per_em;
    Some((if offset.abs() > 2. { 0.1 } else { offset }, thickness))
}

/// The file of the font whose outlines stand for those of `family`: its own if it is bundled, else the interface's.
pub(crate) fn outlines(family: &str, weight: gpui::FontWeight) -> &'static [u8] {
    bundled(family, weight).unwrap_or(FONTS[0])
}

/// The bundled font of `family` nearest `weight`.
fn bundled(family: &str, weight: gpui::FontWeight) -> Option<&'static [u8]> {
    if family == UI_FONT_FAMILY {
        Some(if weight.0 >= gpui::FontWeight::SEMIBOLD.0 { FONTS[2] } else { FONTS[0] })
    } else if family == EDITOR_FONT_FAMILY {
        EDITOR_FONT_WEIGHTS.iter().min_by_key(|(w, _)| (*w as f32 - weight.0).abs() as u32).map(|(_, data)| *data)
    } else {
        None
    }
}

/// A font's strikeout in ems as Java's `LineMetrics` gives it: its offset above the baseline and its thickness, from
/// the font's `OS/2` table. None on macOS, where fonts keep Java's generic metrics ([`underline_metrics`]), and for a
/// family Jolt doesn't bundle.
pub fn strikeout_metrics(family: &str, weight: gpui::FontWeight) -> Option<(f32, f32)> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let font = bundled(family, weight)?;
    let i16_at = |offset: usize| font.get(offset..offset + 2).map(|b| i16::from_be_bytes([b[0], b[1]]) as f32);
    let units_per_em = i16_at(table(font, b"head")? + 18)?;
    let os2 = table(font, b"OS/2")?;
    let (thickness, position) = (i16_at(os2 + 26)?, i16_at(os2 + 28)?);
    Some((position / units_per_em, thickness / units_per_em))
}

/// Registers the bundled fonts with gpui's text system.
pub fn load(cx: &App) {
    if let Err(error) = cx.text_system().add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect()) {
        log::error!("cannot load the bundled fonts: {error:#}");
    }
}

/// Whether UI text is laid out with fractional metrics: the IDE's `KEY_FRACTIONALMETRICS` UI
/// default (see [`detect_ui_fractional_metrics`]).
static UI_FRACTIONAL_METRICS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether UI text uses fractional metrics (see [`detect_ui_fractional_metrics`]).
pub fn ui_fractional_metrics() -> bool {
    UI_FRACTIONAL_METRICS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `AppUIUtil.getAdjustedFractionalMetricsValue`, as `LafManagerImpl` puts it in the UI defaults:
/// on macOS, integer metrics when the default screen is at a scale of 1, else
/// `UISettings.getPreferredFractionalMetricsValue` (on from Catalina); elsewhere the preferred
/// value, which is off unless the runtime is given a subpixel resolution
/// (`FontSubpixelResolution.ENABLED`). Decided before any text is laid out, as the look and
/// feel is set up as the IDE starts, and again with every theme ([`detect_ui_fractional_metrics_again`]).
pub fn detect_ui_fractional_metrics() {
    FOLLOWS_DEFAULT_SCREEN.store(true, std::sync::atomic::Ordering::Relaxed);
    let pretended = *PRETENDED_SCREEN_SCALE.lock().unwrap();
    let scale = pretended.or_else(default_screen_scale);
    UI_FRACTIONAL_METRICS.store(scale.is_some_and(|scale| scale != 1.), std::sync::atomic::Ordering::Relaxed);
}

/// Whether the metrics are the default screen's. Without the application's own platform, as in tests, they stay integer.
static FOLLOWS_DEFAULT_SCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `LafManagerImpl.updateUI` decides them again, as another screen may be the default one by now: with another theme, font or scale of
/// the UI. The windows' own screens don't count.
pub fn detect_ui_fractional_metrics_again() {
    if FOLLOWS_DEFAULT_SCREEN.load(std::sync::atomic::Ordering::Relaxed) {
        detect_ui_fractional_metrics();
    }
}

static PRETENDED_SCREEN_SCALE: std::sync::Mutex<Option<f64>> = std::sync::Mutex::new(None);

/// Takes the default screen for one with this scale the next time that the metrics are decided, for the debug port.
pub fn pretend_default_screen_scale(scale: Option<f64>) {
    *PRETENDED_SCREEN_SCALE.lock().unwrap() = scale;
}

/// The default screen's scale (`GraphicsEnvironment.getDefaultScreenDevice`, the main display on
/// macOS: the first of `NSScreen.screens`).
#[cfg(target_os = "macos")]
fn default_screen_scale() -> Option<f64> {
    let marker = objc2::MainThreadMarker::new()?;
    let screens = objc2_app_kit::NSScreen::screens(marker);
    screens.firstObject().map(|screen| screen.backingScaleFactor())
}

#[cfg(not(target_os = "macos"))]
fn default_screen_scale() -> Option<f64> {
    None
}

/// `UIUtil.getFontSize(FontSize.SMALL)`.
pub fn small_font_size(size: Pixels) -> Pixels {
    (size - px(2.)).max(px(11.))
}

/// `RelativeFont.scale`: a font size `offset` steps larger (or smaller, below 0), each a factor of
/// `RelativeFont.MULTIPLIER`. An `...fontSizeOffset` read by `RelativeFont.fromResource` counts these, not points.
pub fn relative_size(size: Pixels, offset: i32) -> Pixels {
    const MULTIPLIER: f32 = 1.09;
    size * MULTIPLIER.powi(offset)
}

const KERN: FontFeatureTag = FontFeatureTag::expect_valid(*b"kern");
/// Standard ligatures.
pub(crate) const LIGA: FontFeatureTag = FontFeatureTag::expect_valid(*b"liga");

/// The OpenType features of UI text. Java2D lays out text without any (no kerning, ligatures or
/// contextual alternates) unless a font asks for them, and IntelliJ's UI fonts don't.
///
/// Their order tells the text system the metrics ([`ui_fractional_metrics`]). It decides once for a font, so with other metrics the UI
/// has another font.
pub fn ui_font_features() -> gpui::FontFeatures {
    if ui_fractional_metrics() { rounded_ui_font_features() } else { integer_ui_font_features() }
}

/// The features of UI text with fractional metrics whose lines are as wide as Swing's: `FontMetrics.stringWidth`'s rounded sum.
pub(crate) fn rounded_ui_font_features() -> gpui::FontFeatures {
    gpui::FontFeatures::new([(KERN, 0), (LIGA, 0), (FontFeatureTag::CALT, 0)])
}

/// The UI font as a gpui font, with [`ui_font_features`].
pub fn ui_font(family: &gpui::SharedString) -> gpui::Font {
    gpui::Font { features: ui_font_features(), ..gpui::font(family.clone()) }
}

/// Whether text painters that set up their graphics through `UISettings.setupAntialiasing` (the
/// empty editor text among them) draw with fractional metrics: `getPreferredFractionalMetricsValue`
/// with the default settings, on from macOS Catalina, and elsewhere only with greyscale
/// antialiasing, where the IDE's text is antialiased subpixel by default.
pub fn painter_fractional_metrics() -> bool {
    cfg!(target_os = "macos")
}

/// The features of UI text drawn with fractional metrics: the same as [`rounded_ui_font_features`], listed in
/// another order, so that the text system tells this text apart and keeps its exact advances
/// (`integer_metrics`).
pub fn fractional_ui_font_features() -> gpui::FontFeatures {
    gpui::FontFeatures::new([(FontFeatureTag::CALT, 0), (LIGA, 0), (KERN, 0)])
}

/// The features of UI text drawn with integer metrics, whatever the UI's own are: the same in one more order.
pub(crate) fn integer_ui_font_features() -> gpui::FontFeatures {
    gpui::FontFeatures::new([(LIGA, 0), (KERN, 0), (FontFeatureTag::CALT, 0)])
}

/// The UI font of a component that draws its text itself without setting up its graphics (`Graphics.drawString` with
/// `FRACTIONALMETRICS_DEFAULT`): laid out with integer metrics, as wide as `text_metrics::integer_string_width`.
pub fn integer_ui_font(family: &gpui::SharedString) -> gpui::Font {
    gpui::Font { features: integer_ui_font_features(), ..gpui::font(family.clone()) }
}

/// The feature that marks a font's text as drawn into an image: a stylistic set left off, as it is
/// anyway, so the glyphs don't change but the font gets an id of its own (gpui keys fonts by their
/// features), which the text system rasterizes as an image's text (see `integer_metrics`).
const IMAGE_TEXT_MARK: FontFeatureTag = FontFeatureTag::expect_valid(*b"ss20");

/// `font` for text Java2D draws into an image (a `BufferedImage`) rather than on screen, as the
/// icons it generates from text: CoreGraphics smooths text only on screen (font smoothing, which
/// thickens the glyphs), so an image's text is thinner. On Windows it has no ClearType.
pub fn image_text_font(font: gpui::Font) -> gpui::Font {
    let features = font.features.tag_value_list().iter().copied().chain([(IMAGE_TEXT_MARK, 0)]);
    gpui::Font { features: gpui::FontFeatures::new(features), ..font }
}

/// Whether [`image_text_font`] marked the features, and the features without the mark.
pub(crate) fn image_text_mark(features: &gpui::FontFeatures) -> (bool, gpui::FontFeatures) {
    match features.tag_value_list() {
        [unmarked @ .., (IMAGE_TEXT_MARK, 0)] => (true, gpui::FontFeatures::new(unmarked.iter().copied())),
        _ => (false, features.clone()),
    }
}

/// The UI font laid out with fractional metrics, as `GraphicsUtil.fontMetrics` measures it.
pub fn fractional_ui_font(family: &gpui::SharedString) -> gpui::Font {
    gpui::Font { features: fractional_ui_font_features(), ..gpui::font(family.clone()) }
}

/// The UI font of a painter that sets up its graphics through `UISettings.setupAntialiasing`: laid
/// out with fractional metrics where [`painter_fractional_metrics`] says so.
pub fn painter_font(family: &gpui::SharedString) -> gpui::Font {
    if painter_fractional_metrics() { fractional_ui_font(family) } else { ui_font(family) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_editor_fonts_features() {
        let features = bundled_features(EDITOR_FONT_FAMILY);
        for tag in ["zero", "ss01", "ss20", "cv01", "cv99", "calt"] {
            assert!(features.iter().any(|feature| feature == tag), "{tag} missing from {features:?}");
        }
        assert!(bundled_features("Menlo").is_empty());
    }

    #[test]
    fn lists_the_editor_fonts_weights() {
        let weights: Vec<u16> = bundled_subfamilies(EDITOR_FONT_FAMILY).iter().map(|(_, weight)| *weight).collect();
        assert_eq!(weights, [100, 200, 300, 400, 500, 600, 700, 800]);
    }
}
