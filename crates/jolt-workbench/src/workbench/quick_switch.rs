// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/QuickSwitchSchemeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeSchemesAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeLookAndFeel.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeColorSchemeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeKeymapAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeViewModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeToolWindowLayout.kt
// - platform/platform-impl/src/com/intellij/ide/actions/QuickChangeIdeScaleAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ZoomIdeAction.kt (SwitchIdeScaleAction)
// - platform/platform-impl/src/com/intellij/ide/actions/RestoreNamedLayoutActionGroup.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleCompactModeAction.kt
// - platform/lang-impl/src/com/intellij/ide/actions/QuickChangeInspectionProfileAction.java

//! Quick Switch Scheme: the popups that choose the theme, the editor color scheme, the keymap, the view mode, the layout and
//! the zoom.

use std::time::Duration;

use jolt_settings::{AppearanceOptions, KeymapSchemes, ThemeSync, window_layouts};
use jolt_ui::ide_scale::IdeScale;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle, Numbering, PopupWindow};
use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};

use super::*;
use crate::main_menu::message;

const ACTIONS: &str = "messages.ActionsBundle";
const IDE: &str = "messages.IdeBundle";
/// `AllIcons.Actions.Forward`: the scheme in use.
const CURRENT: &str = "expui/general/right.svg";
/// An entry of the keymaps' that isn't one.
const CONFIGURE_KEYMAP: &str = "keymap.action.configure.keymap";
const INSTALL_KEYMAP: &str = "keymap.action.install.keymap";

/// The entries of `ChangeScheme` that open a popup of their own.
const POPUPS: [&str; 6] = ["ChangeLaf", "ChangeColorScheme", "ChangeKeymap", "ChangeView", "ChangeToolWindowLayout", "ChangeIdeScale"];

/// How long after the selection moved to an entry it is tried out (`QuickChangeLookAndFeelService.switchAlarm`'s delay and
/// `QuickChangeIdeScaleAction.SELECTION_THROTTLING_MS`).
const TRY_DELAY: Duration = Duration::from_millis(500);

/// An entry with the arrow of the one in use (`ourNotCurrentAction` has an empty icon, whose room the list keeps).
fn scheme(id: impl Into<SharedString>, text: impl Into<SharedString>, current: bool) -> ListItem {
    let item = ListItem::new(id, text);
    if current { item.icon(CURRENT) } else { item }
}

/// `DEFAULT_PRESELECT_ACTION`: the first entry that isn't in use.
fn first_other(entries: &[ListEntry]) -> Option<SharedString> {
    entries.iter().find_map(|entry| match entry {
        ListEntry::Item(item) if item.enabled && item.icon.as_deref() != Some(CURRENT) => Some(item.id.clone()),
        _ => None,
    })
}

/// Whether an action of the `ChangeScheme` group applies (`update`): none for another action.
pub(crate) fn is_enabled(id: &str, cx: &App) -> Option<bool> {
    match id {
        // `QuickChangeLookAndFeel.isEnabled`, `QuickChangeColorSchemeAction.isEnabled`: not while the theme follows the system.
        "ChangeLaf" | "ChangeColorScheme" => Some(!ThemeSync::get(cx).enabled),
        "QuickChangeScheme" | "ChangeKeymap" | "ChangeView" | "ChangeToolWindowLayout" => Some(true),
        "ChangeIdeScale" | "SwitchIdeScaleAction" => Some(true),
        _ => ide_zoom::is_enabled(id, cx),
    }
}

/// `QuickChangeToolWindowLayout.update`: with a layout to change to.
fn has_layouts(cx: &App) -> bool {
    window_layouts::get(cx).names().next().is_some()
}

fn schemes_entries(cx: &App) -> Vec<ListEntry> {
    let shown = |entry: &MenuEntry| match entry {
        MenuEntry::Item(item) if item.id == "ChangeToolWindowLayout" => has_layouts(cx),
        // `QuickChangeInspectionProfileAction.update`: only with several profiles, which Jolt doesn't have.
        MenuEntry::Item(item) => item.id != "ChangeInspectionProfile",
        MenuEntry::Separator | MenuEntry::Header(_) => true,
    };
    let mut entries = jolt_ui::popup_menu::ActionGroups::entries("ChangeScheme", cx);
    entries.retain(shown);
    for entry in &mut entries {
        if let MenuEntry::Item(item) = entry {
            // The code style's schemes aren't ported.
            item.unported = !POPUPS.contains(&item.id.as_ref());
            item.set_enabled(is_enabled(&item.id, cx).unwrap_or(false));
        }
    }
    jolt_ui::list_popup::from_menu(entries)
}

fn color_scheme_entries(cx: &App) -> Vec<ListEntry> {
    let theme = cx.theme();
    let default = message(IDE, "scheme.theme.default", &[], cx);
    let schemes = jolt_ui::ColorSchemes::shown(cx).into_iter().flat_map(|group| group.schemes);
    schemes
        .map(|jolt_theme::ShownScheme { name, shown }| {
            let mut item = scheme(name.clone(), shown, theme.editor_scheme().name == name);
            if theme.own_editor_scheme() == name {
                item.secondary = Some(default.clone().into());
            }
            ListEntry::Item(item)
        })
        .collect()
}

fn keymap_entries(cx: &App) -> Vec<ListEntry> {
    let schemes = KeymapSchemes::get(cx);
    let system = cx.global::<jolt_settings::Keymaps>().bundled.clone();
    let mut entries: Vec<_> = schemes
        .names(&system)
        .into_iter()
        .map(|name| {
            let (shown, current) = (schemes.presentable_name(&name), schemes.active == name);
            ListEntry::Item(scheme(format!("Keymap:{name}"), shown, current))
        })
        .collect();
    entries.push(ListEntry::Separator);
    entries.push(ListEntry::Item(ListItem::new(CONFIGURE_KEYMAP, message(IDE, CONFIGURE_KEYMAP, &[], cx))));
    // `ShowPluginsWithSearchOptionAction`: no plugins to get yet.
    entries.push(ListEntry::Item(ListItem::new(INSTALL_KEYMAP, message(IDE, INSTALL_KEYMAP, &[], cx)).enabled(false).unported()));
    entries
}

/// `QuickChangeViewModeAction.getActions`: the entries of `ToggleFullScreenGroup` without its lines, then the presentation assistant.
fn view_mode_entries(full_screen: bool, cx: &App) -> Vec<ListEntry> {
    let mut entries = jolt_ui::popup_menu::ActionGroups::entries("ToggleFullScreenGroup", cx);
    entries.retain(|entry| matches!(entry, MenuEntry::Item(_)));
    let assistant = "TogglePresentationAssistantAction";
    entries.push(MenuEntry::Item(MenuItem::new(assistant, message(ACTIONS, &format!("action.{assistant}.text"), &[], cx))));
    for entry in &mut entries {
        let MenuEntry::Item(item) = entry else { continue };
        let id = item.id.to_string();
        if let Some(key) = mode_text(&id, full_screen, cx) {
            item.text = message(ACTIONS, &key, &[], cx).into();
        }
        let ported = id != "TogglePresentationAssistantAction";
        item.unported = !ported;
        item.set_enabled(ported);
        if matches!(id.as_str(), "ToggleCompactMode" | "TogglePresentationAssistantAction") {
            item.icon = if id == "ToggleCompactMode" && is_compact(cx) { MenuIcon::Checked } else { MenuIcon::Unchecked };
        }
    }
    jolt_ui::list_popup::from_menu(entries)
}

fn layout_entries(cx: &App) -> Vec<ListEntry> {
    let layouts = window_layouts::get(cx);
    let default = message(ACTIONS, "action.RestoreFactoryDefaultLayout.text", &[], cx);
    let current = |name: &str| layouts.active() == name;
    let mut entries = vec![ListEntry::Item(scheme("RestoreFactoryDefaultLayout", default, is_factory_default_active(cx)))];
    entries.extend(
        layouts.names().map(|name| ListEntry::Item(scheme(format!("{}{name}", custom_layouts::APPLY), name.to_owned(), current(name)))),
    );
    entries
}

/// `QuickChangeIdeScaleAction.fillActions`: the scales to choose from, with the one in use.
fn scale_entries(cx: &App) -> Vec<ListEntry> {
    let scale = IdeScale::get(cx);
    let mut options = scale.options().to_vec();
    if let Err(place) = options.binary_search(&scale.current()) {
        options.insert(place, scale.current());
    }
    options.into_iter().map(|percent| ListEntry::Item(ListItem::new(percent.to_string(), format!("{percent}%")))).collect()
}

/// `ToggleCompactModeAction.isSelected`.
pub(crate) fn is_compact(cx: &App) -> bool {
    cx.try_global::<AppearanceOptions>().is_some_and(|options| options.compact_mode)
}

pub(super) fn toggle_compact_mode(cx: &mut App) {
    let mut options = cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default();
    options.compact_mode = !options.compact_mode;
    cx.set_global(options);
    jolt_settings::save(cx);
    cx.refresh_windows();
}

/// `QuickChangeLookAndFeelService.switchLafAndUpdateUI`: the theme set, saved, and every window drawn again in it.
fn switch_theme(id: &str, cx: &mut App) {
    if let Err(error) = Theme::set(id, cx) {
        log::error!("cannot load theme {id:?}: {error}");
        return;
    }
    jolt_settings::save(cx);
    cx.refresh_windows();
}

/// Sets the editor scheme, then offers a theme as dark or as light as it is, where the one in use isn't.
fn choose_color_scheme(name: &str, cx: &mut App) {
    let old = cx.theme().editor_scheme().name.clone();
    Theme::set_editor_scheme(name, cx);
    jolt_settings::change_theme_if_necessary(&old, name, cx);
    jolt_settings::save(cx);
}

impl Workbench {
    /// Opens the popup of one of the actions above; false for another action, or one that doesn't apply.
    pub(super) fn perform_quick_switch(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if is_enabled(id, cx) != Some(true) {
            return false;
        }
        match id {
            "ChangeLaf" => self.show_theme_switcher(window, cx),
            "QuickChangeScheme" => self.show_quick_switch("popup.title.switch", schemes_entries(cx), window, cx, |this, id, window, cx| {
                this.perform_quick_switch(id, window, cx);
            }),
            "ChangeColorScheme" => {
                self.show_quick_switch("action.ChangeColorScheme.text", color_scheme_entries(cx), window, cx, |_, id, _, cx| {
                    choose_color_scheme(id, cx)
                })
            }
            "ChangeKeymap" => self.show_quick_switch("action.ChangeKeymap.text", keymap_entries(cx), window, cx, |this, id, _, cx| {
                if let Some(name) = id.strip_prefix("Keymap:") {
                    let mut schemes = KeymapSchemes::get(cx);
                    schemes.active = name.to_owned();
                    cx.set_global(schemes);
                    jolt_settings::save(cx);
                } else if id == CONFIGURE_KEYMAP {
                    let project = (this.toolbar.project_name.clone(), this.root.clone());
                    cx.defer(move |cx| jolt_settings::open_at(Some(project), "preferences.keymap", cx));
                }
            }),
            "ChangeView" => {
                let entries = view_mode_entries(window.is_fullscreen(), cx);
                self.show_quick_switch("action.ChangeView.text", entries, window, cx, |this, id, window, cx| {
                    this.perform_window_action(id, window, cx);
                })
            }
            "ChangeToolWindowLayout" => {
                self.show_quick_switch("action.ChangeToolWindowLayout.text", layout_entries(cx), window, cx, |this, id, window, cx| {
                    this.perform_layout_action(id, window, cx);
                })
            }
            // `SwitchIdeScaleAction` invokes the other.
            "ChangeIdeScale" | "SwitchIdeScaleAction" => self.show_scale_switcher(window, cx),
            _ => return ide_zoom::perform(id, cx),
        }
        true
    }

    /// `QuickSwitchSchemeAction.showPopup`: a numbered list, the first entry that isn't in use selected, centered in the window.
    fn show_quick_switch(
        &mut self,
        title: &str,
        entries: Vec<ListEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
        choose: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let title = message(if title.starts_with("action.") { ACTIONS } else { IDE }, title, &[], cx);
        // `RestoreNamedLayoutAction` gets its arrow in `update`, after the entry to select is looked for.
        let selected = match &entries[..] {
            [ListEntry::Item(first), ..] if first.id == "RestoreFactoryDefaultLayout" => Some(first.id.clone()),
            _ => first_other(&entries),
        };
        let popup = cx.new(|cx| {
            let popup = ListPopup::new(Some(title.into()), entries, cx)
                .with_style(ListStyle { numbering: Numbering::Digits, ..Default::default() });
            match selected {
                Some(id) => popup.with_selected(&id),
                None => popup,
            }
        });
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            let Some(id) = chosen else { return };
            cx.update_window(handle, |_, window, cx| this.update(cx, |this, cx| choose(this, &id, window, cx)).ok()).ok();
        };
        self.open_centered(popup, on_close, window, cx);
    }

    /// `showCenteredInCurrentWindow`.
    fn open_centered(
        &mut self,
        popup: Entity<ListPopup>,
        on_close: impl FnOnce(Option<SharedString>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // `AbstractPopup.getCenterOf` with `getPreferredContentSize`: the content measured with the
        // popup's border, which the platform's rounded frame replaces once it shows, centered in
        // whole pixels (`StartupUiUtil.getCenterPoint`).
        let size = popup.read(cx).size_for_window(window, cx);
        // `PopupBorder`: `JBUI.CurrentTheme.Popup.borderWidth`.
        let border = cx.theme().int("Popup.borderWidth", 1) as f32;
        let frame = window.bounds();
        let center = |frame: f32, content: f32| ((frame as i32 - (content + 2. * border) as i32) / 2) as f32;
        let origin = frame.origin
            + gpui::point(px(center(f32::from(frame.size.width), size.width)), px(center(f32::from(frame.size.height), size.height)));
        self.toolbar_popup = Some(PopupWindow::open_popup(popup, origin, window, on_close, cx));
    }

    /// `QuickChangeLookAndFeel`: the shown themes in their groups, numbered, the current one
    /// selected, centered in the window (`showCenteredInCurrentWindow`). Moving the selection
    /// switches to its theme half a second later (`ide.instant.theme.switch`); choosing keeps it,
    /// and closing the popup otherwise goes back to the theme it opened with.
    pub(super) fn show_theme_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let initial = cx.theme().id().to_owned();
        let mut entries = Vec::new();
        for group in jolt_theme::shown_themes(jolt_theme::Os::current()) {
            if !entries.is_empty() {
                entries.push(ListEntry::Separator);
            }
            entries.extend(group.into_iter().map(|theme| ListEntry::Item(ListItem::new(theme.id, theme.name))));
        }
        // `ShowPluginsWithSearchOptionAction` ("laf.action.install.theme"): no plugins to get yet.
        entries.push(ListEntry::Separator);
        entries.push(ListEntry::Item(ListItem {
            enabled: false,
            unported: true,
            ..ListItem::new("InstallTheme", "Get More Themes\u{2026}")
        }));
        let popup = ListStyle { numbering: Numbering::Digits, ..Default::default() };
        let popup = cx.new(|cx| ListPopup::new(Some("Theme".into()), entries, cx).with_style(popup));
        let switch = |id: &str, cx: &mut App| {
            if cx.theme().id() != id {
                switch_theme(id, cx);
            }
        };
        self.open_trying(popup, initial, switch, window, cx);
    }

    /// `QuickChangeIdeScaleAction`: the scale in use is selected. The popup is as large as the scale tried out makes it.
    fn show_scale_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = message(ACTIONS, "action.ChangeIdeScale.text", &[], cx);
        let entries = scale_entries(cx);
        let popup = cx.new(|cx| ListPopup::new(Some(title.into()), entries, cx).with_speed_search().with_scale_fit());
        let initial = IdeScale::get(cx).current().to_string();
        let switch = |id: &str, cx: &mut App| {
            if let Ok(percent) = id.parse() {
                ide_zoom::set_scale(percent, cx);
            }
        };
        self.open_trying(popup, initial, switch, window, cx);
    }

    /// Shows a list whose entries are tried out as the selection moves to them, from the one with the id `initial`, which
    /// comes back unless another is chosen.
    fn open_trying(
        &mut self,
        popup: Entity<ListPopup>,
        initial: String,
        switch: impl Fn(&str, &mut App) + Copy + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let pending = generation.clone();
        popup.update(cx, |popup, cx| {
            popup.select_initially(&initial, cx);
            popup.set_on_select(move |id, cx| {
                let id = id.clone();
                let ticket = pending.get() + 1;
                pending.set(ticket);
                let pending = pending.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(TRY_DELAY).await;
                    cx.update(|cx| {
                        if pending.get() == ticket {
                            switch(&id, cx);
                        }
                    })
                })
                .detach();
            });
        });
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            // Nothing still waiting goes ahead.
            generation.set(generation.get() + 1);
            switch(chosen.as_deref().unwrap_or(&initial), cx);
        };
        self.open_centered(popup, on_close, window, cx);
    }
}
