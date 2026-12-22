// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaOnOffButtonUI.kt.

//! The on/off switch icons' colors (`TogglePalettePatcher`): their elements name the theme colors
//! of their fill and stroke.

use std::borrow::Cow;

use jolt_theme::Color;

use crate::checkbox::{attribute, patch_elements};

/// Whether an icon path is one of the switch's (`toggleOn.svg`, `toggleOffFocused.svg`).
pub fn in_scope(path: &str) -> bool {
    path.starts_with("toggleOn") || path.starts_with("toggleOff")
}

/// Returns `svg` with the fill and stroke of each element that names a theme color
/// (`color-fill-key`, `color-stroke-key`) set to what `color` gives for that name.
pub fn patch_keys(svg: &[u8], color: impl Fn(&str) -> Option<Color>) -> Cow<'_, [u8]> {
    let named = |tag: &str, key: &str| attribute(tag, key).and_then(&color);
    patch_elements(svg, |tag| Some((named(tag, "color-fill-key"), named(tag, "color-stroke-key"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_color_brings_its_own_opacity() {
        let svg = br#"<svg><path fill="white" color-fill-key="bg" fill-opacity="0.23"/><path stroke="white" color-stroke-key="notch" stroke-opacity="0"/><path fill="red" color-fill-key="none"/></svg>"#;
        let out = patch_keys(svg, |key| match key {
            "bg" => Some(Color::rgba(0, 0, 0, 0x80)),
            "notch" => Some(Color::from_rgb(0x112233)),
            _ => None,
        });
        let out = std::str::from_utf8(&out).unwrap();
        assert!(out.contains(r##"<path fill="#000000" fill-opacity="0.502" color-fill-key="bg"/>"##), "{out}");
        assert!(out.contains(r##"<path stroke="#112233" color-stroke-key="notch"/>"##), "{out}");
        assert!(out.contains(r#"fill="red""#), "{out}");
    }
}
