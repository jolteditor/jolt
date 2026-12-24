// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/UITheme.kt
// - platform/util/ui/src/com/intellij/ui/JBColor.java

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::Value as Json;

use crate::Color;
use crate::bean::{ThemeBean, import_from_parent_theme};
use crate::color_map::initialize_named_colors;
use crate::value::{Insets, Size, Value, parse_ui_theme_value};

/// A loaded theme with its parents merged in and its named colors resolved.
#[derive(Clone, Debug)]
pub struct UiTheme {
    pub id: String,
    bean: ThemeBean,
    colors: HashMap<String, Color>,
}

impl UiTheme {
    /// Merges `parent` into `bean` and resolves its named colors. Port of `createTheme`.
    pub fn new(id: impl Into<String>, mut bean: ThemeBean, parent: Option<&ThemeBean>) -> Self {
        if let Some(parent) = parent {
            import_from_parent_theme(&mut bean, parent);
        }
        let colors = bean.colors.as_ref().map(initialize_named_colors).unwrap_or_default();
        Self { id: id.into(), bean, colors }
    }

    pub fn name(&self) -> &str {
        self.bean.name.as_deref().unwrap_or(&self.id)
    }

    pub fn is_dark(&self) -> bool {
        self.bean.dark
    }

    pub fn editor_scheme(&self) -> Option<&str> {
        self.bean.editor_scheme.as_deref()
    }

    /// The editor color scheme it comes with (`defaultSchemeName`): the one it names, or the usual one for its brightness.
    pub fn editor_scheme_or_default(&self) -> &str {
        self.editor_scheme().unwrap_or(if self.is_dark() { "Darcula" } else { "Default" })
    }

    pub fn bean(&self) -> &ThemeBean {
        &self.bean
    }

    /// The resolved `colors` section of the theme.
    pub fn named_colors(&self) -> &HashMap<String, Color> {
        &self.colors
    }

    /// The `icons.ColorPalette` section: icon colors to replace, as `(from, to)` pairs. Keys
    /// that are not hex colors name classic palette entries, which New UI icons don't use, and
    /// are skipped.
    pub fn icon_color_palette(&self) -> Vec<(Color, Color)> {
        let Some(Json::Object(palette)) = self.bean.icons.as_ref().and_then(|icons| icons.get("ColorPalette")) else {
            return Vec::new();
        };
        palette
            .iter()
            .filter_map(|(from, to)| {
                let from = from.starts_with('#').then(|| Color::from_hex(from)).flatten()?;
                let to = to.as_str()?;
                let to = self.colors.get(to).copied().or_else(|| Color::from_hex(to))?;
                Some((from, to))
            })
            .collect()
    }

    /// The check box colors of the icon palette (`UiThemePaletteCheckBoxScope.registerPalette`):
    /// its named `Checkbox.*` keys, a dark theme's deprecated `.Dark` keys included, resolved
    /// through the theme's named colors.
    pub fn checkbox_palette(&self, names: &[&str]) -> std::collections::HashMap<String, Color> {
        let Some(Json::Object(palette)) = self.bean.icons.as_ref().and_then(|icons| icons.get("ColorPalette")) else {
            return Default::default();
        };
        palette
            .iter()
            .filter_map(|(key, value)| {
                let key = if self.is_dark() { key.strip_suffix(".Dark").unwrap_or(key) } else { key.as_str() };
                if !names.contains(&key) {
                    return None;
                }
                let value = value.as_str()?;
                let color = self.colors.get(value).copied().or_else(|| Color::from_hex(value))?;
                Some((key.to_owned(), color))
            })
            .collect()
    }

    /// Writes the theme into `defaults`. Port of `applyTheme`.
    pub fn apply(&self, defaults: &mut UiDefaults) {
        for (key, color) in &self.colors {
            defaults.put(format!("ColorPalette.{key}"), Some(Value::Color(*color)));
        }

        let Some(ui) = &self.bean.ui else { return };
        for (key, value) in ui {
            let value = match value {
                Some(Value::String(name)) if self.colors.contains_key(name) => Some(Value::Color(self.colors[name])),
                Some(value) => parse_ui_theme_value(key, value.clone()),
                None => None,
            };

            if let Some(pattern) = key.strip_prefix("*.") {
                let tail = &key[1..];
                defaults.add_pattern(pattern, value.clone());
                let matching: Vec<String> = defaults.values.keys().filter(|k| k.ends_with(tail)).cloned().collect();
                for matching_key in matching {
                    defaults.put(matching_key, value.clone());
                }
            } else {
                defaults.put(key.clone(), value);
            }
        }
    }
}

/// The equivalent of Swing's `UIDefaults` table after a theme was applied: the values
/// components look up by key.
#[derive(Clone, Debug, Default)]
pub struct UiDefaults {
    values: IndexMap<String, Value>,
    /// `*.suffix` rules of the theme, used for colors that are not set explicitly.
    patterns: IndexMap<String, Value>,
}

impl UiDefaults {
    /// The theme's values; `compact` puts its `KEY.compact` ones in the place of `KEY`, and `alternative` its
    /// `alt.KEY` ones (`UISettings.differentToolwindowBackground`).
    pub fn from_theme(theme: &UiTheme, compact: bool, alternative: bool) -> Self {
        let mut defaults = Self::default();
        theme.apply(&mut defaults);
        if compact {
            defaults.replace_values(|key| key.strip_suffix(".compact"));
        }
        if alternative {
            defaults.replace_values(|key| key.strip_prefix("alt."));
        }
        defaults
    }

    /// Sets a value; `None` removes the key, as `UIDefaults.put(key, null)` does.
    pub fn put(&mut self, key: String, value: Option<Value>) {
        match value {
            Some(value) => {
                self.values.insert(key, value);
            }
            None => {
                self.values.shift_remove(&key);
            }
        }
    }

    fn add_pattern(&mut self, suffix: &str, value: Option<Value>) {
        match value {
            Some(value) => {
                self.patterns.insert(suffix.to_owned(), value);
            }
            None => {
                self.patterns.shift_remove(suffix);
            }
        }
    }

    /// Puts the value of each variant in the place of the key it is one of (`applyDensity`, `applyAltColors`).
    fn replace_values(&mut self, base: impl Fn(&str) -> Option<&str>) {
        let variants: Vec<(String, Value)> =
            self.values.iter().filter_map(|(key, value)| base(key).map(|base| (base.to_owned(), value.clone()))).collect();
        self.values.extend(variants);
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The color for `key`, falling back to the theme's `*.suffix` rules like
    /// `JBColor.namedColor` does. Where IntelliJ takes the first matching rule from a hash map,
    /// this takes the longest, so the result does not depend on iteration order.
    pub fn color(&self, key: &str) -> Option<Color> {
        if let Some(Value::Color(color)) = self.values.get(key) {
            return Some(*color);
        }
        self.patterns
            .iter()
            .filter(|(suffix, value)| key.ends_with(suffix.as_str()) && matches!(value, Value::Color(_)))
            .max_by_key(|(suffix, _)| suffix.len())
            .and_then(|(_, value)| value.as_color())
    }

    /// `UIManager.getColor`: the color set for `key`, without the `*.suffix` rules.
    pub fn exact_color(&self, key: &str) -> Option<Color> {
        self.values.get(key).and_then(Value::as_color)
    }

    /// `JBUI.getInt`: the value if it is an integer.
    pub fn int(&self, key: &str) -> Option<i32> {
        match self.values.get(key)? {
            Value::Int(value) => Some(*value),
            _ => None,
        }
    }

    /// `JBUI.getFloat`: the value if it is a number.
    pub fn float(&self, key: &str) -> Option<f32> {
        match self.values.get(key)? {
            Value::Float(value) => Some(*value as f32),
            Value::Int(value) => Some(*value as f32),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.values.get(key)? {
            Value::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn insets(&self, key: &str) -> Option<Insets> {
        match self.values.get(key)? {
            Value::Insets(value) => Some(*value),
            _ => None,
        }
    }

    pub fn size(&self, key: &str) -> Option<Size> {
        match self.values.get(key)? {
            Value::Size(value) => Some(*value),
            _ => None,
        }
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        match self.values.get(key)? {
            Value::String(value) | Value::Icon(value) => Some(value),
            _ => None,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(key, value)| (key.as_str(), value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Os, read_theme};

    #[test]
    fn applies_named_colors_and_patterns_in_order() {
        let bean = read_theme(
            r##"{
              "colors": { "accent": "blue", "blue": "#0000FF" },
              "ui": {
                "Panel.background": "#111111",
                "*": { "background": "accent" },
                "List.background": "#222222",
                "Islands": 1
              }
            }"##,
            Os::Mac,
        )
        .unwrap();
        let theme = UiTheme::new("test", bean, None);
        let defaults = UiDefaults::from_theme(&theme, false, false);
        let blue = Color::from_rgb(0x0000FF);
        // A pattern overrides keys set before it, but not keys set after it.
        assert_eq!(defaults.color("Panel.background"), Some(blue));
        assert_eq!(defaults.color("List.background"), Some(Color::from_rgb(0x222222)));
        // Keys that were never set fall back to the pattern.
        assert_eq!(defaults.color("Tree.background"), Some(blue));
        assert_eq!(defaults.color("ColorPalette.accent"), Some(blue));
        assert_eq!(defaults.int("Islands"), Some(1));
    }
}
