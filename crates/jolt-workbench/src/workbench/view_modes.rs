// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleDistractionFreeModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/TogglePresentationModeAction.java (the tool windows)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/CustomWindowHeaderUtil.kt

//! The view modes as a project window goes in and out of them, and the narrow window header without the main toolbar.

use jolt_editor::ViewMode;
use jolt_settings::view_modes;

use super::*;

/// `CustomWindowHeaderUtil.isCompactHeader`: the window's title in place of the main toolbar.
pub(crate) fn has_compact_header(cx: &App) -> bool {
    ViewMode::get(cx).distraction_free || !frame_options::options(cx).main_toolbar
}

/// `getPreferredWindowHeaderHeight`.
pub(crate) fn header_height(cx: &App) -> Pixels {
    if has_compact_header(cx) { main_toolbar_theme::COMPACT_HEADER_HEIGHT } else { main_toolbar_theme::height(cx.theme()) }
}

/// The key of a view mode's text in ActionsBundle: what the action would change to (`update`); none for another action.
pub(crate) fn mode_text(id: &str, full_screen: bool, cx: &App) -> Option<String> {
    let mode = ViewMode::get(cx);
    let (text, on) = match id {
        "TogglePresentationMode" => ("", false),
        "ToggleDistractionFreeMode" => ("", mode.distraction_free),
        // `isZenModeEnabled`.
        "ToggleZenMode" => ("", mode.distraction_free && full_screen),
        "ToggleFullScreen" => (".text", full_screen),
        _ => return None,
    };
    Some(format!("action.{id}{text}.{}", if on { "exit" } else { "enter" }))
}

impl Workbench {
    /// `ToggleDistractionFreeModeAction.actionPerformed`.
    pub(super) fn toggle_distraction_free_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if view_modes::toggle_distraction_free_mode(cx) {
            self.store_tool_windows(window, cx);
        } else {
            self.restore_tool_windows(window, cx);
        }
        cx.defer(|cx| {
            crate::main_menu::rebuild(cx);
            cx.refresh_windows();
        });
    }

    /// `storeToolWindows`: they all hide, to be back as they were later.
    fn store_tool_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<_> = self.tool_windows.iter().filter(|tool| tool.visible).map(|tool| tool.id).collect();
        if shown.is_empty() {
            return;
        }
        self.layout_to_restore = Some(self.window_layout());
        for id in shown {
            self.hide_tool_window(id, window, cx);
        }
        self.activate_editor(window, cx);
    }

    /// `restoreToolWindows`.
    fn restore_tool_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(layout) = self.layout_to_restore.take() {
            self.set_window_layout(layout, window, cx);
        }
    }

    /// Has the window's own buttons in the middle of a header that got another height, on the screen.
    pub(super) fn update_window_buttons(&mut self, window: &Window, cx: &App) {
        let height = header_height(cx);
        let on_screen = height * jolt_ui::ide_scale::factor();
        if std::mem::replace(&mut self.header_height, on_screen) != on_screen {
            window.set_traffic_light_position(crate::traffic_light_position(height));
        }
    }
}
