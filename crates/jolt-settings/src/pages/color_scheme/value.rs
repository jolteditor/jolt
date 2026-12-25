// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontOptions.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontDescription.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorAndFontDescriptionPanel.kt

//! What a scheme has for an option of a color page, and what of it the user changed.

use jolt_theme::{Color, EditorColorsScheme, EffectType, FontStyle, OwnAttributes, OwnColor, TextAttributes};
use jolt_ui::color_util;

use super::model::{ColorKind, OptionKind, SchemeOption};

/// WCAG's minimum contrast ratio for normal text.
const MIN_CONTRAST_RATIO: f64 = 4.5;

/// A part of an option that is changed on its own (`ColorAndFontDescription.Channel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Bold,
    Italic,
    Foreground,
    Background,
    ErrorStripe,
    Effects,
}

pub const CHANNELS: [Channel; 6] =
    [Channel::Bold, Channel::Italic, Channel::Foreground, Channel::Background, Channel::ErrorStripe, Channel::Effects];

/// What a scheme has for an option.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Value {
    /// A color key has its color as the foreground or the background.
    pub attributes: TextAttributes,
    /// Whether that is what the fallback key has.
    pub inherited: bool,
}

pub fn is_bold(style: FontStyle) -> bool {
    matches!(style, FontStyle::Bold | FontStyle::BoldItalic)
}

pub fn is_italic(style: FontStyle) -> bool {
    matches!(style, FontStyle::Italic | FontStyle::BoldItalic)
}

pub fn font_style(bold: bool, italic: bool) -> FontStyle {
    match (bold, italic) {
        (false, false) => FontStyle::Plain,
        (true, false) => FontStyle::Bold,
        (false, true) => FontStyle::Italic,
        (true, true) => FontStyle::BoldItalic,
    }
}

impl SchemeOption {
    /// The key it can inherit from.
    pub fn fallback(&self) -> Option<&'static str> {
        match self.kind {
            OptionKind::Attributes => jolt_theme::fallback_attributes_key(self.key),
            OptionKind::Color(_) => jolt_theme::fallback_color_key(self.key),
        }
    }

    /// What the scheme has for it; `dark` is whether the theme is, for a key's own default color.
    pub fn value(&self, scheme: &EditorColorsScheme, dark: bool) -> Value {
        match self.kind {
            OptionKind::Attributes => Value {
                attributes: scheme.attributes_or_fallback(self.key).cloned().unwrap_or_default(),
                inherited: scheme.inherits_attributes(self.key),
            },
            OptionKind::Color(kind) => {
                let color = scheme.color_or_default(self.key, dark);
                Value { attributes: color_attributes(kind, color), inherited: scheme.inherits_color(self.key) }
            }
        }
    }

    /// What it would inherit (`getBaseAttributes`).
    pub fn inherited(&self, scheme: &EditorColorsScheme, dark: bool) -> Option<TextAttributes> {
        let key = self.fallback()?;
        match self.kind {
            OptionKind::Attributes => scheme.attributes_or_fallback(key).cloned(),
            OptionKind::Color(kind) => Some(color_attributes(kind, scheme.color_or_default(key, dark))),
        }
    }

    /// Changes what the scheme has for it (`apply`).
    pub fn set(&self, scheme: &mut EditorColorsScheme, value: &Value) {
        match self.kind {
            OptionKind::Attributes => {
                let own = if value.inherited { OwnAttributes::Inherited } else { OwnAttributes::Defined(value.attributes.clone()) };
                scheme.set_attributes(self.key, own);
            }
            OptionKind::Color(kind) => {
                let color = if kind == ColorKind::Foreground { value.attributes.foreground } else { value.attributes.background };
                let own = if value.inherited { OwnColor::Inherited } else { color.map_or(OwnColor::Empty, OwnColor::Defined) };
                scheme.set_color(self.key, own);
            }
        }
    }

    /// Whether two schemes themselves say the same of it.
    pub fn is_same(&self, a: &EditorColorsScheme, b: &EditorColorsScheme) -> bool {
        match self.kind {
            OptionKind::Attributes => a.defined_attributes(self.key) == b.defined_attributes(self.key),
            OptionKind::Color(_) => a.defined_color(self.key) == b.defined_color(self.key),
        }
    }

    /// Whether it has this part (`isForegroundEnabled` and so on).
    pub fn has(&self, channel: Channel) -> bool {
        match self.kind {
            OptionKind::Attributes => true,
            OptionKind::Color(ColorKind::Foreground) => channel == Channel::Foreground,
            OptionKind::Color(ColorKind::Background | ColorKind::BackgroundWithTransparency) => channel == Channel::Background,
        }
    }

    /// Whether its colors can be translucent (`isTransparencyEnabled`): `editor.text.attributes.transparency` is off.
    pub fn has_opacity(&self) -> bool {
        self.kind == OptionKind::Color(ColorKind::BackgroundWithTransparency)
    }

    /// The ratio of its text's contrast if that is too low (`getContrastWarningText`): a missing color is the scheme's default
    /// one. A background that isn't text's, such as a stripe's in the gutter, has nothing to contrast with.
    pub fn low_contrast(&self, value: &Value, scheme: &EditorColorsScheme) -> Option<f64> {
        let (foreground, background) = (value.attributes.foreground, value.attributes.background);
        if foreground.is_none() && (background.is_none() || !self.has(Channel::Foreground)) {
            return None;
        }
        let default = scheme.default_background();
        let background = background.map_or(default, |background| color_util::over(background, default));
        let foreground = foreground.map_or(scheme.default_foreground(), |foreground| color_util::over(foreground, background));
        Some(color_util::contrast(foreground, background)).filter(|contrast| *contrast < MIN_CONTRAST_RATIO)
    }
}

/// The attributes that stand for a color key's color.
fn color_attributes(kind: ColorKind, color: Option<Color>) -> TextAttributes {
    // `getExternalEffectType`.
    let attributes = TextAttributes { effect_type: EffectType::LineUnderscore, ..TextAttributes::default() };
    match kind {
        ColorKind::Foreground => TextAttributes { foreground: color, ..attributes },
        ColorKind::Background | ColorKind::BackgroundWithTransparency => TextAttributes { background: color, ..attributes },
    }
}

impl Value {
    /// Whether the user changed this part (`isChannelModified`); none counts while they are inherited.
    pub fn is_changed(&self, channel: Channel, baseline: &Self) -> bool {
        let (now, then) = (&self.attributes, &baseline.attributes);
        !self.inherited
            && match channel {
                Channel::Bold => is_bold(now.font_style) != is_bold(then.font_style),
                Channel::Italic => is_italic(now.font_style) != is_italic(then.font_style),
                Channel::Foreground => now.foreground != then.foreground,
                Channel::Background => now.background != then.background,
                Channel::ErrorStripe => now.error_stripe != then.error_stripe,
                Channel::Effects => (now.effect_color, now.effect_type) != (then.effect_color, then.effect_type),
            }
    }

    /// Whether the user changed any of it (`isModifiedFromBaseline`).
    pub fn differs(&self, baseline: &Self) -> bool {
        self.inherited != baseline.inherited || CHANNELS.into_iter().any(|channel| self.is_changed(channel, baseline))
    }

    /// Takes a part from other attributes (`copyChannelValue`).
    pub fn copy(&mut self, channel: Channel, from: &TextAttributes) {
        let to = &mut self.attributes;
        match channel {
            Channel::Bold => to.font_style = font_style(is_bold(from.font_style), is_italic(to.font_style)),
            Channel::Italic => to.font_style = font_style(is_bold(to.font_style), is_italic(from.font_style)),
            Channel::Foreground => to.foreground = from.foreground,
            Channel::Background => to.background = from.background,
            Channel::ErrorStripe => to.error_stripe = from.error_stripe,
            Channel::Effects => (to.effect_color, to.effect_type) = (from.effect_color, from.effect_type),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{attributes, color};
    use super::*;

    const NUMBER: SchemeOption = attributes("Number", "DEFAULT_NUMBER");
    const TEXT: SchemeOption = attributes("Text//Default text", "TEXT");
    const PARAMETER: SchemeOption = attributes("Parameter", "DEFAULT_PARAMETER");
    const SELECTION: SchemeOption = color("Selection", "SELECTION_BACKGROUND", ColorKind::Background);
    const RED: Color = Color::rgb(255, 0, 0);

    fn scheme() -> EditorColorsScheme {
        let mut scheme = EditorColorsScheme::default();
        let text = TextAttributes { foreground: Some(Color::BLACK), background: Some(Color::WHITE), ..Default::default() };
        TEXT.set(&mut scheme, &Value { attributes: text, inherited: false });
        scheme
    }

    #[test]
    fn a_part_changes_and_goes_back() {
        let mut edited = scheme();
        let baseline = NUMBER.value(&edited, false);
        let mut value = baseline.clone();
        value.attributes = TextAttributes { foreground: Some(RED), font_style: FontStyle::Bold, ..Default::default() };
        value.inherited = false;
        NUMBER.set(&mut edited, &value);
        let mut now = NUMBER.value(&edited, false);
        assert_eq!(now, value);
        assert!(now.is_changed(Channel::Foreground, &baseline) && now.is_changed(Channel::Bold, &baseline));
        assert!(!now.is_changed(Channel::Italic, &baseline) && !now.is_changed(Channel::Effects, &baseline));
        assert!(now.differs(&baseline) && !NUMBER.is_same(&edited, &scheme()));
        now.copy(Channel::Foreground, &baseline.attributes);
        now.copy(Channel::Italic, &TextAttributes { font_style: FontStyle::Italic, ..Default::default() });
        assert_eq!((now.attributes.foreground, now.attributes.font_style), (None, FontStyle::BoldItalic));
    }

    #[test]
    fn an_inherited_option_has_what_the_other_key_has() {
        let mut edited = scheme();
        let fallback = PARAMETER.fallback().unwrap();
        let identifier = TextAttributes { foreground: Some(RED), ..Default::default() };
        edited.set_attributes(fallback, OwnAttributes::Defined(identifier.clone()));
        let inherited = PARAMETER.value(&edited, false);
        assert_eq!(inherited, Value { attributes: identifier.clone(), inherited: true });
        assert_eq!(PARAMETER.inherited(&edited, false), Some(identifier.clone()));
        // The same colors as its own: only the inheritance is another.
        let own = Value { attributes: identifier, inherited: false };
        PARAMETER.set(&mut edited, &own);
        assert_eq!(PARAMETER.value(&edited, false), own);
        assert!(own.differs(&inherited) && !own.is_changed(Channel::Foreground, &inherited));
    }

    #[test]
    fn a_color_key_has_one_part() {
        let mut edited = scheme();
        let value = Value { attributes: color_attributes(ColorKind::Background, None), inherited: false };
        SELECTION.set(&mut edited, &value);
        assert_eq!(SELECTION.value(&edited, true), value);
        assert_eq!(CHANNELS.into_iter().filter(|channel| SELECTION.has(*channel)).collect::<Vec<_>>(), [Channel::Background]);
    }

    #[test]
    fn low_contrast_is_told_of_text() {
        let scheme = scheme();
        let value = |foreground, background| Value {
            attributes: TextAttributes { foreground, background, ..Default::default() },
            inherited: false,
        };
        // Red on white has 4.0:1, black on red 5.3:1.
        let contrast = NUMBER.low_contrast(&value(Some(RED), None), &scheme).unwrap();
        assert_eq!(format!("{contrast:.1}"), "4.0");
        assert_eq!(NUMBER.low_contrast(&value(None, Some(RED)), &scheme), None);
        assert_eq!(NUMBER.low_contrast(&value(None, None), &scheme), None);
        assert_eq!(SELECTION.low_contrast(&value(None, Some(Color::BLACK)), &scheme), None);
        assert!(NUMBER.low_contrast(&value(None, Some(Color::BLACK)), &scheme).is_some());
    }
}
