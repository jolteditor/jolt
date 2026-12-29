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

/// A row at the top of the frame, above its content (`IdeRootPane.CustomHeaderRootLayout`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopRow {
    /// The main toolbar, in the window's header (`isToolbarInHeader`) or under that.
    Toolbar { in_header: bool },
    /// The header with the window's title in place of the toolbar.
    Title,
    /// The header with the main menu's names (`ShowMode.MENU`), and with the title too where there is no toolbar.
    Menu { title: bool },
    /// The main menu's names under the title bar of the system (`IdeRootPane.jMenuBar`).
    MenuBar,
}

impl TopRow {
    pub(crate) fn height(self, cx: &App) -> Pixels {
        match self {
            Self::Title | Self::Menu { title: true } => main_toolbar_theme::COMPACT_HEADER_HEIGHT,
            Self::Toolbar { .. } | Self::Menu { title: false } => main_toolbar_theme::height(cx.theme()),
            Self::MenuBar => jolt_ui::menu_bar::row_height(cx) + px(main_toolbar::MENU_LINE),
        }
    }
}

/// The rows `window` has at its top, from above (`ProjectFrameCustomHeaderHelper`).
pub(crate) fn top_rows(window: &Window, cx: &App) -> Vec<TopRow> {
    let compact = has_compact_header(cx);
    let separate = main_toolbar::menu_mode(cx) == jolt_settings::MainMenuMode::Separate;
    let has_own = jolt_ui::window_header::has_own(window, cx);
    let toolbar = (!compact).then_some(TopRow::Toolbar { in_header: false });
    if has_own && separate {
        return std::iter::once(TopRow::Menu { title: compact }).chain(toolbar).collect();
    }
    // In full screen the bar is folded, over the rows (`isFixedMenu`).
    if jolt_ui::window_header::is_menu_in_toolbar(window, cx) && (separate || compact) && !window.is_fullscreen() {
        return std::iter::once(TopRow::MenuBar).chain(toolbar).collect();
    }
    // `isCustomFrameHeaderVisible`: the narrow header goes in full screen.
    let title = (!window.is_fullscreen()).then_some(TopRow::Title);
    let in_header = has_own || !jolt_ui::window_header::has_main_menu(cx);
    if compact { title.into_iter().collect() } else { vec![TopRow::Toolbar { in_header }] }
}

/// The room the rows at the top take in `window`.
pub(super) fn shown_header_height(window: &Window, cx: &App) -> Pixels {
    top_rows(window, cx).into_iter().map(|row| row.height(cx)).sum()
}

/// `getPreferredWindowHeaderHeight`.
pub(crate) fn header_height(cx: &App) -> Pixels {
    if has_compact_header(cx) { TopRow::Title.height(cx) } else { TopRow::Toolbar { in_header: true }.height(cx) }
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
            ProjectProperties::set_own(&self.root, FULL_SCREEN_BEFORE, serde_json::json!(full_screen));
        }
        let wanted =
            enter || full_screen && ProjectProperties::get_own(&self.root, FULL_SCREEN_BEFORE).is_some_and(|before| before == true);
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
            crate::place_window_buttons(window, height);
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
