// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/HideToolWindowAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/HideSideWindowsAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/HideBottomToolWindowsAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/HideAllToolWindowsAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/JumpToLastWindowAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ResizeToolWindowAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToolWindowsGroup.java
// - platform/platform-impl/src/com/intellij/ide/actions/ActivateToolWindowAction.kt
// - platform/platform-impl/src/com/intellij/ide/actions/CloseActiveTabAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ToggleFullScreenAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/MinimizeCurrentWindowAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ZoomCurrentWindowAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/MacEmojiAndSymbolsInputAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/MaximizeToolWindowAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ActiveStack.java
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPane.kt (stretch, setMaximized)

//! The Window and View menus' actions on the tool windows and the frame.

use super::*;
use crate::main_menu::{ActiveToolWindow, HideAll, WindowState};
use jolt_ui::popup_menu::{MenuEntry, MenuItem};

/// Before the ids of the active tool window's options (`tool_options_entries`) in the main menu.
const TOOL_OPTION: &str = "ToolWindowOption:";

impl Workbench {
    /// `HideToolWindowAction.Manager.shouldBeHiddenByShortCut`: it shows docked in the frame.
    fn is_docked_open(&self, tool: &ToolWindowInfo) -> bool {
        tool.visible && !tool.floating && self.available(tool)
    }

    /// `ToolWindowManager.activeToolWindowId`: the tool window with the focus.
    fn active_tool_window(&self, window: &Window, cx: &App) -> Option<&'static str> {
        self.tool_windows.iter().find(|tool| tool.visible && self.is_active(tool.id, window, cx)).map(|tool| tool.id)
    }

    /// `lastActiveToolWindowId`: the available one that was active last.
    fn last_active_tool_window(&self, cx: &App) -> Option<&'static str> {
        let available = |id: &&&str| self.tool_windows.iter().any(|tool| tool.id == **id && self.has_window(tool, cx));
        self.active_stack.iter().rev().find(available).copied()
    }

    /// Keeps which tool window was active last and the weights of the docked areas shown, and tells
    /// the main menu what its window actions see.
    pub(super) fn update_window_state(&mut self, window: &Window, cx: &mut Context<Self>) {
        let active = self.active_tool_window(window, cx);
        if let Some(active) = active {
            // `ActiveStack.push`.
            self.active_stack.retain(|id| *id != active);
            self.active_stack.push(active);
        }
        // `ToolWindowManagerDecorators.movedOrResized`: a frame that is resized changes them too.
        let viewport = window.viewport_size();
        let (left, right, bottom) = self.fitted_sizes(window, cx);
        for (weight, size, total) in [
            (&mut self.left_weight, left, viewport.width),
            (&mut self.right_weight, right, viewport.width),
            (&mut self.bottom_weight, bottom, viewport.height),
        ] {
            if size > px(0.) {
                // `getAdjustedRatio`: half a pixel more, so that it gives the same size back.
                *weight = (size + px(0.5)) / total;
            }
        }
        if !window.is_window_active() {
            return;
        }
        let state = self.window_state(window, cx);
        // Rebuilding the menu bar from a render would change what is being rendered.
        cx.defer(move |cx| crate::main_menu::set_window(state, cx));
    }

    fn window_state(&self, window: &Window, cx: &App) -> WindowState {
        let tool = |id: Option<&str>| id.and_then(|id| self.tool_windows.iter().find(|tool| tool.id == id));
        let active = tool(self.active_tool_window(window, cx));
        let last = tool(self.last_active_tool_window(cx));
        let open = self.tool_windows.iter().any(|tool| self.is_docked_open(tool));
        // `HierarchyBrowserManager` registers its tool window with its first tab.
        let registered = |tool: &&ToolWindowInfo| self.available(tool) && (tool.id != layout::HIERARCHY || self.has_window(tool, cx));
        let mut windows: Vec<&ToolWindowInfo> = self.tool_windows.iter().filter(registered).collect();
        // `ToolWindowsGroup.getActionComparator`: by the ⌘ digit, then the id.
        windows.sort_by_cached_key(|tool| (tool_window_digit(&activate_action(tool.id), cx), tool.id.to_lowercase()));
        let tool_windows = windows
            .into_iter()
            .map(|tool| {
                MenuEntry::Item(MenuItem {
                    enabled: self.has_window(tool, cx),
                    unported: !layout::has_content(tool.id),
                    ..MenuItem::new(activate_action(tool.id), tool.title.clone())
                })
            })
            .collect();
        WindowState {
            hide_active: active.is_some() || last.is_some_and(|tool| self.is_docked_open(tool)),
            // `HideSideWindowsAction.update` leaves it enabled until a tool window was active.
            hide_side: active.is_some() || last.is_none_or(|tool| self.is_docked_open(tool)),
            hide_bottom: self.tool_windows.iter().any(|tool| tool.anchor == Anchor::Bottom && self.is_docked_open(tool)),
            hide_all: match (open, &self.layout_to_restore) {
                (true, _) => HideAll::Hide,
                (false, Some(_)) => HideAll::Restore,
                (false, None) => HideAll::Nothing,
            },
            jump_to_last: last.is_some(),
            full_screen: window.is_fullscreen(),
            active: active.map(|tool| self.active_state(tool, cx)),
            tool_windows,
            occurrences: self.has_occurrences(cx),
            files: self.file_state(window, cx),
            tabs: self.editors.read(cx).tabs_state(None, cx),
        }
    }

    /// Whether one of the open tool windows steps through occurrences (`OccurenceNavigatorActionBase.getNavigator`).
    fn has_occurrences(&self, cx: &App) -> bool {
        let is_open = |id: &str| self.tool_windows.iter().any(|tool| tool.id == id && tool.visible);
        is_open(layout::FIND) && self.usage_views.read(cx).contents().selected().is_some()
            || is_open(layout::HIERARCHY) && self.hierarchy_views.read(cx).contents().selected().is_some()
    }

    fn active_state(&self, tool: &ToolWindowInfo, cx: &App) -> ActiveToolWindow {
        let pinned = |contents: Option<bool>| contents.or(Some(false));
        let (contents, pinned) = match tool.id {
            layout::FIND => {
                let contents = self.usage_views.read(cx).contents();
                (contents.tabs.len(), pinned(contents.selected().map(|tab| tab.pinned)))
            }
            layout::HIERARCHY => {
                let contents = self.hierarchy_views.read(cx).contents();
                (contents.tabs.len(), pinned(contents.selected().map(|tab| tab.pinned)))
            }
            layout::PROBLEMS => (crate::problems_view::Tab::ALL.len(), None),
            layout::PROJECT => (crate::project_view::Pane::ALL.len(), None),
            _ => (1, None),
        };
        let options = |mut entries: Vec<MenuEntry>| {
            for entry in &mut entries {
                if let MenuEntry::Item(item) = entry {
                    item.id = format!("{TOOL_OPTION}{}", item.id).into();
                }
            }
            entries
        };
        ActiveToolWindow {
            maximized: self.is_maximized(tool.id),
            floating: tool.floating,
            bottom: tool.anchor == Anchor::Bottom,
            contents,
            views: tool.id == layout::PROJECT,
            pinned,
            view_modes: options(view_modes(tool)),
            places: options(places(tool)),
        }
    }

    /// Runs one of the actions above; false for one it doesn't know or that doesn't apply.
    pub(super) fn perform_window_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let active = self.active_tool_window(window, cx);
        let active_or_last = active.or_else(|| self.last_active_tool_window(cx));
        match id {
            "HideActiveWindow" => {
                let Some(id) = active_or_last else { return false };
                let open = self.tool_windows.iter().any(|tool| tool.id == id && self.is_docked_open(tool));
                if active.is_none() && !open {
                    return false;
                }
                self.hide_tool_window(id, window, cx);
            }
            "HideSideWindows" => {
                let Some(tool) = active_or_last.and_then(|id| self.tool_windows.iter().find(|tool| tool.id == id)) else { return false };
                if !self.is_docked_open(tool) {
                    return false;
                }
                let anchor = tool.anchor;
                self.hide_tool_windows(|tool| tool.anchor == anchor, window, cx);
            }
            "HideBottomWindows" => self.hide_tool_windows(|tool| tool.anchor == Anchor::Bottom, window, cx),
            "HideAllWindows" => {
                if self.tool_windows.iter().any(|tool| self.is_docked_open(tool)) {
                    let layout = self.window_layout();
                    self.hide_tool_windows(|_| true, window, cx);
                    self.layout_to_restore = Some(layout);
                    self.editors.focus_handle(cx).focus(window, cx);
                } else if let Some(layout) = self.layout_to_restore.take() {
                    self.set_window_layout(layout, window, cx);
                }
            }
            "JumpToLastWindow" => {
                let Some(id) = self.last_active_tool_window(cx) else { return false };
                self.show_tool_window(id, window, cx);
            }
            "MaximizeToolWindow" => {
                let Some(id) = active else { return false };
                self.toggle_maximized(id, window, cx);
            }
            "ResizeToolWindowLeft" | "ResizeToolWindowRight" | "ResizeToolWindowUp" | "ResizeToolWindowDown" => {
                let Some(tool) = active.and_then(|id| self.tool_windows.iter().find(|tool| tool.id == id)) else { return false };
                let vertical = matches!(id, "ResizeToolWindowUp" | "ResizeToolWindowDown");
                if tool.floating || vertical != (tool.anchor == Anchor::Bottom) {
                    return false;
                }
                let tool = tool.id;
                self.tool_option_chosen(tool, id, window, cx);
            }
            "CloseActiveTab" => {
                let Some(id) = active else { return false };
                // A tab that can close does; otherwise the tool window hides.
                let closed = match id {
                    layout::FIND => content_tabs::perform_on_selected(&self.usage_views, "close", cx),
                    layout::HIERARCHY => content_tabs::perform_on_selected(&self.hierarchy_views, "close", cx),
                    _ => false,
                };
                if !closed {
                    self.hide_tool_window(id, window, cx);
                }
            }
            "TW.CloseAllTabs" | "TW.CloseOtherTabs" | "PinToolwindowTab" => {
                let action = match id {
                    "TW.CloseAllTabs" => "close-all",
                    "TW.CloseOtherTabs" => "close-others",
                    _ => "pin",
                };
                return match active {
                    Some(layout::FIND) => content_tabs::perform_on_selected(&self.usage_views, action, cx),
                    Some(layout::HIERARCHY) => content_tabs::perform_on_selected(&self.hierarchy_views, action, cx),
                    _ => false,
                };
            }
            "ShowContent" if active == Some(layout::PROJECT) => {
                let Some(label) = self.island_bounds.borrow().get(PROJECT_VIEWS).copied() else { return false };
                self.project_panes(label, window, cx);
            }
            "DockToolWindow" => {
                let Some(id) = active else { return false };
                self.redock(id, window, cx);
            }
            id if id.starts_with(TOOL_OPTION) => {
                let Some(tool) = active else { return false };
                self.tool_option_chosen(tool, &id[TOOL_OPTION.len()..], window, cx);
            }
            // `frame.toggleFullScreen`, and the two actions of `MacWindowActionBase`.
            "ToggleFullScreen" => window.toggle_fullscreen(),
            "MinimizeCurrentWindow" if cfg!(target_os = "macos") => window.minimize_window(),
            "ZoomCurrentWindow" if cfg!(target_os = "macos") => window.zoom_window(),
            "EmojiAndSymbols" if cfg!(target_os = "macos") => window.show_character_palette(),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn hide_tool_windows(&mut self, which: impl Fn(&ToolWindowInfo) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<_> = self.tool_windows.iter().filter(|tool| self.is_docked_open(tool) && which(tool)).map(|tool| tool.id).collect();
        for id in ids {
            self.hide_tool_window(id, window, cx);
        }
    }

    /// `ToolWindowManagerImpl.setMaximized`: a docked tool window takes all the room there is, or its
    /// former size back; a floating one's window zooms.
    pub(super) fn toggle_maximized(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.tool_windows.iter().find(|tool| tool.id == id && tool.visible) else { return };
        if tool.floating {
            if let Some(float) = self.floating.get(id) {
                let _ = float.update(cx, |_, window, _| window.zoom_window());
            }
            return;
        }
        let anchor = tool.anchor;
        if let Some((_, size)) = self.maximized.take_if(|(maximized, _)| *maximized == id) {
            return self.set_docked_size(anchor, size, cx);
        }
        let (left, right, bottom) = self.fitted_sizes(window, cx);
        let size = match anchor {
            Anchor::Left => left,
            Anchor::Right => right,
            Anchor::Bottom => bottom,
        };
        let viewport = window.viewport_size();
        self.set_docked_size(anchor, viewport.width.max(viewport.height), cx);
        self.maximized = Some((id, size));
    }

    pub(super) fn is_maximized(&self, id: &str) -> bool {
        self.maximized.is_some_and(|(maximized, _)| maximized == id)
    }

    /// The modifier that shows the hidden tool window bars, pressed twice and held
    /// (`getActivateToolWindowVKsMask`): that of the Project tool window's shortcut if it is one, ⌘
    /// or, elsewhere, Alt.
    fn stripe_key(cx: &App) -> gpui::Modifiers {
        let default = if cfg!(target_os = "macos") { gpui::Modifiers::command() } else { gpui::Modifiers::alt() };
        jolt_ui::popup_menu::ActionKeystrokes::of("ActivateProjectToolWindow", cx)
            .into_iter()
            .map(|stroke| gpui::Modifiers { function: false, ..stroke.modifiers })
            .find(|modifiers| modifiers.modified())
            .filter(|modifiers| modifiers.number_of_modifiers() == 1)
            .unwrap_or(default)
    }

    /// `ToolWindowManagerImpl.dispatchKeyEvent` for a change of the modifiers.
    pub(super) fn stripe_keys_changed(&mut self, modifiers: gpui::Modifiers, mouse_down: bool, cx: &mut Context<Self>) {
        let key = Self::stripe_key(cx);
        let was = std::mem::replace(&mut self.modifiers, modifiers);
        let (now_down, was_down) = (key.is_subset_of(&modifiers), key.is_subset_of(&was));
        if now_down != was_down && !mouse_down && self.stripe_keys.changed(now_down, modifiers == key, std::time::Instant::now()) {
            cx.notify();
        }
    }
}

/// Where `island_bounds` holds the bounds of the Project tool window's view name.
pub(super) const PROJECT_VIEWS: &str = "project-views";

/// `ToolWindowViewModeAction.ViewMode`, with ActionsBundle's `action.*Mode.text`: Dock Pinned and
/// Float work; the others are unported.
pub(super) fn view_modes(tool: &ToolWindowInfo) -> Vec<MenuEntry> {
    [
        ("DockPinnedMode", "Dock Pinned", !tool.floating, true),
        ("DockUnpinnedMode", "Dock Unpinned", false, false),
        ("UndockMode", "Undock", false, false),
        ("FloatMode", "Float", tool.floating, true),
        ("WindowMode", "Window", false, false),
    ]
    .into_iter()
    .map(|(id, label, checked, ported)| {
        let icon = if checked { jolt_ui::popup_menu::MenuIcon::Checked } else { jolt_ui::popup_menu::MenuIcon::Unchecked };
        MenuEntry::Item(MenuItem { icon, enabled: ported, unported: !ported, ..MenuItem::new(id, label) })
    })
    .collect()
}

/// `ToolWindowMoveAction`: each place with its icon, the current one disabled.
pub(super) fn places(tool: &ToolWindowInfo) -> Vec<MenuEntry> {
    use jolt_ui::icons::actions;
    [
        ("Left Top", Anchor::Left, false, actions::MOVE_TO_LEFT_TOP),
        ("Left Bottom", Anchor::Left, true, actions::MOVE_TO_LEFT_BOTTOM),
        ("Bottom Left", Anchor::Bottom, false, actions::MOVE_TO_BOTTOM_LEFT),
        ("Bottom Right", Anchor::Bottom, true, actions::MOVE_TO_BOTTOM_RIGHT),
        ("Right Bottom", Anchor::Right, true, actions::MOVE_TO_RIGHT_BOTTOM),
        ("Right Top", Anchor::Right, false, actions::MOVE_TO_RIGHT_TOP),
    ]
    .into_iter()
    .map(|(label, side, split, path)| {
        let mut item = MenuItem::new(label, label);
        item.icon = jolt_ui::popup_menu::MenuIcon::Path(path.into());
        item.set_enabled(!(side == tool.anchor && split == tool.split));
        MenuEntry::Item(item)
    })
    .collect()
}

/// `ActivateToolWindowAction.Manager.getActionIdForToolWindow`: spaces left out.
pub(super) fn activate_action(id: &str) -> String {
    format!("Activate{}ToolWindow", id.replace(' ', ""))
}

/// `getMnemonicForToolWindow`: the digit that shows the tool window with ⌘ or Alt; those without one go last.
pub(super) fn tool_window_digit(action: &str, cx: &App) -> u32 {
    jolt_ui::popup_menu::ActionKeystrokes::of(action, cx)
        .into_iter()
        .filter(|stroke| [gpui::Modifiers::command(), gpui::Modifiers::alt()].contains(&stroke.modifiers))
        .find_map(|stroke| stroke.key.parse::<u32>().ok().filter(|digit| *digit < 10))
        .unwrap_or(u32::MAX)
}
