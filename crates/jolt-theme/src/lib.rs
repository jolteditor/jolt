//! UI themes in IntelliJ's `*.theme.json` format.
//!
//! A theme names a parent and overrides some of its keys. [`load_theme`] merges the chain (for
//! example Islands Dark, then New UI Dark, then Darcula) and resolves named colors, and
//! [`UiDefaults`] holds the result in the form components read: typed values by key.

mod bean;
mod color;
mod color_map;
mod editor_scheme;
mod fallback_keys;
mod registry;
mod theme;
mod user_schemes;
mod value;

use std::fmt;

pub use bean::{ThemeBean, import_from_parent_theme, read_theme};
pub use color::Color;
pub use color_map::ColorValue;
pub use editor_scheme::{
    EDITOR_SCHEMES, EditorColorsScheme, EffectType, FontStyle, OwnAttributes, OwnColor, SchemeOrigin, TextAttributes,
    fallback_attributes_key, fallback_color_key, load_editor_scheme, read_schemes,
};
pub use registry::*;
pub use theme::{UiDefaults, UiTheme};
pub use user_schemes::{
    EDITABLE_COPY_PREFIX, ImportError, UserSchemes, export_scheme, exported_file_name, import_scheme, read_scheme_file, write_scheme,
};
pub use value::{Border, Insets, Size, Value, parse_string_value, parse_ui_theme_value};

/// The operating system, which selects `os.mac`, `os.windows` and `os.linux` values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Windows,
    Linux,
}

impl Os {
    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    pub(crate) const fn theme_key(self) -> &'static str {
        match self {
            Os::Mac => "os.mac",
            Os::Windows => "os.windows",
            Os::Linux => "os.linux",
        }
    }
}

#[derive(Debug)]
pub enum ThemeError {
    Json(serde_json::Error),
    NotAnObject,
    Xml(String),
    NotFound(String),
    ParentCycle(String),
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThemeError::Json(error) => write!(f, "invalid theme JSON: {error}"),
            ThemeError::NotAnObject => write!(f, "a theme file must contain a JSON object"),
            ThemeError::Xml(error) => write!(f, "invalid scheme XML: {error}"),
            ThemeError::NotFound(id) => write!(f, "no theme with id {id:?}"),
            ThemeError::ParentCycle(id) => write!(f, "the parents of theme {id:?} form a cycle"),
        }
    }
}

impl std::error::Error for ThemeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ThemeError::Json(error) => Some(error),
            _ => None,
        }
    }
}
