// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/OnOffButton.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaOnOffButtonUI.kt

//! An on/off switch (`DarculaOnOffButtonUI`): a track with a notch at its on or off end, drawn from
//! the `toggle*.svg` icons in the theme's colors. So far it only shows a state, in list rows.

use gpui::{App, IntoElement, RenderOnce, Window, px};

/// The size of every `toggle*.svg`, the focus ring's room around the track included.
pub const WIDTH: f32 = 32.;
pub const HEIGHT: f32 = 22.;

/// `DarculaOnOffButtonUI.getIcon`: a disabled switch has no focused look.
fn icon_path(on: bool, enabled: bool, focused: bool) -> String {
    let base = if on { "toggleOn" } else { "toggleOff" };
    let state = match (enabled, focused) {
        (false, _) => "Disabled",
        (true, true) => "Focused",
        (true, false) => "",
    };
    format!("{base}{state}.svg")
}

#[derive(IntoElement)]
pub struct OnOffButton {
    on: bool,
    enabled: bool,
    focused: bool,
}

impl OnOffButton {
    pub fn new(on: bool) -> Self {
        Self { on, enabled: true, focused: false }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }
}

impl RenderOnce for OnOffButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        crate::icon(icon_path(self.on, self.enabled, self.focused)).area(px(WIDTH), px(HEIGHT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_has_an_icon() {
        for on in [false, true] {
            for (enabled, focused) in [(true, false), (true, true), (false, false), (false, true)] {
                let path = icon_path(on, enabled, focused);
                assert!(jolt_icons::load(&path, true).is_some(), "missing {path}");
            }
        }
        assert_eq!(icon_path(true, false, true), "toggleOnDisabled.svg");
    }
}
