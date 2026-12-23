// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/colors/impl/ColorsSchemeSerDe.java
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/colors/impl/TextAttributesReader.java
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/colors/impl/ValueElementReader.java

//! Editor color schemes: the colors (`LINE_NUMBERS_COLOR`, `CARET_ROW_COLOR`, ...) and text
//! attributes (`TEXT`, `DEFAULT_KEYWORD`, ...) the editor paints with, read from IntelliJ's scheme
//! XML. A scheme names a parent and falls back to it for everything it leaves out.

use std::collections::HashMap;

use roxmltree::Node;

use crate::{Color, Os, ThemeError};

/// `EffectType` of a text attribute (`TextAttributesReader.Effect`, by name or ordinal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EffectType {
    #[default]
    Boxed,
    LineUnderscore,
    WaveUnderscore,
    Strikeout,
    BoldLineUnderscore,
    BoldDottedLine,
    Faded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontStyle {
    #[default]
    Plain,
    Bold,
    Italic,
    BoldItalic,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextAttributes {
    pub foreground: Option<Color>,
    pub background: Option<Color>,
    pub effect_color: Option<Color>,
    pub error_stripe: Option<Color>,
    pub effect_type: EffectType,
    pub font_style: FontStyle,
}

#[derive(Clone, Debug)]
enum Attributes {
    Defined(TextAttributes),
    /// `baseAttributes="..."`: use the key's fallback key.
    Inherited,
}

#[derive(Clone, Debug, Default)]
pub struct EditorColorsScheme {
    pub name: String,
    parent: Option<Box<EditorColorsScheme>>,
    /// `None` is an explicitly empty color, which hides the parent's.
    colors: HashMap<String, Option<Color>>,
    attributes: HashMap<String, Attributes>,
    pub line_spacing: Option<f32>,
    pub font_size: Option<f32>,
    pub font_name: Option<String>,
}

impl EditorColorsScheme {
    /// The color for `key`, from this scheme or its parents.
    pub fn color(&self, key: &str) -> Option<Color> {
        match self.colors.get(key) {
            Some(color) => *color,
            None => self.parent.as_ref().and_then(|parent| parent.color(key)),
        }
    }

    /// The color of plain text (`AbstractColorsScheme.getDefaultForeground`).
    pub fn default_foreground(&self) -> Color {
        self.attributes("TEXT").and_then(|text| text.foreground).unwrap_or(Color::BLACK)
    }

    /// The color behind it (`getDefaultBackground`).
    pub fn default_background(&self) -> Color {
        self.attributes("TEXT").and_then(|text| text.background).unwrap_or(Color::WHITE)
    }

    /// The attributes for `key`, from this scheme or its parents. `None` also when the scheme says
    /// the key inherits its fallback key's attributes.
    pub fn attributes(&self, key: &str) -> Option<&TextAttributes> {
        match self.attributes.get(key) {
            Some(Attributes::Defined(attributes)) => Some(attributes),
            Some(Attributes::Inherited) => None,
            None => self.parent.as_ref().and_then(|parent| parent.attributes(key)),
        }
    }

    pub fn line_spacing(&self) -> Option<f32> {
        self.line_spacing.or_else(|| self.parent.as_ref().and_then(|parent| parent.line_spacing()))
    }

    pub fn font_size(&self) -> Option<f32> {
        self.font_size.or_else(|| self.parent.as_ref().and_then(|parent| parent.font_size()))
    }

    pub fn font_name(&self) -> Option<&str> {
        self.font_name.as_deref().or_else(|| self.parent.as_ref().and_then(|parent| parent.font_name()))
    }
}

/// A scheme as read from XML, before its parent is attached.
pub struct SchemeData {
    pub scheme: EditorColorsScheme,
    pub parent_name: Option<String>,
}

/// Reads every `<scheme>` in `xml` (a scheme file, or `DefaultColorSchemesManager.xml` with several).
/// Port of `ColorsSchemeSerDe.readScheme`.
pub fn read_schemes(xml: &str, os: Os) -> Result<Vec<SchemeData>, ThemeError> {
    let document = roxmltree::Document::parse(xml).map_err(|error| ThemeError::Xml(error.to_string()))?;
    let root = document.root_element();
    let elements: Vec<Node> =
        if root.has_tag_name("scheme") { vec![root] } else { root.children().filter(|node| node.has_tag_name("scheme")).collect() };
    Ok(elements.into_iter().map(|node| read_scheme(node, os)).collect())
}

fn read_scheme(node: Node, os: Os) -> SchemeData {
    let mut scheme = EditorColorsScheme { name: node.attribute("name").unwrap_or_default().to_owned(), ..Default::default() };
    for child in node.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "option" => read_setting(&mut scheme, child, os),
            "font" => {
                for option in child.children().filter(|n| n.has_tag_name("option")) {
                    if option.attribute("name") == Some("EDITOR_FONT_NAME") && scheme.font_name.is_none() {
                        scheme.font_name = read_value(option, os).map(str::to_owned);
                    }
                    if option.attribute("name") == Some("EDITOR_FONT_SIZE") && scheme.font_size.is_none() {
                        scheme.font_size = read_value(option, os).and_then(|v| v.parse().ok());
                    }
                }
            }
            "colors" => {
                for option in child.children().filter(|n| n.has_tag_name("option")) {
                    let Some(key) = option.attribute("name") else { continue };
                    scheme.colors.insert(key.to_owned(), read_value(option, os).and_then(to_color));
                }
            }
            "attributes" => {
                for option in child.children().filter(|n| n.has_tag_name("option")) {
                    let Some(key) = option.attribute("name") else { continue };
                    let attributes = match option.children().find(|n| n.has_tag_name("value")) {
                        Some(value) => Some(Attributes::Defined(read_attributes(value, os))),
                        None if option.attribute("baseAttributes").is_some() => Some(Attributes::Inherited),
                        None => None,
                    };
                    if let Some(attributes) = attributes {
                        scheme.attributes.insert(key.to_owned(), attributes);
                    }
                }
            }
            _ => {}
        }
    }
    // A scheme marked `default_scheme` has no parent of its own in IntelliJ, but the bundled
    // Darcula still names Default; following it fills the keys Darcula leaves out.
    let parent_name = node.attribute("parent_scheme").map(str::to_owned);
    SchemeData { scheme, parent_name }
}

fn read_setting(scheme: &mut EditorColorsScheme, option: Node, os: Os) {
    let value = read_value(option, os);
    match option.attribute("name") {
        Some("LINE_SPACING") => scheme.line_spacing = value.and_then(|v| v.parse().ok()),
        Some("EDITOR_FONT_SIZE") => scheme.font_size = value.and_then(|v| v.parse().ok()),
        Some("EDITOR_FONT_NAME") => scheme.font_name = value.map(str::to_owned),
        _ => {}
    }
}

/// `TextAttributesReader.readAttributes`.
fn read_attributes(value: Node, os: Os) -> TextAttributes {
    let child = |name: &str| {
        value.children().filter(|n| n.has_tag_name("option")).find(|n| n.attribute("name") == Some(name)).and_then(|n| read_value(n, os))
    };
    TextAttributes {
        foreground: child("FOREGROUND").and_then(to_color),
        background: child("BACKGROUND").and_then(to_color),
        effect_color: child("EFFECT_COLOR").and_then(to_color),
        error_stripe: child("ERROR_STRIPE_COLOR").and_then(to_color),
        effect_type: child("EFFECT_TYPE").and_then(to_effect).unwrap_or_default(),
        font_style: child("FONT_TYPE").and_then(to_font_style).unwrap_or_default(),
    }
}

/// Adds what a language's plugin says for its own keys to the scheme it is for, unless the scheme has them
/// (`additionalTextAttributes`, `AbstractColorsScheme.readAttributes`).
fn add_attributes(scheme: &mut EditorColorsScheme, xml: &str, os: Os) -> Result<(), ThemeError> {
    let document = roxmltree::Document::parse(xml).map_err(|error| ThemeError::Xml(error.to_string()))?;
    for option in document.root_element().children().filter(|node| node.has_tag_name("option")) {
        let value = option.children().find(|node| node.has_tag_name("value"));
        if let (Some(key), Some(value)) = (option.attribute("name"), value) {
            scheme.attributes.entry(key.to_owned()).or_insert_with(|| Attributes::Defined(read_attributes(value, os)));
        }
    }
    Ok(())
}

/// `ValueElementReader.read`: the OS-specific attribute (`mac`, `windows`, `linux`) if present,
/// else `value`; empty values count as missing.
fn read_value<'a>(option: Node<'a, 'a>, os: Os) -> Option<&'a str> {
    let os_attribute = match os {
        Os::Mac => "mac",
        Os::Windows => "windows",
        Os::Linux => "linux",
    };
    [os_attribute, "value"].iter().find_map(|attribute| option.attribute(*attribute).map(str::trim).filter(|v| !v.is_empty()))
}

/// `ValueElementReader.toColor`: six or more digits are `ColorHexUtil.fromHex` (alpha last), shorter
/// values an opaque RGB integer.
fn to_color(value: &str) -> Option<Color> {
    if value.len() >= 6
        && let Some(color) = Color::from_hex(value)
    {
        return Some(color);
    }
    if !value.chars().next()?.is_ascii_hexdigit() {
        return None;
    }
    u32::from_str_radix(value, 16).ok().map(Color::from_rgb)
}

fn to_effect(value: &str) -> Option<EffectType> {
    const NAMES: [(&str, EffectType); 7] = [
        ("BORDER", EffectType::Boxed),
        ("LINE", EffectType::LineUnderscore),
        ("WAVE", EffectType::WaveUnderscore),
        ("STRIKEOUT", EffectType::Strikeout),
        ("BOLD_LINE", EffectType::BoldLineUnderscore),
        ("BOLD_DOTTED_LINE", EffectType::BoldDottedLine),
        ("FADED", EffectType::Faded),
    ];
    enum_value(value, &NAMES)
}

fn to_font_style(value: &str) -> Option<FontStyle> {
    const NAMES: [(&str, FontStyle); 4] =
        [("PLAIN", FontStyle::Plain), ("BOLD", FontStyle::Bold), ("ITALIC", FontStyle::Italic), ("BOLD_ITALIC", FontStyle::BoldItalic)];
    enum_value(value, &NAMES)
}

/// `ValueElementReader.toEnum`: by name, ignoring case, or by ordinal.
fn enum_value<T: Copy>(value: &str, names: &[(&str, T)]) -> Option<T> {
    names
        .iter()
        .enumerate()
        .find(|(ordinal, (name, _))| value.eq_ignore_ascii_case(name) || value == ordinal.to_string())
        .map(|(_, (_, variant))| *variant)
}

/// The bundled scheme files.
const BUNDLED: &[&str] = &[
    include_str!("../schemes/DefaultColorSchemesManager.xml"),
    include_str!("../schemes/expUI_darkScheme.xml"),
    include_str!("../schemes/expUI_lightScheme.xml"),
    include_str!("../schemes/IslandSchemeDark.xml"),
    include_str!("../schemes/highContrastScheme.xml"),
    include_str!("../schemes/expUI_darculaContrastScheme.xml"),
];

/// What languages add, by the scheme it is for.
const ADDITIONAL: &[(&str, &str)] =
    &[("Default", include_str!("../schemes/PythonDefault.xml")), ("Darcula", include_str!("../schemes/PythonDarcula.xml"))];

/// The bundled schemes that lists show, by name and as shown, in their order there (`EditorColorsManager.getAllSchemes`).
pub const EDITOR_SCHEMES: [(&str, &str); 7] = [
    ("Light", "Light"),
    ("Dark", "Dark"),
    ("High contrast", "High contrast"),
    ("Default", "Classic Light"),
    ("Darcula", "Darcula"),
    ("Darcula Contrast", "Darcula Contrast"),
    ("Islands Dark", "Islands Dark"),
];

/// Loads the bundled scheme called `name` with its parents.
pub fn load_editor_scheme(name: &str, os: Os) -> Result<EditorColorsScheme, ThemeError> {
    let mut all: HashMap<String, SchemeData> = HashMap::new();
    for xml in BUNDLED {
        for data in read_schemes(xml, os)? {
            all.insert(data.scheme.name.clone(), data);
        }
    }
    for (name, xml) in ADDITIONAL {
        if let Some(data) = all.get_mut(*name) {
            add_attributes(&mut data.scheme, xml, os)?;
        }
    }
    resolve(name, &mut all, 0)
}

fn resolve(name: &str, all: &mut HashMap<String, SchemeData>, depth: usize) -> Result<EditorColorsScheme, ThemeError> {
    if depth > 8 {
        return Err(ThemeError::ParentCycle(name.to_owned()));
    }
    let data = all.remove(name).ok_or_else(|| ThemeError::NotFound(name.to_owned()))?;
    let mut scheme = data.scheme;
    if let Some(parent) = data.parent_name.filter(|parent| parent != name)
        && all.contains_key(&parent)
    {
        scheme.parent = Some(Box::new(resolve(&parent, all, depth + 1)?));
    }
    Ok(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_schemes_load() {
        for (name, _) in EDITOR_SCHEMES {
            let scheme = load_editor_scheme(name, Os::Mac).unwrap();
            let dark = !matches!(name, "Light" | "Default");
            assert_eq!(scheme.default_background().r < 0x80, dark, "{name}");
            assert_eq!(scheme.default_foreground().r > 0x80, dark, "{name}");
        }
    }

    #[test]
    fn islands_dark_inherits_from_darcula() {
        let scheme = load_editor_scheme("Islands Dark", Os::Mac).unwrap();
        assert_eq!(scheme.color("LINE_NUMBERS_COLOR"), Some(Color::from_rgb(0x4B5059)));
        assert_eq!(scheme.color("CARET_ROW_COLOR"), Some(Color::from_rgb(0x1F2024)));
        assert_eq!(scheme.color("INDENT_GUIDE"), Some(Color::from_rgb(0x323438)));
        let text = scheme.attributes("TEXT").unwrap();
        assert_eq!(text.foreground, Some(Color::from_rgb(0xBCBEC4)));
        assert_eq!(text.background, Some(Color::from_rgb(0x191A1C)));
        // Darcula defines keys Islands Dark leaves out.
        assert!(scheme.color("CARET_COLOR").is_some());
        assert!(scheme.attributes("DEFAULT_KEYWORD").is_some());
        let builtin = scheme.attributes("PY.BUILTIN_NAME").unwrap();
        assert_eq!(builtin.foreground, Some(Color::from_rgb(0x8888C6)));
    }

    #[test]
    fn light_scheme_loads() {
        let scheme = load_editor_scheme("Light", Os::Mac).unwrap();
        assert!(scheme.attributes("TEXT").and_then(|t| t.background).is_some());
    }
}
