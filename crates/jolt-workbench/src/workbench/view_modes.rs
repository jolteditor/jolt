// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleDistractionFreeModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/TogglePresentationModeAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleZenModeAction.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/CustomWindowHeaderUtil.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ProjectFrameCustomHeaderHelper.kt (isCustomFrameHeaderVisible)

//! The view modes as a project window goes in and out of them, and the narrow window header without the main toolbar.

use std::time::Duration;

use jolt_editor::ViewMode;
use jolt_settings::{ProjectProperties, view_modes};
use jolt_ui::ide_scale::{IdeScale, area_to_screen, is_presentation_mode};

use super::*;

/// The project's property for whether its window was in full screen before presentation mode.
const FULL_SCREEN_BEFORE: &str = "full.screen.before.presentation.mode";
/// How often to look whether a window has left full screen, and how many times.
const LEAVING: (Duration, usize) = (Duration::from_millis(50), 60);

/// `CustomWindowHeaderUtil.isCompactHeader`: the window's title in place of the main toolbar.
pub(crate) fn has_compact_header(cx: &App) -> bool {
    ViewMode::get(cx).minimal_header || !frame_options::options(cx).main_toolbar
}

/// `isCustomFrameHeaderVisible`: the narrow header goes in full screen.
pub(super) fn has_header(window: &Window, cx: &App) -> bool {
    !window.is_fullscreen() || !has_compact_header(cx)
}

/// The room the header takes in `window`.
pub(super) fn shown_header_height(window: &Window, cx: &App) -> Pixels {
    if has_header(window, cx) { header_height(cx) } else { px(0.) }
}

/// `getPreferredWindowHeaderHeight`.
pub(crate) fn header_height(cx: &App) -> Pixels {
    if has_compact_header(cx) { main_toolbar_theme::COMPACT_HEADER_HEIGHT } else { main_toolbar_theme::height(cx.theme()) }
}

/// The key of a view mode's text in ActionsBundle: what the action would change to (`update`); none for another action.
pub(crate) fn mode_text(id: &str, full_screen: bool, cx: &App) -> Option<String> {
    let mode = ViewMode::get(cx);
    let (text, on) = match id {
        "TogglePresentationMode" => ("", is_presentation_mode(cx)),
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
            self.store_tool_windows(false, window, cx);
        } else {
            self.restore_tool_windows(false, window, cx);
        }
        refresh(cx);
    }

    /// `setPresentationMode`: another scale, nothing but the main toolbar and the editors, in full screen.
    pub(super) fn toggle_presentation_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let enter = !is_presentation_mode(cx);
        self.store_tool_windows(ViewMode::get(cx).distraction_free, window, cx);
        IdeScale { presentation_mode: enter, ..IdeScale::get(cx) }.set(cx);
        refresh(cx);
        // `tweakFrameFullScreen`.
        let full_screen = window.is_fullscreen();
        if enter {
            ProjectProperties::set(&self.root, FULL_SCREEN_BEFORE, serde_json::json!(full_screen));
        }
        let wanted = enter || full_screen && ProjectProperties::get(&self.root, FULL_SCREEN_BEFORE).is_some_and(|before| before == true);
        // The size of the window once it has left full screen, on the screen, as the scale changes.
        let size = area_to_screen(window.window_bounds().get_bounds()).size;
        if wanted != full_screen {
            window.toggle_fullscreen();
        }
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..LEAVING.1 {
                let there = move |window: &mut Window, _: &mut App| {
                    let now = area_to_screen(window.bounds()).size;
                    let has_size = (now.width - size.width).abs() < px(1.) && (now.height - size.height).abs() < px(1.);
                    window.is_fullscreen() == wanted && (wanted || !full_screen || has_size)
                };
                // The new scale is there by then, too.
                cx.background_executor().timer(LEAVING.0).await;
                if cx.update(there).unwrap_or(true) {
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| this.restore_tool_windows(ViewMode::get(cx).distraction_free, window, cx)).ok();
        })
        .detach();
    }

    /// `applyZenMode`: distraction free mode in full screen, or neither.
    pub(super) fn toggle_zen_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `isZenModeEnabled`.
        let enter = !(ViewMode::get(cx).distraction_free && window.is_fullscreen());
        if ViewMode::get(cx).distraction_free != enter {
            self.toggle_distraction_free_mode(window, cx);
        }
        if window.is_fullscreen() != enter {
            window.toggle_fullscreen();
        }
    }

    /// `EditorCenterViewToggleAction`.
    pub(super) fn toggle_center_view(&mut self, cx: &mut Context<Self>) {
        view_modes::toggle_center_view(cx);
        refresh(cx);
    }

    /// `storeToolWindows`: they all hide, to be back as they were once neither mode is on.
    fn store_tool_windows(&mut self, in_distraction_free: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shown: Vec<_> = self.tool_windows.iter().filter(|tool| tool.visible).map(|tool| tool.id).collect();
        if shown.is_empty() {
            return;
        }
        // `shouldStoreOrRestoreToolWindowLayout`.
        if !in_distraction_free && !is_presentation_mode(cx) {
            self.layout_to_restore = Some(self.window_layout());
        }
        for id in shown {
            self.hide_tool_window(id, window, cx);
        }
        self.activate_editor(window, cx);
    }

    /// `restoreToolWindows`.
    fn restore_tool_windows(&mut self, in_distraction_free: bool, window: &mut Window, cx: &mut Context<Self>) {
        if in_distraction_free || is_presentation_mode(cx) {
            return;
        }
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

/// Shows a mode everywhere: the windows, and its entry in the main menu.
fn refresh(cx: &mut App) {
    cx.defer(|cx| {
        crate::main_menu::rebuild(cx);
        cx.refresh_windows();
    });
}
