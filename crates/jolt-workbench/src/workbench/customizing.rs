// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/CustomizeMainToolbarAction.kt
// - platform/platform-impl/src/com/intellij/ui/codeFloatingToolbar/CustomizeCodeFloatingToolbarAction.kt

//! The toolbars that the user can change, and the buttons that were added to the main one.

use super::*;
use crate::main_toolbar::ToolbarWidget;
use crate::main_toolbar::contents::{self, ToolbarContents};

pub(crate) const CUSTOMIZE_MAIN_TOOLBAR: &str = "CustomizeMainToolbarAction";
const CUSTOMIZE_CODE_TOOLBAR: &str = jolt_editor::selection_toolbar::CUSTOMIZE;

/// Whether `id` opens the Customize Toolbar dialog.
pub(crate) fn is_customizing(id: &str) -> bool {
    matches!(id, CUSTOMIZE_MAIN_TOOLBAR | CUSTOMIZE_CODE_TOOLBAR)
}

/// Opens the dialog of the toolbar that the action `id` is about; false for another action.
pub(crate) fn customize(id: &str, window: &mut Window, cx: &mut App) -> bool {
    let (group, name) = match id {
        CUSTOMIZE_MAIN_TOOLBAR => (contents::GROUP, contents::title(cx)),
        CUSTOMIZE_CODE_TOOLBAR => (jolt_editor::selection_toolbar::GROUP, code_toolbar_name(cx)),
        _ => return false,
    };
    jolt_settings::customize_toolbar::open(group, name, window, cx);
    true
}

/// What the changes remember the toolbar over selected text by.
pub fn code_toolbar_name(cx: &App) -> SharedString {
    ActionTexts::message("messages.ActionsBundle", "group.Floating.CodeToolbar.text", &[], cx).unwrap_or_default()
}

impl Workbench {
    /// A button that the user has added to the main toolbar was pressed.
    pub(super) fn added_action_clicked(&mut self, index: usize, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let contents = ToolbarContents::get(cx);
        let Some(action) = contents.action(index) else { return };
        let Some(menu) = &action.menu else {
            return window.dispatch_action(Box::new(jolt_ui::PerformAction { id: action.id.clone() }), cx);
        };
        let entries = jolt_ui::list_popup::from_menu(crate::main_menu::PresentMenu::entries(menu, cx));
        let frame = window.window_handle();
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            jolt_ui::list_popup::ListStyle::actions(),
            under_button(bounds, window),
            window,
            move |id, cx| {
                let perform = jolt_ui::PerformAction { id };
                frame.update(cx, |_, window, cx| window.dispatch_action(Box::new(perform), cx)).ok();
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
        self.toolbar.popup = Some(ToolbarWidget::Action(index));
        cx.notify();
    }
}
