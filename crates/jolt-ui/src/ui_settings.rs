// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettings.kt
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java (checkModifiers)
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java (getDnDActionForPlatformAction)

//! The options of Settings | Appearance that the shared components go by.

use gpui::{App, Global, Window};

/// The part of `UISettings` that the components read, with its defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiSettings {
    /// `keepPopupsForToggles`: a toggle leaves its menu open.
    pub keep_popups_for_toggles: bool,
    /// `showIconsInMenus`.
    pub icons_in_menus: bool,
    /// `!disableMnemonics`: menus underline the letters that choose their items.
    pub mnemonics_in_menus: bool,
    /// `!disableMnemonicsInControls`: Alt and a letter of a control's text press it.
    pub mnemonics_in_controls: bool,
    /// `dndWithPressedAltOnly`.
    pub drag_with_alt: bool,
    /// `DrawUtil.isSimplifiedUI`, on in Power Save Mode and over a remote desktop: nothing shimmers, glides or fades, and balloons have
    /// no shadow.
    pub simplified: bool,
}

impl Default for UiSettings {
    fn default() -> Self {
        let mnemonics_in_menus = !cfg!(target_os = "macos");
        Self {
            keep_popups_for_toggles: true,
            icons_in_menus: true,
            mnemonics_in_menus,
            mnemonics_in_controls: true,
            drag_with_alt: false,
            simplified: false,
        }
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

    /// `getDnDActionForPlatformAction`: whether what is dragged would be copied, with the keys held now. Dragging with Option (Alt) only
    /// turns what the key does around.
    pub fn copies_dragged(window: &Window, cx: &App) -> bool {
        Self::copies(crate::popup_window::held_modifiers(window, cx), cx)
    }

    /// The same for files from another program, during whose drag the window hears of no keys.
    pub fn copies_files(window: &Window, cx: &App) -> bool {
        let held = crate::popup_window::held_modifiers(window, cx);
        #[cfg(target_os = "macos")]
        let held = {
            let alt = objc2_app_kit::NSEvent::modifierFlags_class().contains(objc2_app_kit::NSEventModifierFlags::Option);
            gpui::Modifiers { alt: held.alt || alt, ..held }
        };
        Self::copies(held, cx)
    }

    fn copies(held: gpui::Modifiers, cx: &App) -> bool {
        let held = if cfg!(target_os = "macos") { held.alt } else { held.control };
        held != Self::get(cx).drag_with_alt
    }

    /// For an `on_modifiers_changed` around the elements that [`Self::may_drag`].
    pub fn drag_keys_changed(window: &mut Window, cx: &App) {
        if Self::get(cx).drag_with_alt {
            window.refresh();
        }
    }
}
