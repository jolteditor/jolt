//! The active theme as a gpui global.

use std::sync::Arc;

use gpui::{App, Edges, Global, Hsla, Pixels, Rgba, SharedString, px};
use jolt_theme::{Color, EditorColorsScheme, Insets, Os, Size, TextAttributes, ThemeError, UiDefaults, UiTheme};

/// The theme the application paints with, plus the user's appearance settings.
pub struct Theme {
    theme: Arc<UiTheme>,
    defaults: UiDefaults,
    icon_palette: Arc<[(Color, Color)]>,
    /// The check box icons' colors by palette key (`UiThemePaletteCheckBoxScope`).
    checkbox_palette: Arc<std::collections::HashMap<String, Color>>,
    /// The editor color scheme the theme names (`editorScheme`).
    editor_scheme: Arc<EditorColorsScheme>,
    compact: bool,
    /// The tool windows have a background of their own.
    alternative: bool,
    /// Bumped on every change, so caches keyed by it (such as rendered icons) go stale.
    generation: u64,
    pub ui_font_family: SharedString,
    pub ui_font_size: Pixels,
    pub editor_font_family: SharedString,
    pub editor_font_size: Pixels,
    /// The editor's line spacing (`AppEditorFontOptions.LINE_SPACING`); none for the color
    /// scheme's, or 1.2.
    pub editor_line_spacing: Option<f32>,
    /// `AppEditorFontOptions.USE_LIGATURES`, off by default.
    pub editor_ligatures: bool,
    /// The editor font's main and bold weights (`FONT_REGULAR_SUB_FAMILY`, `FONT_BOLD_SUB_FAMILY`).
    pub editor_weight: gpui::FontWeight,
    pub editor_bold_weight: gpui::FontWeight,
    /// The fallback font (`SECONDARY_FONT_FAMILY`), for characters the editor font lacks.
    pub editor_fallback: Option<SharedString>,
    /// The OpenType features turned on (`CHARACTER_VARIANTS`), such as `zero` or `ss01`.
    pub editor_features: Vec<String>,
}

impl Global for Theme {}

impl Theme {
    pub fn load(id: &str, compact: bool) -> Result<Self, ThemeError> {
        let theme = jolt_theme::load_theme(id, Os::current())?;
        Ok(Self::new(theme, compact, false, 0))
    }

    fn new(theme: UiTheme, compact: bool, alternative: bool, generation: u64) -> Self {
        let defaults = UiDefaults::from_theme(&theme, compact, alternative);
        let icon_palette = theme.icon_color_palette().into();
        let checkbox_palette = Arc::new(theme.checkbox_palette(jolt_icons::checkbox::PALETTE_NAMES));
        let editor_scheme = Arc::new(load_editor_scheme(&theme));
        Self {
            theme: Arc::new(theme),
            defaults,
            icon_palette,
            checkbox_palette,
            editor_scheme,
            compact,
            alternative,
            generation,
            // The New UI uses Inter at 13 on every platform (`LafManagerImpl.useInterFont`).
            ui_font_family: crate::fonts::UI_FONT_FAMILY.into(),
            ui_font_size: px(13.),
            // IntelliJ's default editor font, bundled (see `fonts`).
            editor_font_family: crate::fonts::EDITOR_FONT_FAMILY.into(),
            editor_font_size: px(13.),
            editor_line_spacing: None,
            editor_ligatures: false,
            editor_weight: gpui::FontWeight::NORMAL,
            editor_bold_weight: gpui::FontWeight::BOLD,
            editor_fallback: None,
            editor_features: Vec::new(),
        }
    }

    /// Loads the theme with `id` and makes it the active one.
    pub fn set(id: &str, cx: &mut App) -> Result<(), ThemeError> {
        let (compact, alternative) = cx.try_global::<Theme>().map_or((false, false), |current| (current.compact, current.alternative));
        Self::set_with(id, compact, alternative, cx)
    }

    /// Uses the theme's values for compact mode (`UISettings.compactMode`), with the metrics that depend on
    /// [`Theme::is_compact`], and those for tool windows with a background of their own
    /// (`UISettings.differentToolwindowBackground`), or not.
    pub fn set_variant(compact: bool, alternative: bool, cx: &mut App) {
        let current = cx.try_global::<Theme>().filter(|current| (current.compact, current.alternative) != (compact, alternative));
        let Some(id) = current.map(|current| current.id().to_owned()) else { return };
        if let Err(error) = Self::set_with(&id, compact, alternative, cx) {
            log::error!("cannot reload theme {id:?}: {error}");
        }
    }

    fn set_with(id: &str, compact: bool, alternative: bool, cx: &mut App) -> Result<(), ThemeError> {
        let theme = jolt_theme::load_theme(id, Os::current())?;
        let generation = cx.try_global::<Theme>().map_or(0, |current| current.generation + 1);
        let mut next = Self::new(theme, compact, alternative, generation);
        if let Some(current) = cx.try_global::<Theme>() {
            next.ui_font_family = current.ui_font_family.clone();
            next.ui_font_size = current.ui_font_size;
            next.editor_font_family = current.editor_font_family.clone();
            next.editor_font_size = current.editor_font_size;
            next.editor_line_spacing = current.editor_line_spacing;
            next.editor_ligatures = current.editor_ligatures;
            next.editor_weight = current.editor_weight;
            next.editor_bold_weight = current.editor_bold_weight;
            next.editor_fallback = current.editor_fallback.clone();
            next.editor_features = current.editor_features.clone();
        }
        cx.set_global(next);
        cx.refresh_windows();
        Ok(())
    }

    /// The editor font: its family and main weight, ligatures (the `calt` and `liga` features)
    /// on or off, the chosen features and the fallback font.
    pub fn editor_font(&self) -> gpui::Font {
        styled_editor_font(
            &self.editor_font_family,
            self.editor_ligatures,
            self.editor_weight,
            &self.editor_features,
            self.editor_fallback.as_ref(),
        )
    }

    /// The editor font for bold text, at the bold weight.
    pub fn editor_bold_font(&self) -> gpui::Font {
        gpui::Font { weight: self.editor_bold_weight, ..self.editor_font() }
    }

    pub fn id(&self) -> &str {
        &self.theme.id
    }

    pub fn name(&self) -> &str {
        self.theme.name()
    }

    pub fn is_dark(&self) -> bool {
        self.theme.is_dark()
    }

    pub fn is_compact(&self) -> bool {
        self.compact
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn defaults(&self) -> &UiDefaults {
        &self.defaults
    }

    pub fn checkbox_palette(&self) -> &std::collections::HashMap<String, Color> {
        &self.checkbox_palette
    }

    pub fn icon_palette(&self) -> &[(Color, Color)] {
        &self.icon_palette
    }

    /// The filter for disabled icons: the theme's `grayFilter` (`UIUtil.getGrayFilter`).
    pub fn gray_filter(&self) -> jolt_icons::GrayFilter {
        self.defaults.string("grayFilter").and_then(jolt_icons::GrayFilter::parse).unwrap_or_default()
    }

    /// Whether the theme asks for the Islands frame (`Islands` = 1).
    pub fn is_islands(&self) -> bool {
        self.defaults.int("Islands") == Some(1)
    }

    pub fn editor_scheme(&self) -> &Arc<EditorColorsScheme> {
        &self.editor_scheme
    }

    /// A color of the editor color scheme, such as `CARET_ROW_COLOR`.
    pub fn scheme_color(&self, key: &str) -> Option<Hsla> {
        self.editor_scheme.color(key).map(hsla)
    }

    /// Text attributes of the editor color scheme, such as `TEXT`.
    pub fn scheme_attributes(&self, key: &str) -> Option<&TextAttributes> {
        self.editor_scheme.attributes(key)
    }

    pub fn color_opt(&self, key: &str) -> Option<Hsla> {
        self.defaults.color(key).map(hsla)
    }

    /// `UIManager.getColor`: the color set for `key`, without the theme's `*.suffix` rules that
    /// `JBColor.namedColor` falls back to.
    pub fn exact_color(&self, key: &str) -> Option<Hsla> {
        self.defaults.exact_color(key).map(hsla)
    }

    /// The color for `key`, or `fallback` (`0xRRGGBB`) when the theme has none, like
    /// `JBColor.namedColor(key, fallback)`.
    pub fn color_or(&self, key: &str, fallback: u32) -> Hsla {
        self.color_opt(key).unwrap_or_else(|| hsla(Color::from_rgb(fallback)))
    }

    /// The color for `key`, trying each key in turn and then `fallback`.
    pub fn color_chain(&self, keys: &[&str], fallback: u32) -> Hsla {
        keys.iter().find_map(|key| self.color_opt(key)).unwrap_or_else(|| hsla(Color::from_rgb(fallback)))
    }

    /// `UISettings.overrideLafFonts`: whether the interface has another font than the theme's.
    pub fn has_custom_font(&self) -> bool {
        self.ui_font_family.as_ref() != crate::fonts::UI_FONT_FAMILY || self.ui_font_size != px(13.)
    }

    /// `JBUI.getFontWithSizeOffset`: the label font's size and what the theme adds to it.
    pub(crate) fn font_size_with_offset(&self, key: &str) -> Pixels {
        self.ui_font_size + self.px(key, 0)
    }

    /// `JBUI.getInt(key, default)` in pixels.
    pub fn px(&self, key: &str, default: i32) -> Pixels {
        px(self.defaults.int(key).unwrap_or(default) as f32)
    }

    pub fn int(&self, key: &str, default: i32) -> i32 {
        self.defaults.int(key).unwrap_or(default)
    }

    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.defaults.bool(key).unwrap_or(default)
    }

    pub fn float(&self, key: &str, default: f32) -> f32 {
        self.defaults.float(key).unwrap_or(default)
    }

    pub fn insets(&self, key: &str, default: Insets) -> Edges<Pixels> {
        edges(self.defaults.insets(key).unwrap_or(default))
    }

    pub fn size(&self, key: &str, default: Size) -> gpui::Size<Pixels> {
        let size = self.defaults.size(key).unwrap_or(default);
        gpui::size(px(size.width as f32), px(size.height as f32))
    }
}

/// Converts a theme color to gpui's color type.
/// The scheme a theme names, else the bundled default for its brightness (`EditorColorsManagerImpl`
/// falls back to Darcula for dark themes and Default for light ones).
fn load_editor_scheme(theme: &UiTheme) -> EditorColorsScheme {
    let fallback = if theme.is_dark() { "Darcula" } else { "Default" };
    let name = theme.editor_scheme().unwrap_or(fallback);
    jolt_theme::load_editor_scheme(name, Os::current())
        .or_else(|error| {
            log::warn!("cannot load editor scheme {name:?}: {error}");
            jolt_theme::load_editor_scheme(fallback, Os::current())
        })
        .unwrap_or_default()
}

pub fn hsla(color: Color) -> Hsla {
    Rgba { r: color.r as f32 / 255.0, g: color.g as f32 / 255.0, b: color.b as f32 / 255.0, a: color.a as f32 / 255.0 }.into()
}

pub fn edges(insets: Insets) -> Edges<Pixels> {
    Edges { top: px(insets.top as f32), left: px(insets.left as f32), bottom: px(insets.bottom as f32), right: px(insets.right as f32) }
}

/// Access to the active [`Theme`].
pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        self.global::<Theme>()
    }
}

/// An editor font at a weight, with the OpenType features turned on and a fallback font.
pub fn styled_editor_font(
    family: &SharedString,
    ligatures: bool,
    weight: gpui::FontWeight,
    features: &[String],
    fallback: Option<&SharedString>,
) -> gpui::Font {
    let mut font = editor_font(family, ligatures);
    font.weight = weight;
    if !features.is_empty() {
        let mut all = font.features.0.as_ref().clone();
        all.extend(features.iter().map(|tag| (tag.clone(), 1)));
        font.features = gpui::FontFeatures(Arc::new(all));
    }
    if let Some(fallback) = fallback {
        font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![fallback.to_string()]));
    }
    font
}

/// An editor font, with or without ligatures.
pub fn editor_font(family: &SharedString, ligatures: bool) -> gpui::Font {
    let on = u32::from(ligatures);
    gpui::Font { features: gpui::FontFeatures(Arc::new(vec![("calt".into(), on), ("liga".into(), on)])), ..gpui::font(family.clone()) }
}
