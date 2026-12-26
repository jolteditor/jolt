// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/core-api/src/com/intellij/openapi/editor/markup/AttributesFlyweightSerDe.java
// - platform/editor-ui-ex/src/com/intellij/openapi/editor/colors/impl/ColorsSchemeSerDe.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorSchemeExporter.java
// - platform/platform-impl/src/com/intellij/application/options/colors/ColorSchemeImporter.java

//! The user's editor color schemes: changed copies of the bundled ones and their own, each in a file of the settings folder's
//! `colors` in IntelliJ's format (`.icls`), so that they can be exchanged with it.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::editor_scheme::{EditorColorsScheme, EffectType, FontStyle, OwnAttributes, OwnColor, SchemeData, SchemeOrigin, TextAttributes};
use crate::{Color, Os, ThemeError, load_editor_scheme, read_schemes};

/// `Scheme.EDITABLE_COPY_PREFIX`: before the name of a bundled scheme in the file with its changes.
pub const EDITABLE_COPY_PREFIX: &str = "_@user_";
/// `AbstractColorsScheme.CURR_VERSION`.
const VERSION: u32 = 142;
const ORIGINAL_SCHEME: &str = "originalScheme";
const PARTIAL_SAVE: &str = "partialSave";
const EXTENSION: &str = "icls";

/// The user's schemes, by their names.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserSchemes {
    schemes: Vec<Arc<EditorColorsScheme>>,
}

impl UserSchemes {
    /// Those in the files of `folder`. A file that can't be read is left out.
    pub fn read(folder: &Path, os: Os) -> Self {
        let mut found = Self::default();
        for (path, name) in files(folder) {
            match std::fs::read_to_string(&path).map_err(|error| error.to_string()).and_then(|text| {
                let scheme = read_scheme_file(&text, &name, os).map_err(|error| error.to_string())?;
                Ok(scheme)
            }) {
                Ok(scheme) => found.put(scheme),
                Err(error) => log::warn!("cannot read the color scheme {}: {error}", path.display()),
            }
        }
        found
    }

    /// Writes the schemes whose files say something else, and removes the files of those that `before` had and that are gone.
    /// Other files stay: they may have been put there since the folder was read.
    pub fn write(&self, before: &Self, folder: &Path, os: Os) -> std::io::Result<()> {
        let mut existing: BTreeMap<String, PathBuf> = BTreeMap::new();
        for (path, name) in files(folder) {
            let scheme = std::fs::read_to_string(&path).ok().and_then(|text| read_scheme_file(&text, &name, os).ok());
            if let Some(scheme) = scheme {
                existing.insert(file_scheme_name(&scheme), path);
            }
        }
        for scheme in self.schemes.iter().filter(|scheme| !scheme.is_unchanged_copy()) {
            let name = file_scheme_name(scheme);
            let path = existing.remove(&name).unwrap_or_else(|| free_path(folder, &name));
            let text = write_scheme(scheme);
            if std::fs::read_to_string(&path).is_ok_and(|now| now == text) {
                continue;
            }
            std::fs::create_dir_all(folder)?;
            std::fs::write(path, text)?;
        }
        let gone = before.schemes.iter().filter_map(|scheme| existing.remove(&file_scheme_name(scheme)));
        gone.collect::<Vec<_>>().into_iter().try_for_each(std::fs::remove_file)
    }

    /// Whether both have the same schemes; a copy without a change is as good as none.
    pub fn is_same(&self, other: &Self) -> bool {
        let changed = |schemes: &Self| schemes.schemes.iter().filter(|scheme| !scheme.is_unchanged_copy()).cloned().collect::<Vec<_>>();
        let same = |a: &Arc<EditorColorsScheme>, b: &Arc<EditorColorsScheme>| Arc::ptr_eq(a, b) || a == b;
        let (ours, theirs) = (changed(self), changed(other));
        ours.len() == theirs.len() && ours.iter().zip(&theirs).all(|(a, b)| same(a, b))
    }

    pub fn get(&self, name: &str) -> Option<&Arc<EditorColorsScheme>> {
        self.schemes.iter().find(|scheme| scheme.name == name)
    }

    /// Adds a scheme, in place of one with its name.
    pub fn put(&mut self, scheme: EditorColorsScheme) {
        self.remove(&scheme.name.clone());
        self.schemes.push(Arc::new(scheme));
        self.schemes.sort_by(|a, b| a.name.cmp(&b.name));
    }

    pub fn remove(&mut self, name: &str) {
        self.schemes.retain(|scheme| scheme.name != name);
    }

    /// All the schemes, changed copies and the user's own.
    pub fn all(&self) -> impl Iterator<Item = &Arc<EditorColorsScheme>> {
        self.schemes.iter()
    }

    /// The schemes that aren't changed copies of bundled ones.
    pub fn own(&self) -> impl Iterator<Item = &Arc<EditorColorsScheme>> {
        self.schemes.iter().filter(|scheme| scheme.origin == SchemeOrigin::User)
    }

    /// The scheme called `name`: the user's, or the bundled one.
    pub fn load(&self, name: &str, os: Os) -> Result<Arc<EditorColorsScheme>, ThemeError> {
        match self.get(name) {
            Some(scheme) => Ok(scheme.clone()),
            None => load_editor_scheme(name, os).map(Arc::new),
        }
    }
}

/// The scheme files of a folder in the order of their names, with their names without the extension.
fn files(folder: &Path) -> Vec<(PathBuf, String)> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let schemes = entries.filter(|path| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case(EXTENSION)));
    let mut named: Vec<_> = schemes.filter_map(|path| Some((path.clone(), path.file_stem()?.to_string_lossy().into_owned()))).collect();
    named.sort();
    named
}

/// The name that a scheme has in its file.
fn file_scheme_name(scheme: &EditorColorsScheme) -> String {
    match scheme.origin {
        SchemeOrigin::EditedCopy => format!("{EDITABLE_COPY_PREFIX}{}", scheme.name),
        SchemeOrigin::Bundled | SchemeOrigin::User => scheme.name.clone(),
    }
}

/// `name` with what a file's can't have replaced (`FileUtil.sanitizeFileName`).
fn file_name(name: &str) -> String {
    let forbidden = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    name.chars().map(|c| if forbidden(c) { '_' } else { c }).collect()
}

/// The name of the file that the scheme called `name` is exported to, unless the user chooses another.
pub fn exported_file_name(name: &str) -> String {
    format!("{}.{EXTENSION}", file_name(name))
}

/// A new file for the scheme called `name`.
fn free_path(folder: &Path, name: &str) -> PathBuf {
    let clean = file_name(name);
    let numbered = (1..).map(|number| format!("{clean}{number}.{EXTENSION}"));
    let mut names = std::iter::once(format!("{clean}.{EXTENSION}")).chain(numbered);
    names.find_map(|name| Some(folder.join(name)).filter(|path| !path.exists())).expect("there are always more numbers")
}

/// Why a file has no scheme to import.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportError {
    Invalid,
    NoName,
}

/// Reads the scheme of a file that isn't one of the settings folder's (`ColorSchemeImporter.importScheme`). It isn't one of the
/// user's before it is copied with a name of its own.
pub fn import_scheme(text: &str, os: Os) -> Result<EditorColorsScheme, ImportError> {
    let first = read_schemes(text, os).map_err(|_| ImportError::Invalid)?.into_iter().next();
    let mut data = first.filter(|data| !data.scheme.name.is_empty()).ok_or(ImportError::NoName)?;
    // The changes of a copy have its own name in an exported file, and say what they change.
    let property = |name: &str| data.scheme.meta_info.get(name);
    if property(PARTIAL_SAVE).is_some_and(|value| value == "true")
        && let Some(original) = property(ORIGINAL_SCHEME).cloned()
        && load_editor_scheme(&original, os).is_ok()
    {
        let name = std::mem::replace(&mut data.scheme.name, format!("{EDITABLE_COPY_PREFIX}{original}"));
        let mut scheme = assemble(data, os).map_err(|_| ImportError::Invalid)?;
        scheme.name = name.strip_prefix(EDITABLE_COPY_PREFIX).unwrap_or(&name).to_owned();
        return Ok(scheme);
    }
    assemble(data, os).map_err(|_| ImportError::Invalid)
}

/// Reads the scheme of a file, with the schemes it is based on. `file_name` names a scheme without a name.
pub fn read_scheme_file(text: &str, file_name: &str, os: Os) -> Result<EditorColorsScheme, ThemeError> {
    let first = read_schemes(text, os)?.into_iter().next();
    let mut data = first.ok_or_else(|| ThemeError::Xml("Scheme is not valid".to_owned()))?;
    if data.scheme.name.is_empty() {
        data.scheme.name = file_name.to_owned();
    }
    assemble(data, os)
}

/// Puts a scheme on those that it is based on.
fn assemble(data: SchemeData, os: Os) -> Result<EditorColorsScheme, ThemeError> {
    let (mut scheme, parent) = (data.scheme, data.parent_name);
    let original = scheme.name.strip_prefix(EDITABLE_COPY_PREFIX).map(str::to_owned);
    let bundled = original.and_then(|original| Some((load_editor_scheme(&original, os).ok()?, original)));
    let (parent, kept) = match bundled {
        Some((parent, name)) => {
            (scheme.name, scheme.origin) = (name, SchemeOrigin::EditedCopy);
            (parent, None)
        }
        None => {
            // A changed copy of a scheme that Jolt doesn't have is one of the user's own.
            if let Some(name) = scheme.name.strip_prefix(EDITABLE_COPY_PREFIX) {
                scheme.name = name.to_owned();
            }
            scheme.origin = SchemeOrigin::User;
            // Only a default scheme can be a parent (`getDefaultScheme`); without one it is based on Default.
            let known = |name: &&str| ["Default", "Darcula"].contains(name);
            let parent = parent.as_deref().filter(known).unwrap_or("Default");
            (load_editor_scheme(parent, os)?, Some(std::mem::take(&mut scheme.meta_info)))
        }
    };
    scheme.meta_info = kept.unwrap_or_default();
    scheme.parent = Some(Arc::new(parent));
    // What the scheme says as its parent does is no change of its own.
    for (key, color) in std::mem::take(&mut scheme.colors) {
        scheme.set_color(&key, color);
    }
    for (key, attributes) in std::mem::take(&mut scheme.attributes) {
        scheme.set_attributes(&key, attributes);
    }
    Ok(scheme)
}

/// A scheme as the text of its file (`ColorsSchemeSerDe.writeScheme`): what it says itself, in the order of the keys.
pub fn write_scheme(scheme: &EditorColorsScheme) -> String {
    write_named(scheme, &file_scheme_name(scheme))
}

/// A scheme as the text of a file for others, which has the name that it shows (`ColorSchemeExporter`).
pub fn export_scheme(scheme: &EditorColorsScheme) -> String {
    write_named(scheme, &scheme.name)
}

fn write_named(scheme: &EditorColorsScheme, name: &str) -> String {
    let mut root = scheme.parent.as_deref();
    let mut meta_info = scheme.meta_info.clone();
    if let Some(original) = scheme.original() {
        // The file names the default scheme as the parent, and the original in its properties.
        if original.parent.is_some() && !["Default", "Darcula"].contains(&original.name.as_str()) {
            root = original.parent.as_deref();
        }
        meta_info.insert(ORIGINAL_SCHEME.to_owned(), original.name.clone());
        meta_info.insert(PARTIAL_SAVE.to_owned(), "true".to_owned());
    }
    let mut text = format!("<scheme name=\"{}\" version=\"{VERSION}\"", escaped(name));
    if let Some(parent) = root {
        let _ = write!(text, " parent_scheme=\"{}\"", escaped(&parent.name));
    }
    text.push_str(">\n");
    let has_font =
        scheme.line_spacing.is_some() || scheme.letter_spacing.is_some() || scheme.font_size.is_some() || scheme.font_name.is_some();
    if has_font {
        option(&mut text, 1, "FONT_SCALE", "1.0");
    }
    if !meta_info.is_empty() {
        text.push_str("  <metaInfo>\n");
        for (name, value) in &meta_info {
            let _ = writeln!(text, "    <property name=\"{}\">{}</property>", escaped(name), escaped(value));
        }
        text.push_str("  </metaInfo>\n");
    }
    if let Some(spacing) = scheme.line_spacing {
        option(&mut text, 1, "LINE_SPACING", &format!("{spacing:?}"));
    }
    if let Some(spacing) = scheme.letter_spacing.filter(|spacing| *spacing != 0.) {
        option(&mut text, 1, "LETTER_SPACING", &format!("{spacing:?}"));
    }
    if let Some(size) = scheme.font_size {
        option(&mut text, 1, "EDITOR_FONT_SIZE", &size.round().to_string());
    }
    if let Some(name) = &scheme.font_name {
        option(&mut text, 1, "EDITOR_FONT_NAME", name);
    }
    let colors: BTreeMap<_, _> = scheme.colors.iter().collect();
    if !colors.is_empty() {
        text.push_str("  <colors>\n");
        for (key, color) in colors {
            match color {
                OwnColor::Defined(color) => option(&mut text, 2, key, &color.to_hex(color.a != 0xFF)),
                OwnColor::Empty => option(&mut text, 2, key, ""),
                OwnColor::Inherited => inherited(&mut text, key, crate::fallback_color_key(key)),
            }
        }
        text.push_str("  </colors>\n");
    }
    let attributes: BTreeMap<_, _> = scheme.attributes.iter().collect();
    if !attributes.is_empty() {
        text.push_str("  <attributes>\n");
        for (key, attributes) in attributes {
            match attributes {
                OwnAttributes::Defined(attributes) => write_attributes(&mut text, key, attributes),
                OwnAttributes::Inherited => inherited(&mut text, key, crate::fallback_attributes_key(key)),
            }
        }
        text.push_str("  </attributes>\n");
    }
    text.push_str("</scheme>");
    text
}

fn option(text: &mut String, indent: usize, name: &str, value: &str) {
    let _ = writeln!(text, "{}<option name=\"{}\" value=\"{}\" />", "  ".repeat(indent), escaped(name), escaped(value));
}

fn inherited(text: &mut String, key: &str, fallback: Option<&str>) {
    let _ = writeln!(text, "    <option name=\"{}\" baseAttributes=\"{}\" />", escaped(key), escaped(fallback.unwrap_or("")));
}

/// `AttributesFlyweightSerDe.writeExternal`: colors as numbers, unless they are see-through, and nothing for what is plain.
fn write_attributes(text: &mut String, key: &str, attributes: &TextAttributes) {
    let color = |color: Color| match color.a {
        0xFF => format!("{:x}", u32::from_be_bytes([0, color.r, color.g, color.b])),
        _ => color.to_hex(true).to_lowercase(),
    };
    let font = match attributes.font_style {
        FontStyle::Plain => None,
        FontStyle::Bold => Some("1"),
        FontStyle::Italic => Some("2"),
        FontStyle::BoldItalic => Some("3"),
    };
    let effect = match attributes.effect_type {
        EffectType::Boxed => None,
        EffectType::LineUnderscore => Some("1"),
        EffectType::WaveUnderscore => Some("2"),
        EffectType::Strikeout => Some("3"),
        EffectType::BoldLineUnderscore => Some("4"),
        EffectType::BoldDottedLine => Some("5"),
        EffectType::Faded => Some("6"),
    };
    let fields = [
        ("FOREGROUND", attributes.foreground.map(color)),
        ("BACKGROUND", attributes.background.map(color)),
        ("FONT_TYPE", font.map(str::to_owned)),
        ("EFFECT_COLOR", attributes.effect_color.map(color)),
        ("ERROR_STRIPE_COLOR", attributes.error_stripe.map(color)),
        ("EFFECT_TYPE", effect.map(str::to_owned)),
    ];
    let _ = writeln!(text, "    <option name=\"{}\">", escaped(key));
    if fields.iter().all(|(_, value)| value.is_none()) {
        text.push_str("      <value />\n");
    } else {
        text.push_str("      <value>\n");
        for (name, value) in fields {
            if let Some(value) = value {
                option(text, 4, name, &value);
            }
        }
        text.push_str("      </value>\n");
    }
    text.push_str("    </option>\n");
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn islands() -> EditorColorsScheme {
        Arc::new(load_editor_scheme("Islands Dark", Os::Mac).unwrap()).editable()
    }

    fn red() -> OwnAttributes {
        let color = Color::from_rgb(0x00AA0B);
        OwnAttributes::Defined(TextAttributes { foreground: Some(color), font_style: FontStyle::Bold, ..Default::default() })
    }

    #[test]
    fn an_exported_copy_comes_back_whole() {
        let mut scheme = islands();
        scheme.set_attributes("DEFAULT_KEYWORD", red());
        let text = export_scheme(&scheme);
        assert!(text.starts_with("<scheme name=\"Islands Dark\""), "{text}");
        let copy = import_scheme(&text, Os::Mac).unwrap().copy_as("Mine");
        assert_eq!((copy.origin, copy.parent.as_ref().unwrap().name.as_str()), (SchemeOrigin::User, "Darcula"));
        for key in ["DEFAULT_KEYWORD", "DEFAULT_STRING", "TEXT", "DEFAULT_NUMBER"] {
            assert_eq!(copy.attributes(key), scheme.attributes(key), "{key}");
        }
        assert_eq!(import_scheme("no scheme", Os::Mac).err(), Some(ImportError::Invalid));
        assert_eq!(import_scheme("<scheme version=\"142\"/>", Os::Mac).err(), Some(ImportError::NoName));
        assert_eq!(exported_file_name("a/b: c"), "a_b_ c.icls");
    }

    #[test]
    fn a_changed_copy_is_written_as_its_changes() {
        let mut scheme = islands();
        assert!(!scheme.differs_from_original() && scheme.is_unchanged_copy());
        scheme.set_color("CARET_ROW_COLOR", OwnColor::Defined(Color::from_rgb(0xFF0000)));
        scheme.set_color("CARET_COLOR", OwnColor::Empty);
        scheme.set_attributes("DEFAULT_KEYWORD", red());
        assert!(scheme.differs_from_original());
        let text = write_scheme(&scheme);
        assert_eq!(
            text,
            r#"<scheme name="_@user_Islands Dark" version="142" parent_scheme="Darcula">
  <metaInfo>
    <property name="originalScheme">Islands Dark</property>
    <property name="partialSave">true</property>
  </metaInfo>
  <colors>
    <option name="CARET_COLOR" value="" />
    <option name="CARET_ROW_COLOR" value="FF0000" />
  </colors>
  <attributes>
    <option name="DEFAULT_KEYWORD">
      <value>
        <option name="FOREGROUND" value="aa0b" />
        <option name="FONT_TYPE" value="1" />
      </value>
    </option>
  </attributes>
</scheme>"#
        );
        let read = read_scheme_file(&text, "x", Os::Mac).unwrap();
        assert_eq!(read, scheme);
        assert_eq!((read.color("CARET_COLOR"), read.color("INDENT_GUIDE")), (None, Some(Color::from_rgb(0x323438))));
    }

    #[test]
    fn taking_a_change_back_leaves_nothing() {
        let mut scheme = islands();
        let before = scheme.defined_attributes("DEFAULT_KEYWORD").unwrap().clone();
        scheme.set_attributes("DEFAULT_KEYWORD", red());
        scheme.set_attributes("DEFAULT_KEYWORD", before);
        assert!(scheme.is_unchanged_copy());
        scheme.set_color("CARET_COLOR", OwnColor::Empty);
        scheme.set_color("FILESTATUS_ADDED", OwnColor::Empty);
        scheme.reset_to_original();
        assert!(!scheme.differs_from_original() && !scheme.is_unchanged_copy());
    }

    #[test]
    fn inherited_values_come_from_the_fallback_key() {
        let mut scheme = islands();
        assert!(scheme.inherits_attributes("PY.KEYWORD") && !scheme.inherits_attributes("DEFAULT_KEYWORD"));
        scheme.set_attributes("DEFAULT_KEYWORD", red());
        let keyword = scheme.attributes_or_fallback("PY.KEYWORD").unwrap();
        assert_eq!(keyword.foreground, Some(Color::from_rgb(0xAA0B)));
        scheme.set_attributes("PY.KEYWORD", OwnAttributes::Defined(TextAttributes::default()));
        assert!(!scheme.inherits_attributes("PY.KEYWORD"));
        scheme.set_attributes("PY.KEYWORD", OwnAttributes::Inherited);
        assert!(scheme.inherits_attributes("PY.KEYWORD"));
        assert_eq!(scheme.attributes.len(), 1);
        // A key that the original defines needs to say that it is inherited.
        scheme.set_attributes("DEFAULT_CLASS_NAME", red());
        let own = scheme.parent.as_ref().unwrap().defined_attributes("DEFAULT_INSTANCE_FIELD");
        assert!(matches!(own, Some(OwnAttributes::Defined(_))));
        scheme.set_attributes("DEFAULT_INSTANCE_FIELD", OwnAttributes::Inherited);
        assert!(write_scheme(&scheme).contains(r#"<option name="DEFAULT_INSTANCE_FIELD" baseAttributes="DEFAULT_IDENTIFIER" />"#));
    }

    #[test]
    fn a_copy_has_everything_and_is_based_on_the_default_scheme() {
        let mut scheme = islands();
        scheme.set_attributes("DEFAULT_KEYWORD", red());
        let copy = scheme.copy_as("Mine & yours");
        assert_eq!((copy.origin, copy.parent.as_ref().unwrap().name.as_str()), (SchemeOrigin::User, "Darcula"));
        for key in ["CARET_ROW_COLOR", "CARET_COLOR", "INDENT_GUIDE"] {
            assert_eq!(copy.color(key), scheme.color(key), "{key}");
        }
        assert_eq!(copy.attributes("DEFAULT_KEYWORD"), scheme.attributes("DEFAULT_KEYWORD"));
        assert_eq!(copy.attributes("TEXT"), scheme.attributes("TEXT"));
        let read = read_scheme_file(&write_scheme(&copy), "x", Os::Mac).unwrap();
        assert_eq!(read.name, "Mine & yours");
        assert_eq!(read.attributes("TEXT"), scheme.attributes("TEXT"));
        assert!(!read.differs_from_original());
    }

    #[test]
    fn files_follow_the_schemes() {
        let folder = std::env::temp_dir().join(format!("jolt-schemes-{}", std::process::id()));
        let mut scheme = islands();
        scheme.set_color("CARET_COLOR", OwnColor::Empty);
        let mut schemes = UserSchemes::default();
        schemes.put(scheme.copy_as("a/b"));
        schemes.put(scheme);
        // Unchanged copies have no file.
        schemes.put(Arc::new(load_editor_scheme("Light", Os::Mac).unwrap()).editable());
        schemes.write(&UserSchemes::default(), &folder, Os::Mac).unwrap();
        let names = || files(&folder).into_iter().map(|(_, name)| name).collect::<Vec<_>>();
        assert_eq!(names(), ["_@user_Islands Dark", "a_b"]);
        let read = UserSchemes::read(&folder, Os::Mac);
        assert_eq!(read.own().map(|scheme| scheme.name.as_str()).collect::<Vec<_>>(), ["a/b"]);
        assert_eq!(read.load("Islands Dark", Os::Mac).unwrap().color("CARET_COLOR"), None);
        assert!(read.load("Dark", Os::Mac).unwrap().color("CARET_COLOR").is_some());
        let before = schemes.clone();
        schemes.remove("a/b");
        // A file that came after the folder was read isn't Jolt's to remove.
        std::fs::write(folder.join("new.icls"), write_scheme(&before.get("a/b").unwrap().copy_as("new"))).unwrap();
        schemes.write(&before, &folder, Os::Mac).unwrap();
        assert_eq!(names(), ["_@user_Islands Dark", "new"]);
        UserSchemes::default().write(&schemes, &folder, Os::Mac).unwrap();
        assert_eq!(names(), ["new"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_fallback_tables_are_sorted() {
        for table in [crate::fallback_keys::ATTRIBUTES, crate::fallback_keys::COLORS] {
            assert!(table.is_sorted_by_key(|(key, _)| key));
        }
        assert!(crate::fallback_keys::DEFAULT_COLORS.is_sorted_by_key(|(key, ..)| key));
    }

    #[test]
    fn keys_without_a_value_have_their_default_color() {
        let mut scheme = islands();
        assert_eq!(scheme.color("WARNING_HINT"), None);
        assert_eq!(scheme.color_or_default("WARNING_HINT", true), Some(Color::from_rgb(0x665014)));
        assert_eq!(scheme.color_or_default("WARNING_HINT", false), Some(Color::from_rgb(0xFFF8DC)));
        scheme.set_color("WARNING_HINT", OwnColor::Empty);
        assert_eq!(scheme.color_or_default("WARNING_HINT", true), None);
    }
}
