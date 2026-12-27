// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/UiThemePaletteCheckBoxScope.kt.

//! The New UI themes' check box colors (`NewThemeCheckboxPatcher`): every painted element of a
//! check box icon has an id naming its palette keys, `fill_stroke` or one key for both, and the
//! theme's `ColorPalette` gives those keys colors.

use std::borrow::Cow;
use std::collections::HashMap;

use jolt_theme::Color;

/// The palette keys a theme may set (`UiThemePaletteCheckBoxScope.paletteNames`).
pub const PALETTE_NAMES: &[&str] = &[
    "Checkbox.Background.Default",
    "Checkbox.Border.Default",
    "Checkbox.Foreground.Selected",
    "Checkbox.Background.Selected",
    "Checkbox.Border.Selected",
    "Checkbox.Focus.Wide",
    "Checkbox.Foreground.Disabled",
    "Checkbox.Background.Disabled",
    "Checkbox.Border.Disabled",
];

/// Whether an icon path is in the check box scope: the theme's check box and radio button icons.
pub fn in_scope(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("checkBox") || name.starts_with("radio")
}

/// Returns `svg` with the fill and stroke of each element whose id names palette keys set to
/// those keys' colors.
pub fn patch_ids<'a>(svg: &'a [u8], palette: &HashMap<String, Color>) -> Cow<'a, [u8]> {
    if palette.is_empty() {
        return Cow::Borrowed(svg);
    }
    patch_elements(svg, |tag| {
        let id = attribute(tag, "id")?;
        let (fill_key, stroke_key) = id.split_once('_').unwrap_or((id, id));
        Some((palette.get(fill_key).copied(), palette.get(stroke_key).copied()))
    })
}

/// Returns `svg` with the fill and the stroke it has of each element set to the colors `colors`
/// gives for its tag. A color's own alpha replaces the element's opacity.
pub(crate) fn patch_elements(svg: &[u8], colors: impl Fn(&str) -> Option<(Option<Color>, Option<Color>)>) -> Cow<'_, [u8]> {
    let Ok(text) = std::str::from_utf8(svg) else { return Cow::Borrowed(svg) };
    let mut out = String::with_capacity(text.len() + 32);
    let mut rest = text;
    let mut changed = false;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start..].find('>') else { break };
        let tag = &rest[start..start + len + 1];
        out.push_str(&rest[..start]);
        let mut patched = tag.to_owned();
        if let Some((fill, stroke)) = colors(tag) {
            for (name, color) in [("fill", fill), ("stroke", stroke)] {
                let Some(color) = color else { continue };
                let Some(value) = attribute(&patched, name) else { continue };
                let old = format!(" {name}=\"{value}\"");
                let mut new = format!(" {name}=\"#{}\"", color.to_hex(false));
                if color.a != 0xFF {
                    new.push_str(&format!(" {name}-opacity=\"{:.3}\"", color.a as f32 / 255.0));
                }
                if let Some(opacity) = attribute(&patched, &format!("{name}-opacity")) {
                    patched = patched.replacen(&format!(" {name}-opacity=\"{opacity}\""), "", 1);
                }
                patched = patched.replacen(&old, &new, 1);
                changed = true;
            }
        }
        out.push_str(&patched);
        rest = &rest[start + len + 1..];
    }
    if !changed {
        return Cow::Borrowed(svg);
    }
    out.push_str(rest);
    Cow::Owned(out.into_bytes())
}

/// `Icon.colorizeIfPossible` of `GotItComponentBuilder.kt`: everything filled in `fill` and every line in `stroke`, but for an element
/// that names a color of the other kind for either of them.
pub fn fill_and_stroke(svg: &[u8], fill: Color, stroke: Color) -> Cow<'_, [u8]> {
    patch_elements(svg, |tag| {
        let painted = |name| attribute(tag, name).is_some_and(|value| value != "none");
        let names = |key, kind| attribute(tag, key).is_some_and(|value| value.ends_with(kind));
        let filled = if names("color-fill-key", "-stroke") { stroke } else { fill };
        let lined = if names("color-stroke-key", "-fill") { fill } else { stroke };
        Some((painted("fill").then_some(filled), painted("stroke").then_some(lined)))
    })
}

/// An attribute's value in a tag (` name="value"`).
pub(crate) fn attribute<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let needle = format!(" {name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let len = tag[start..].find('"')?;
    Some(&tag[start..start + len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_and_strokes_take_a_color_each() {
        let svg = br##"<svg fill="none"><path fill="#fff" stroke="none"/><path stroke="#000" color-stroke-key="Blue-fill"/></svg>"##;
        let (white, red) = (Color::WHITE, Color::rgba(255, 0, 0, 255));
        let out = super::fill_and_stroke(svg, red, white).into_owned();
        assert_eq!(
            String::from_utf8(out).unwrap().to_lowercase(),
            r##"<svg fill="none"><path fill="#ff0000" stroke="none"/><path stroke="#ff0000" color-stroke-key="blue-fill"/></svg>"##
        );
    }

    #[test]
    fn patches_fill_and_stroke_by_id() {
        let svg =
            br##"<svg><rect id="Checkbox.Background.Default_Checkbox.Border.Default" x="4.5" fill="#2B2D30" stroke="#5A5D63"/></svg>"##;
        let palette = HashMap::from([
            ("Checkbox.Background.Default".to_owned(), Color::from_hex("#FFFFFF").unwrap()),
            ("Checkbox.Border.Default".to_owned(), Color::from_hex("#A8ADBD").unwrap()),
        ]);
        let out = patch_ids(svg, &palette);
        let out = std::str::from_utf8(&out).unwrap();
        assert!(out.contains(r##"fill="#ffffff""##) || out.contains(r##"fill="#FFFFFF""##), "{out}");
        assert!(out.to_lowercase().contains(r##"stroke="#a8adbd""##), "{out}");
    }
}
