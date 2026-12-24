// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettings.kt
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java (checkModifiers)

//! The options of Settings | Appearance that the shared components go by.

use gpui::{App, Global, Window};

/// The part of `UISettings` that the components read, with its defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiSettings {
    /// `keepPopupsForToggles`: a toggle leaves its menu open.
    pub keep_popups_for_toggles: bool,
    /// `showIconsInMenus`.
    pub icons_in_menus: bool,
    /// `dndWithPressedAltOnly`.
    pub drag_with_alt: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { keep_popups_for_toggles: true, icons_in_menus: true, drag_with_alt: false }
    }
}

impl Global for UiSettings {}

impl UiSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }

    /// `MouseDragHelper.checkModifiers`: whether a drag may start with the keys held now. An element that moves takes
    /// `on_drag` only then, so its window needs a new frame as they change ([`Self::drag_keys_changed`]).
    pub fn may_drag(window: &Window, cx: &App) -> bool {
        !Self::get(cx).drag_with_alt || window.modifiers().alt
    }

    /// For an `on_modifiers_changed` around the elements that [`Self::may_drag`].
    pub fn drag_keys_changed(window: &mut Window, cx: &App) {
        if Self::get(cx).drag_with_alt {
            window.refresh();
        }
    }
}
