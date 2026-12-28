// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/ColorButton.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/InstallButton.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/UpdateButton.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/RestartButton.java
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/buttons/OptionButton.kt
// - platform/platform-impl/src/com/intellij/ide/plugins/newui/buttons/InstallOptionButton.kt

//! The buttons that install and update something, as beside a plugin: in green or blue, and all as wide for whatever they say.

use gpui::{App, ElementId, SharedString};

use crate::ActiveTheme as _;
use crate::button::{Button, INSETS, OptionButton, OptionList};
use crate::popup_menu::ActionTexts;

const BUNDLE: &str = "messages.IdeBundle";

/// `ColorButton.setWidth72`, inside a button's insets.
pub const WIDTH: f32 = 72.;
/// The same for one that says how far something is (`InstallButton.setEnabled`).
pub const STATUS_WIDTH: f32 = 80.;

/// How much such a button stands out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Prominence {
    /// As any other button (`useSecondaryStyle`).
    Plain,
    /// Its outline and its text in color, as in a list.
    #[default]
    Outlined,
    /// All of it in color, as on a page of its own (`fill`).
    Filled,
}

impl Button {
    /// "Install". Where that isn't possible, as in a version that is too old, disable it (`isUpgradeRequired`).
    pub fn install(id: impl Into<ElementId>, prominence: Prominence, cx: &App) -> Self {
        let label = message("action.AnActionButton.text.install", "Install", cx);
        Self::new(id, label).fixed_width(WIDTH + 2. * INSETS).install_colors(prominence, cx)
    }

    /// The same button once it says `status`, such as "Installed", and does nothing any more.
    pub fn install_status(id: impl Into<ElementId>, status: impl Into<SharedString>) -> Self {
        Self::new(id, status).fixed_width(STATUS_WIDTH + 2. * INSETS).enabled(false)
    }

    /// "Restart IDE" in the place of "Install", as wide as its text.
    pub fn restart(id: impl Into<ElementId>, label: impl Into<SharedString>, prominence: Prominence, cx: &App) -> Self {
        Self::new(id, label).install_colors(prominence, cx)
    }

    /// "Update", which is filled or plain.
    pub fn update(id: impl Into<ElementId>, prominence: Prominence, cx: &App) -> Self {
        let button = Self::new(id, message("plugins.configurable.update.button", "Update", cx)).fixed_width(WIDTH + 2. * INSETS);
        if prominence == Prominence::Plain {
            return button;
        }
        let theme = cx.theme();
        let blue = by_theme(cx, 0x1D73BF, 0x134D80);
        let fill = theme.color_or("Plugins.Button.updateBackground", blue);
        let border = theme.color_or("Plugins.Button.updateBorderColor", blue);
        button.colors(fill, border, theme.color_or("Plugins.Button.updateForeground", by_theme(cx, 0xFFFFFF, 0xBBBBBB)))
    }

    /// `InstallButton.setButtonColors`. The look and feel doesn't read the colors that it sets for a button with the focus.
    fn install_colors(self, prominence: Prominence, cx: &App) -> Self {
        let theme = cx.theme();
        let green = by_theme(cx, 0x5D9B47, 0x2B7B50);
        let border = theme.color_or("Plugins.Button.installBorderColor", green);
        match prominence {
            Prominence::Plain => self,
            Prominence::Outlined => {
                // `PluginManagerConfigurable.MAIN_BG_COLOR`.
                let list = theme.color_or("List.background", by_theme(cx, 0xFFFFFF, 0x313335));
                let page = theme.color_opt("Plugins.background").unwrap_or(list);
                let fill = theme.color_opt("Plugins.Button.installBackground").unwrap_or(page);
                self.colors(fill, border, theme.color_or("Plugins.Button.installForeground", green))
            }
            Prominence::Filled => {
                let fill = theme.color_or("Plugins.Button.installFillBackground", green);
                self.colors(fill, border, theme.color_or("Plugins.Button.installFillForeground", by_theme(cx, 0xFFFFFF, 0xBBBBBB)))
            }
        }
    }
}

impl OptionButton {
    /// "Install" with other ways to do it (`InstallOptionButton`). Its list has [`Self::install_list`]'s look.
    pub fn install(id: impl Into<ElementId>, cx: &App) -> Self {
        Self::new(id, message("action.AnActionButton.text.install", "Install", cx)).main_width(WIDTH)
    }

    /// The same button once it says `status`.
    pub fn install_status(id: impl Into<ElementId>, status: impl Into<SharedString>) -> Self {
        Self::new(id, status).main_width(STATUS_WIDTH).enabled(false)
    }

    /// The list of such a button and of others on the plugin pages (`buttons.OptionButton`): closer to it, on a list's background,
    /// without lines between the options and with none of them chosen at first.
    pub fn install_list(cx: &App) -> OptionList {
        let background = Some(cx.theme().color_or("List.background", 0x191A1C));
        OptionList { below: -2., background, separators: false, chooses_first: false }
    }
}

fn message(key: &str, otherwise: &'static str, cx: &App) -> SharedString {
    ActionTexts::message(BUNDLE, key, &[], cx).unwrap_or_else(|| otherwise.into())
}

/// `JBColor`.
fn by_theme(cx: &App, light: u32, dark: u32) -> u32 {
    if cx.theme().is_dark() { dark } else { light }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_popup::{ListEntry, ListItem, ListPopup};
    use gpui::{AppContext as _, Bounds, point, px, size};

    #[gpui::test]
    fn the_list_is_close_to_its_button(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            let list = OptionButton::install_list(cx);
            let width = OptionButton::width_around_main(WIDTH, cx);
            assert_eq!(width, 103.);
            let arrow = Bounds::new(point(px(172.), px(50.)), size(px(31.), px(34.)));
            let (origin, style) = list.place(width, arrow, cx);
            assert_eq!((origin, style.min_width), (point(px(104.), px(82.)), 97.));
            let entries = list.entries(["One", "Two"].map(|text| ListItem::new(text, text)));
            assert!(!entries.iter().any(|entry| matches!(entry, ListEntry::Separator)));
            let popup = cx.new(|cx| ListPopup::new(None, entries.clone(), cx).with_style(style));
            assert_eq!(popup.read(cx).selected_id(), None);
            // As other option buttons have it.
            let (origin, style) = OptionList::default().place(width, arrow, cx);
            assert_eq!(origin, point(px(104.), px(90.)));
            assert_eq!(OptionList::default().entries(["One", "Two"].map(|text| ListItem::new(text, text))).len(), 3);
            let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style));
            assert_eq!(popup.read(cx).selected_id().as_deref(), Some("One"));
        });
    }
}
