// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/laf/LafManagerImpl.kt (the
// editor schemes used with the themes).

//! The active theme as a gpui global.

use std::collections::BTreeMap;
use std::sync::Arc;

use gpui::{App, BorrowAppContext as _, Edges, Global, Hsla, Pixels, Rgba, SharedString, px};
use jolt_theme::{Color, EditorColorsScheme, Insets, Os, Size, TextAttributes, ThemeError, UiDefaults, UiTheme, UserSchemes};

/// The theme the application paints with, plus the user's appearance settings.
pub struct Theme {
    theme: Arc<UiTheme>,
    defaults: UiDefaults,
    icon_palette: Arc<[(Color, Color)]>,
    /// The check box icons' colors by palette key (`UiThemePaletteCheckBoxScope`).
    checkbox_palette: Arc<std::collections::HashMap<String, Color>>,
    /// The editor color scheme (`EditorColorsManager.getGlobalScheme`): the theme's own, or another chosen.
    editor_scheme: Arc<EditorColorsScheme>,
    /// The theme's own scheme, and the one for the UI around the editors: the same one while the user chose no other.
    ui_scheme: Arc<EditorColorsScheme>,
    popup_scheme: Arc<EditorColorsScheme>,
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
    /// The room between letters, as a fraction of the font size.
    pub editor_letter_spacing: Option<f32>,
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

/// The editor color schemes used last with the themes, by theme id, where they aren't the theme's own
/// (`LafManagerImpl.lafToPreviousScheme`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemesOfThemes(pub BTreeMap<String, String>);

impl Global for SchemesOfThemes {}

impl SchemesOfThemes {
    /// `getPreviousSchemeForLaf`.
    pub fn of(theme: &str, cx: &App) -> Option<String> {
        cx.try_global::<Self>()?.0.get(theme).filter(|name| ColorSchemes::exists(name, cx)).cloned()
    }

    /// `rememberSchemeForLaf`: `scheme` as the one to use with the theme in use.
    pub fn remember(scheme: &str, cx: &mut App) {
        let Some(theme) = cx.try_global::<Theme>() else { return };
        let id = theme.id().to_owned();
        let own = theme.theme.editor_scheme_or_default() == scheme;
        let mut schemes = cx.try_global::<Self>().cloned().unwrap_or_default();
        if own {
            schemes.0.remove(&id);
        } else {
            schemes.0.insert(id, scheme.to_owned());
        }
        cx.set_global(schemes);
    }
}

/// The user's editor color schemes: the bundled ones as changed, and the user's own (`EditorColorsManager`).
#[derive(Clone, Default)]
pub struct ColorSchemes(pub Arc<UserSchemes>);

impl Global for ColorSchemes {}

impl ColorSchemes {
    pub fn get(cx: &App) -> Arc<UserSchemes> {
        cx.try_global::<Self>().map(|schemes| schemes.0.clone()).unwrap_or_default()
    }

    /// Uses these schemes from now on, and the one called `name` in the editors.
    pub fn set(schemes: UserSchemes, name: &str, cx: &mut App) {
        cx.set_global(Self(Arc::new(schemes)));
        Theme::load_editor_scheme(name, cx);
    }

    /// The scheme called `name`, as the user changed it.
    pub fn load(name: &str, cx: &App) -> Result<Arc<EditorColorsScheme>, ThemeError> {
        Self::get(cx).load(name, Os::current())
    }

    /// Whether there is a scheme called `name`.
    pub fn exists(name: &str, cx: &App) -> bool {
        jolt_theme::EDITOR_SCHEMES.iter().any(|(bundled, _)| *bundled == name) || Self::get(cx).get(name).is_some()
    }

    /// The schemes that lists show.
    pub fn shown(cx: &App) -> Vec<jolt_theme::SchemeGroup> {
        jolt_theme::shown_editor_schemes(&Self::get(cx), Os::current())
    }
}

impl Theme {
    pub fn load(id: &str, compact: bool) -> Result<Self, ThemeError> {
        let theme = jolt_theme::load_theme(id, Os::current())?;
        Ok(Self::new(theme, None, &UserSchemes::default(), compact, false, 0))
    }

    /// With the editor scheme named, or the theme's own.
    fn new(theme: UiTheme, scheme: Option<&str>, schemes: &UserSchemes, compact: bool, alternative: bool, generation: u64) -> Self {
        let defaults = UiDefaults::from_theme(&theme, compact, alternative);
        let icon_palette = theme.icon_color_palette().into();
        let checkbox_palette = Arc::new(theme.checkbox_palette(jolt_icons::checkbox::PALETTE_NAMES));
        let [editor_scheme, ui_scheme, popup_scheme] = load_editor_schemes(&theme, scheme, schemes);
        Self {
            theme: Arc::new(theme),
            defaults,
            icon_palette,
            checkbox_palette,
            editor_scheme,
            ui_scheme,
            popup_scheme,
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
            editor_letter_spacing: None,
            editor_ligatures: false,
            editor_weight: gpui::FontWeight::NORMAL,
            editor_bold_weight: gpui::FontWeight::BOLD,
            editor_fallback: None,
            editor_features: Vec::new(),
        }
    }

    /// Loads the theme with `id` and makes it the active one, with the editor scheme used with it last. The scheme in use is kept
    /// for the theme it was used with (`setLookAndFeelImpl`).
    pub fn set(id: &str, cx: &mut App) -> Result<(), ThemeError> {
        if let Some(scheme) = cx.try_global::<Theme>().map(|theme| theme.editor_scheme.name.clone()) {
            SchemesOfThemes::remember(&scheme, cx);
        }
        let scheme = SchemesOfThemes::of(id, cx);
        Self::set_with(id, scheme.as_deref(), cx)
    }

    /// Makes the theme with `id` the active one and keeps the editor scheme (`lockEditorScheme`).
    pub fn set_keeping_scheme(id: &str, cx: &mut App) -> Result<(), ThemeError> {
        let scheme = cx.try_global::<Theme>().map(|theme| theme.editor_scheme.name.clone());
        Self::set_with(id, scheme.as_deref(), cx)
    }

    /// `EditorColorsManager.setGlobalScheme`.
    pub fn set_editor_scheme(name: &str, cx: &mut App) {
        if cx.try_global::<Theme>().is_some_and(|current| current.editor_scheme.name != name) {
            Self::load_editor_scheme(name, cx);
        }
    }

    fn load_editor_scheme(name: &str, cx: &mut App) {
        let Some(current) = cx.try_global::<Theme>() else { return };
        let schemes = load_editor_schemes(&current.theme, Some(name), &ColorSchemes::get(cx));
        cx.update_global::<Theme, _>(|theme, _| {
            [theme.editor_scheme, theme.ui_scheme, theme.popup_scheme] = schemes;
            theme.generation += 1;
        });
        cx.refresh_windows();
    }

    /// Uses the theme's values for compact mode (`UISettings.compactMode`), with the metrics that depend on
    /// [`Theme::is_compact`], and those for tool windows with a background of their own
    /// (`UISettings.differentToolwindowBackground`), or not.
    pub fn set_variant(compact: bool, alternative: bool, cx: &mut App) {
        let current = cx.try_global::<Theme>().filter(|current| (current.compact, current.alternative) != (compact, alternative));
        let Some((id, scheme)) = current.map(|current| (current.id().to_owned(), current.editor_scheme.name.clone())) else { return };
        if let Err(error) = Self::set_variant_with(&id, Some(&scheme), compact, alternative, cx) {
            log::error!("cannot reload theme {id:?}: {error}");
        }
    }

    fn set_with(id: &str, scheme: Option<&str>, cx: &mut App) -> Result<(), ThemeError> {
        let (compact, alternative) = cx.try_global::<Theme>().map_or((false, false), |current| (current.compact, current.alternative));
        Self::set_variant_with(id, scheme, compact, alternative, cx)
    }

    fn set_variant_with(id: &str, scheme: Option<&str>, compact: bool, alternative: bool, cx: &mut App) -> Result<(), ThemeError> {
        let theme = jolt_theme::load_theme(id, Os::current())?;
        let generation = cx.try_global::<Theme>().map_or(0, |current| current.generation + 1);
        let mut next = Self::new(theme, scheme, &ColorSchemes::get(cx), compact, alternative, generation);
        if let Some(current) = cx.try_global::<Theme>() {
            next.ui_font_family = current.ui_font_family.clone();
            next.ui_font_size = current.ui_font_size;
            next.editor_font_family = current.editor_font_family.clone();
            next.editor_font_size = current.editor_font_size;
            next.editor_line_spacing = current.editor_line_spacing;
            next.editor_letter_spacing = current.editor_letter_spacing;
            next.editor_ligatures = current.editor_ligatures;
            next.editor_weight = current.editor_weight;
            next.editor_bold_weight = current.editor_bold_weight;
            next.editor_fallback = current.editor_fallback.clone();
            next.editor_features = current.editor_features.clone();
        }
        crate::fonts::detect_ui_fractional_metrics_again();
        cx.set_global(next);
        cx.refresh_windows();
        Ok(())
    }

    /// How far the editor's lines are apart, as a factor of the font's height (`FontPreferences.DEFAULT_LINE_SPACING` where nothing
    /// says so).
    pub fn line_spacing(&self) -> f32 {
        self.editor_line_spacing.or_else(|| self.editor_scheme.line_spacing()).unwrap_or(1.2)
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

    /// The filter for the texts of a component that draws itself grayed (`UIUtil.getTextGrayFilter`).
    pub fn text_gray_filter(&self) -> jolt_icons::GrayFilter {
        let filter = self.defaults.string("text.grayFilter").and_then(jolt_icons::GrayFilter::parse);
        filter.unwrap_or_else(|| jolt_icons::GrayFilter::new(20, 0, 100))
    }

    /// Whether the theme asks for the Islands frame (`Islands` = 1).
    pub fn is_islands(&self) -> bool {
        self.defaults.int("Islands") == Some(1)
    }

    /// The name of the editor scheme the theme comes with (`isDefaultForTheme`).
    pub fn own_editor_scheme(&self) -> &str {
        self.theme.editor_scheme_or_default()
    }

    pub fn editor_scheme(&self) -> &Arc<EditorColorsScheme> {
        &self.editor_scheme
    }

    /// The scheme that comes with the theme, whichever the editors have (`EditorColorsManager.getSchemeForCurrentUITheme`): the
    /// colors of files' names by their status, one-line fields.
    pub fn ui_scheme(&self) -> &Arc<EditorColorsScheme> {
        &self.ui_scheme
    }

    /// The scheme for what shows code outside the editors, such as documentation (`EditorColorsUtil.getGlobalOrDefaultColorScheme`):
    /// the editors' where it is as dark or as light as the theme.
    pub fn popup_scheme(&self) -> &Arc<EditorColorsScheme> {
        &self.popup_scheme
    }

    /// Whether the editors' scheme is as dark or as light as the theme.
    pub fn scheme_suits_theme(&self) -> bool {
        is_dark(&self.editor_scheme) == self.is_dark()
    }

    /// A color of the editor color scheme, such as `CARET_ROW_COLOR`.
    pub fn scheme_color(&self, key: &str) -> Option<Hsla> {
        self.editor_scheme.color(key).map(hsla)
    }

    /// Text attributes of the editor color scheme, such as `TEXT`.
    pub fn scheme_attributes(&self, key: &str) -> Option<&TextAttributes> {
        self.editor_scheme.attributes_or_fallback(key)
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

/// `ColorUtil.isDark` of a scheme's background.
fn is_dark(scheme: &EditorColorsScheme) -> bool {
    crate::color_util::is_dark(hsla(scheme.default_background()))
}

/// The editors' scheme, the theme's own and the one for the UI around the editors ([`Theme::popup_scheme`]).
fn load_editor_schemes(theme: &UiTheme, name: Option<&str>, schemes: &UserSchemes) -> [Arc<EditorColorsScheme>; 3] {
    let chosen = load_editor_scheme(theme, name, schemes);
    let own = if chosen.name == theme.editor_scheme_or_default() { chosen.clone() } else { load_editor_scheme(theme, None, schemes) };
    let popup = match is_dark(&chosen) == theme.is_dark() {
        true => chosen.clone(),
        false => load_editor_scheme(theme, Some(if theme.is_dark() { "Darcula" } else { "Default" }), schemes),
    };
    [chosen, own, popup]
}

/// The scheme named, or the one the theme names, else the bundled default for its brightness (`EditorColorsManagerImpl`
/// falls back to Darcula for dark themes and Default for light ones).
fn load_editor_scheme(theme: &UiTheme, name: Option<&str>, schemes: &UserSchemes) -> Arc<EditorColorsScheme> {
    let fallback = if theme.is_dark() { "Darcula" } else { "Default" };
    let name = name.unwrap_or(theme.editor_scheme_or_default());
    schemes
        .load(name, Os::current())
        .or_else(|error| {
            log::warn!("cannot load editor scheme {name:?}: {error}");
            schemes.load(fallback, Os::current())
        })
        .unwrap_or_default()
}

/// Converts a theme color to gpui's color type.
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
        // Those that are no feature's name turn nothing on.
        let asked = features.iter().filter_map(|tag| Some((tag.parse().ok()?, 1)));
        font.features = gpui::FontFeatures::new(font.features.tag_value_list().iter().copied().chain(asked));
    }
    if let Some(fallback) = fallback {
        font.fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![fallback.to_string()]));
    }
    font
}

/// An editor font, with or without ligatures.
pub fn editor_font(family: &SharedString, ligatures: bool) -> gpui::Font {
    let on = u32::from(ligatures);
    gpui::Font {
        features: gpui::FontFeatures::new([(gpui::FontFeatureTag::CALT, on), (crate::fonts::LIGA, on)]),
        ..gpui::font(family.clone())
    }
}
