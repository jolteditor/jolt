//! Icons from intellij-community's `platform/icons` (and a few plugins), embedded in the binary:
//! those listed in `icons.txt`, and those the action descriptors name (`action-icons.txt`).
//!
//! Paths follow IntelliJ's layout, for example `expui/general/add.svg`. Dark themes use the
//! `_dark` variant of an icon when there is one, and a theme's `icons.ColorPalette` can replace
//! colors inside icons (see [`patch_colors`]).

pub mod checkbox;
pub mod expui;
mod gray;
mod patch;
mod stroke;
pub mod toggle;

use std::borrow::Cow;

use rust_embed::RustEmbed;

pub use gray::GrayFilter;
pub use patch::{brighten, colorize, desaturate, gray_of, gray_out, patch_colors};
pub use stroke::stroke_icon;

#[derive(RustEmbed)]
#[folder = "icons/"]
struct Icons;

/// The SVG bytes of the icon at `path`, preferring its `_dark` variant when `dark` is set.
pub fn load(path: &str, dark: bool) -> Option<Cow<'static, [u8]>> {
    if dark
        && let Some(stem) = path.strip_suffix(".svg")
        && let Some(file) = Icons::get(&format!("{stem}_dark.svg"))
    {
        return Some(file.data);
    }
    Icons::get(path).map(|file| file.data)
}

/// How large the icon at `path` is (`Icon.getIconWidth`, `getIconHeight`), by its `<svg>` element.
pub fn size(path: &str) -> Option<(f32, f32)> {
    let svg = load(path, false)?;
    let text = std::str::from_utf8(&svg).ok()?;
    let element = &text[text.find("<svg")?..];
    let element = &element[..element.find('>')?];
    let length = |name: &str| {
        let value = &element[element.find(name)? + name.len()..];
        value[..value.find('"')?].trim_end_matches("px").parse().ok()
    };
    Some((length(" width=\"")?, length(" height=\"")?))
}

/// The icon of an action's `icon` attribute (`AllIcons.Actions.MenuCut`): its path, from the map
/// the sync script writes for the icons the bundled action descriptors name.
pub fn action_icon(reference: &str) -> Option<&'static str> {
    static MAP: std::sync::OnceLock<std::collections::HashMap<&'static str, &'static str>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| {
        include_str!("../action-icons.txt").lines().filter(|line| !line.starts_with('#')).filter_map(|line| line.split_once('=')).collect()
    })
    .get(reference.strip_prefix("com.intellij.icons.").unwrap_or(reference))
    .copied()
}

/// The paths of all bundled icon files, `_dark` variants included.
pub fn paths() -> impl Iterator<Item = Cow<'static, str>> {
    Icons::iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_icons_sizes() {
        assert_eq!(size("expui/diff/arrow@14x14.svg"), Some((14., 14.)));
        assert_eq!(size("expui/actions/diffWithClipboard.svg"), Some((16., 16.)));
        assert_eq!(size("no/such.svg"), None);
    }

    #[test]
    fn every_named_icon_is_bundled() {
        for path in expui::ALL {
            assert!(load(path, false).is_some(), "missing {path}");
            assert!(load(path, true).is_some(), "missing dark {path}");
        }
    }

    #[test]
    fn prefers_dark_variant() {
        let light = load(expui::general::ADD, false).unwrap();
        let dark = load(expui::general::ADD, true).unwrap();
        assert_ne!(light, dark);
    }
}
