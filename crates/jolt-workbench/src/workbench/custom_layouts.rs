// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/CustomLayoutsActionGroup.kt
// - platform/platform-impl/src/com/intellij/ide/actions/DeleteNamedLayoutAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/LayoutNameInputDialog.kt
// - platform/platform-impl/src/com/intellij/ide/actions/RenameLayoutAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/RestoreDefaultLayoutAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/RestoreFactoryDefaultLayoutAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/StoreDefaultLayoutAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/StoreNewLayoutAction.kt

//! Window | Layouts: the named layouts of the tool windows, restored, saved, renamed and deleted.

use jolt_settings::window_layouts::{self, FACTORY_DEFAULT, WindowLayouts};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::input_dialog::InputDialogOptions;
use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};

use super::window_layout::WindowLayout;
use super::*;
use crate::main_menu::message;

pub(super) const APPLY: &str = "WindowLayout.Apply:";
const RENAME: &str = "WindowLayout.Rename:";
const DELETE: &str = "WindowLayout.Delete:";
/// `ide.max.tool.window.layout.name.length`.
const MAX_NAME_LENGTH: usize = 50;

const ACTIONS: &str = "messages.ActionsBundle";
const IDE: &str = "messages.IdeBundle";

/// `CustomLayoutsActionGroup` in the main menu: a submenu for each named layout, the active one checked.
pub(crate) fn layouts_menu(cx: &App) -> Vec<MenuEntry> {
    menu_of(&window_layouts::get(cx), cx)
}

fn menu_of(layouts: &WindowLayouts, cx: &App) -> Vec<MenuEntry> {
    let item =
        |action: &str, id: String| MenuItem::new(id, message(ACTIONS, &format!("action.CustomLayoutActionsGroup.{action}.text"), &[], cx));
    layouts
        .names()
        // `CustomLayoutActionGroup.update`: "Just in case the layout name is corrupted somehow."
        .filter(|name| !name.trim().is_empty())
        .map(|name| {
            let active = name == layouts.active();
            let first = if active {
                vec![item("Restore", "RestoreDefaultLayout".into()), item("Save", "StoreDefaultLayout".into())]
            } else {
                vec![item("Apply", format!("{APPLY}{name}"))]
            };
            let mut entries: Vec<_> = first.into_iter().map(MenuEntry::Item).collect();
            entries.push(MenuEntry::Item(item("Rename", format!("{RENAME}{name}"))));
            entries.push(MenuEntry::Separator);
            // "The active layout cannot be deleted".
            entries.push(MenuEntry::Item(MenuItem { enabled: !active, ..item("Delete", format!("{DELETE}{name}")) }));
            MenuEntry::Item(MenuItem {
                icon: if active { MenuIcon::Checked } else { MenuIcon::None },
                submenu: Some(entries),
                ..MenuItem::new(format!("CustomLayoutActionGroup:{name}"), name.to_owned())
            })
        })
        .collect()
}

/// Whether the layout that comes with the app is the active one (`RestoreFactoryDefaultLayoutAction.isSelected`).
pub(crate) fn is_factory_default_active(cx: &App) -> bool {
    window_layouts::get(cx).active() == FACTORY_DEFAULT
}

/// `LayoutNameValidator`: a name that is too long says so as it is typed, one that is taken once OK is pressed.
fn name_dialog(title: &str, ok: &str, initial: &str, cx: &App) -> InputDialogOptions {
    let too_long = |name: &str| name.encode_utf16().count() > MAX_NAME_LENGTH;
    let length = MAX_NAME_LENGTH.to_string();
    let too_long_text: SharedString = message(IDE, "dialog.layout.name.too.long", &[&length], cx).into();
    let taken: SharedString = message(IDE, "dialog.layout.already.exists", &[], cx).into();
    InputDialogOptions::new(message(IDE, title, &[], cx), message(IDE, "dialog.new.window.layout.prompt", &[], cx))
        .initial(initial)
        .ok(message(IDE, ok, &[], cx))
        .accepts(move |name| !name.is_empty() && !too_long(name))
        .error(move |name, closing, cx| {
            if closing {
                window_layouts::get(cx).contains(name).then(|| taken.clone())
            } else {
                too_long(name).then(|| too_long_text.clone())
            }
        })
}

impl Workbench {
    /// Runs one of the actions of Window | Layouts; false for another, or one that doesn't apply.
    pub(super) fn perform_layout_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            "RestoreFactoryDefaultLayout" => self.restore_named_layout(FACTORY_DEFAULT, window, cx),
            "RestoreDefaultLayout" => {
                let name = window_layouts::get(cx).active().to_owned();
                self.restore_named_layout(&name, window, cx)
            }
            "StoreDefaultLayout" => {
                let layouts = window_layouts::get(cx);
                if layouts.active() == FACTORY_DEFAULT {
                    return false;
                }
                self.save_named_layout(layouts.active(), cx)
            }
            "StoreNewLayout" => {
                let this = cx.weak_entity();
                let save = move |name: String, cx: &mut App| _ = this.update(cx, |this, cx| this.save_named_layout(&name, cx));
                name_dialog("dialog.new.window.layout.title", "button.save", "", cx).show(window, save, cx)
            }
            _ => {
                if let Some(name) = id.strip_prefix(APPLY) {
                    self.restore_named_layout(name, window, cx)
                } else if let Some(name) = id.strip_prefix(RENAME) {
                    let old = name.to_owned();
                    let rename = move |name: String, cx: &mut App| {
                        window_layouts::rename(&old, &name, cx);
                        crate::main_menu::rebuild(cx);
                    };
                    name_dialog("dialog.rename.window.layout.title", "button.rename", name, cx).show(window, rename, cx)
                } else if let Some(name) = id.strip_prefix(DELETE) {
                    delete_named_layout(name.to_owned(), window, cx)
                } else {
                    return false;
                }
            }
        }
        true
    }

    /// `ToolWindowDefaultLayoutManager.restoreLayout`.
    fn restore_named_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        window_layouts::activate(name, cx);
        // The tool windows as they are follow the layout's settings first (`uiSettingsChanged`).
        self.update_docked_areas(window, cx);
        let layout = WindowLayout::named(window_layouts::get(cx).active_layout());
        self.set_window_layout(layout, window, cx);
        cx.defer(|cx| {
            crate::main_menu::rebuild(cx);
            cx.refresh_windows();
        });
    }

    /// `ToolWindowDefaultLayoutManager.saveLayout`.
    fn save_named_layout(&mut self, name: &str, cx: &mut Context<Self>) {
        window_layouts::save(name, self.window_layout().to_json(), cx);
        cx.defer(crate::main_menu::rebuild);
    }
}

/// `DeleteNamedLayoutAction.actionPerformed`: after the question.
fn delete_named_layout(name: String, window: &mut Window, cx: &mut App) {
    let options = AlertOptions {
        title: message(IDE, "title.delete", &[], cx).into(),
        message: message(IDE, "dialog.delete.window.layout.prompt", &[&name], cx).into(),
        options: vec![message(IDE, "button.delete", &[], cx).into(), "Cancel".into()],
        default: 0,
        icon: AlertIcon::Question,
        do_not_ask: None,
        help: false,
    };
    let delete = move |choice, cx: &mut App| {
        if choice == Some(0) {
            window_layouts::delete(&name, cx);
            crate::main_menu::rebuild(cx);
        }
    };
    AlertDialog::show(options, window, delete, cx);
}
