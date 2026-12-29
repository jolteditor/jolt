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
// - platform/lang-impl/src/com/intellij/ide/PsiCopyPasteManager.java (EscapeHandler)
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt (ACTIVATE_EDITOR_ON_ESCAPE_HANDLER)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/MaximizeToolWindowAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ActiveStack.java
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPane.kt (stretch, setMaximized)
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowHeader.kt (the mouse listeners)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ToolWindowContentUi.java (processHide, hideWindow)

//! The Window and View menus' actions on the tool windows and the frame, and the clicks on the tool windows' headers.

use super::*;
use crate::main_menu::{ActiveToolWindow, HideAll, TabsState, WindowState};
use crate::tab_navigation::TabStep;
use jolt_ui::popup_menu::{MenuEntry, MenuItem};

/// Where a tool window's header was clicked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeaderPart {
    /// Its title and tabs (`ToolWindowContentUi.getTabComponent`).
    Tabs,
    /// The empty rest of it (`WestPanel`).
    Rest,
}

/// Whether a close click hides all tool windows on the side, not only the clicked one. The header itself hears of a click on its empty
/// part too, and takes that for the whole side unless Alt is held. Java tells it so for the middle button: `BUTTON2_MASK` is `ALT_MASK`.
fn hides_side(part: HeaderPart, button: MouseButton, modifiers: gpui::Modifiers) -> bool {
    modifiers.control || part == HeaderPart::Rest && button == MouseButton::Left && !modifiers.alt
}

/// Before the ids of the active tool window's options (`tool_options_entries`) in the main menu.
pub(super) const TOOL_OPTION: &str = "ToolWindowOption:";

impl Workbench {
    /// `ToolWindowManagerImpl.activateEditorComponent`: the focus goes to the open editor.
    pub(crate) fn activate_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.focus_active(window, cx));
    }

    /// A key that nothing has taken; whether it does something here. Escape in the Project view lets go of what is cut
    /// (`PsiCopyPasteManager.EscapeHandler`), and outside the editors it goes back to them.
    pub(super) fn key_left_over(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let is_escape = stroke.key == "escape" && !stroke.modifiers.modified();
        if is_escape && self.project_view.focus_handle(cx).contains_focused(window, cx) && self.forget_cut(cx) {
            return true;
        }
        let in_editors = self.editors.focus_handle(cx).contains_focused(window, cx);
        if in_editors || !jolt_ui::popup_menu::ActionKeystrokes::matches("FocusEditor", stroke, cx) {
            return false;
        }
        self.activate_editor(window, cx);
        true
    }

    /// `HideToolWindowAction.Manager.shouldBeHiddenByShortCut`: it shows docked in the frame.
    fn is_docked_open(&self, tool: &ToolWindowInfo) -> bool {
        tool.visible && !tool.floating && self.available(tool)
    }

    /// `ToolWindowManager.activeToolWindowId`: the tool window with the focus.
    pub(super) fn active_tool_window(&self, window: &Window, cx: &App) -> Option<&'static str> {
        self.tool_windows.iter().find(|tool| tool.visible && self.is_active(tool.id, window, cx)).map(|tool| tool.id)
    }

    /// `lastActiveToolWindowId`: the available one that was active last.
    fn last_active_tool_window(&self, cx: &App) -> Option<&'static str> {
        let available = |id: &&&str| self.tool_windows.iter().any(|tool| tool.id == **id && self.has_window(tool, cx));
        self.active_stack.iter().rev().find(available).copied()
    }

    /// Keeps which tool window was active last, and tells the main menu what its window actions see.
    pub(super) fn update_window_state(&mut self, window: &Window, cx: &mut Context<Self>) {
        let active = self.active_tool_window(window, cx);
        self.focused_tool = active;
        if let Some(active) = active {
            // `ActiveStack.push`.
            self.active_stack.retain(|id| *id != active);
            self.active_stack.push(active);
        }
        if !window.is_window_active() {
            return;
        }
        let (state, undo) = (self.window_state(window, cx), self.commands_to_undo(window, cx));
        // Rebuilding the menu bar from a render would change what is being rendered.
        cx.defer(move |cx| {
            crate::main_menu::set_window(state, cx);
            crate::main_menu::set_undo(undo, cx);
        });
    }

    /// The names of the changes to files that Undo and Redo come to next, where the focus is.
    pub(super) fn commands_to_undo(&self, window: &Window, cx: &App) -> [Option<String>; 2] {
        let in_editor = self.editors.focus_handle(cx).contains_focused(window, cx);
        // Text fields don't name what they undo (`SwingUndoManagerWrapper`).
        if in_editor && self.editors.read(cx).edit_menu_state(window, cx).is_some_and(|editor| editor.in_search_field) {
            return [None, None];
        }
        [false, true].map(|redo| self.editors.read(cx).command_to_undo(redo, in_editor, cx))
    }

    fn window_state(&self, window: &Window, cx: &App) -> WindowState {
        let tool = |id: Option<&str>| id.and_then(|id| self.tool_windows.iter().find(|tool| tool.id == id));
        let active = tool(self.active_tool_window(window, cx));
        let last = tool(self.last_active_tool_window(cx));
        let open = self.tool_windows.iter().any(|tool| self.is_docked_open(tool));
        let registered = |tool: &&ToolWindowInfo| {
            if layout::is_registered_with_tab(tool.id) { self.has_window(tool, cx) } else { self.available(tool) }
        };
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
            tabs: {
                let editors = self.editors.read(cx);
                let state = if active.is_some() { editors.tabs_state_outside(cx) } else { editors.tabs_state(None, cx) };
                TabsState { has_closed: editors.can_reopen(window, cx), ..state }
            },
        }
    }

    pub(crate) fn debug_tool_window(
        &mut self,
        id: &str,
        hides: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        if !id.is_empty() {
            let id = self.tool_windows.iter().find(|tool| tool.id == id).map(|tool| tool.id).ok_or("no such tool window")?;
            if hides { self.hide_tool_window(id, window, cx) } else { self.show_tool_window(id, window, cx) }
        }
        let shown = self.tool_windows.iter().filter(|tool| tool.visible || self.floating.contains_key(tool.id));
        Ok(shown.map(|tool| tool.id).collect::<Vec<_>>().join(", "))
    }

    /// `TabNavigationActionBase.doNavigate`, in the tool window `id`.
    pub(super) fn step_tool_window_tab(&mut self, id: &str, step: TabStep, window: &mut Window, cx: &mut Context<Self>) {
        use crate::project_view::Pane;
        match id {
            layout::PROJECT => {
                let pane = self.project_view.read(cx).pane();
                let selected = Pane::ALL.iter().position(|other| *other == pane).unwrap_or_default();
                if let Some(target) = step.target(selected, Pane::ALL.len()) {
                    self.show_pane(Pane::ALL[target], window, cx);
                }
            }
            _ => self.step_header_tab(id, step, window, cx),
        }
    }

    /// Whether one of the open tool windows steps through occurrences (`OccurenceNavigatorActionBase.getNavigator`).
    fn has_occurrences(&self, cx: &App) -> bool {
        let is_open = |id: &str| self.tool_windows.iter().any(|tool| tool.id == id && tool.visible);
        is_open(layout::FIND) && self.usage_views.read(cx).contents().selected().is_some()
            || is_open(layout::HIERARCHY) && self.hierarchy_views.read(cx).contents().selected().is_some()
    }

    fn active_state(&self, tool: &ToolWindowInfo, cx: &App) -> ActiveToolWindow {
        let (tabs, selected) = self.header_tabs(tool.id, cx);
        let contents = if tool.id == layout::PROJECT { crate::project_view::Pane::ALL.len() } else { tabs.len().max(1) };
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
            pinned: tabs.get(selected).and_then(|tab| tab.pinned),
            has_closeable: tabs.iter().any(|tab| tab.is_closeable),
            has_closeable_others: tabs.iter().enumerate().any(|(index, tab)| index != selected && tab.is_closeable),
            view_modes: options(view_modes(tool)),
            places: options(places(tool, cx)),
        }
    }

    /// Whether `HideAllWindows` would bring the tool windows back; none if it would do nothing.
    pub(super) fn tool_windows_are_hidden(&self) -> Option<bool> {
        let hides = self.tool_windows.iter().any(|tool| self.is_docked_open(tool));
        if hides { Some(false) } else { self.layout_to_restore.as_ref().map(|_| true) }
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
            "$Undo" | "$Redo" => {
                return self.editors.update(cx, |editors, cx| editors.undo_last_command(id == "$Redo", window, cx));
            }
            "HideBottomWindows" => self.hide_tool_windows(|tool| tool.anchor == Anchor::Bottom, window, cx),
            "HideAllWindows" => {
                if self.tool_windows.iter().any(|tool| self.is_docked_open(tool)) {
                    let layout = self.window_layout();
                    self.hide_tool_windows(|_| true, window, cx);
                    self.layout_to_restore = Some(layout);
                    self.activate_editor(window, cx);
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
                let closed = self.perform_on_selected_tab(id, "close", window, cx);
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
                return active.is_some_and(|tool| self.perform_on_selected_tab(tool, action, window, cx));
            }
            "ShowContent" if active == Some(layout::PROJECT) => {
                let Some(label) = self.island_bounds.borrow().get(PROJECT_VIEWS).copied() else { return false };
                self.project_panes(label, window, cx);
            }
            "ShowContent" => return active.is_some_and(|tool| self.perform_on_selected_tab(tool, "list", window, cx)),
            "DockToolWindow" => {
                let Some(id) = active else { return false };
                self.redock(id, window, cx);
            }
            id if id.starts_with(TOOL_OPTION) => {
                let Some(tool) = active else { return false };
                self.tool_option_chosen(tool, &id[TOOL_OPTION.len()..], window, cx);
            }
            _ if self.perform_layout_action(id, window, cx) || self.perform_quick_switch(id, window, cx) => {}
            _ if super::customizing::customize(id, window, cx) => {}
            "ToggleCompactMode" => super::quick_switch::toggle_compact_mode(cx),
            crate::presentation_assistant::TOGGLE => crate::presentation_assistant::toggle(cx),
            "EnableCommandCompletion" => {
                let settings = jolt_editor::CompletionSettings::get(cx);
                cx.set_global(jolt_editor::CompletionSettings { commands: !settings.commands, ..settings });
            }
            "ToggleDistractionFreeMode" => self.toggle_distraction_free_mode(window, cx),
            "TogglePresentationMode" => self.toggle_presentation_mode(window, cx),
            "ToggleZenMode" => self.toggle_zen_mode(window, cx),
            "EditorCenterView" => self.toggle_center_view(cx),
            // `frame.toggleFullScreen`, and the two actions of `MacWindowActionBase`.
            "ToggleFullScreen" => window.toggle_fullscreen(),
            "MinimizeCurrentWindow" if cfg!(target_os = "macos") => window.minimize_window(),
            "ZoomCurrentWindow" if cfg!(target_os = "macos") => window.zoom_window(),
            #[cfg(target_os = "macos")]
            "EmojiAndSymbols" => window.show_character_palette(),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// A middle or Shift-click on the header of `id` (`ToolWindowContentUi.hideWindow`, `ToolWindowHeader`'s own listener).
    pub(super) fn header_close_click(
        &mut self,
        id: &'static str,
        part: HeaderPart,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let docked = self.tool_windows.iter().find(|tool| tool.id == id && self.is_docked_open(tool)).map(|tool| tool.anchor);
        match docked {
            Some(anchor) if hides_side(part, event.button, event.modifiers) => {
                self.hide_tool_windows(|tool| tool.anchor == anchor, window, cx);
            }
            _ => self.hide_tool_window(id, window, cx),
        }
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
        let size = self.area_size(anchor, window, cx);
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

/// `ToolWindowMoveAction.Anchor` in the menu's order: each place a tool window can have, with the id of its item.
pub(super) const PLACES: [(&str, Anchor, bool); 6] = [
    ("LeftTop", Anchor::Left, false),
    ("LeftBottom", Anchor::Left, true),
    ("BottomLeft", Anchor::Bottom, false),
    ("BottomRight", Anchor::Bottom, true),
    ("RightBottom", Anchor::Right, true),
    ("RightTop", Anchor::Right, false),
];

/// `getToolWindowMoveActionText`: a place's name, another where a side's tool windows go beside each other.
pub(super) fn place_name(anchor: Anchor, split: bool, side_by_side: bool, cx: &App) -> String {
    let part = |name: &str| crate::main_menu::message("messages.UIBundle", &format!("tool.window.move.to.{name}.action.name"), &[], cx);
    let (first, second) = match (anchor, split) {
        (Anchor::Left, false) if side_by_side => return part("left"),
        (Anchor::Right, true) if side_by_side => return part("right"),
        (Anchor::Left, true) if side_by_side => ("left", "side.by.side"),
        (Anchor::Right, false) if side_by_side => ("right", "side.by.side"),
        (Anchor::Left, false) => ("left", "top"),
        (Anchor::Left, true) => ("left", "bottom"),
        (Anchor::Bottom, false) => ("bottom", "left"),
        (Anchor::Bottom, true) => ("bottom", "right"),
        (Anchor::Right, true) => ("right", "bottom"),
        (Anchor::Right, false) => ("right", "top"),
    };
    format!("{} {}", part(first), part(second))
}

/// `ToolWindowMoveAction`: each place with its icon, the current one disabled.
pub(super) fn places(tool: &ToolWindowInfo, cx: &App) -> Vec<MenuEntry> {
    use jolt_ui::icons::actions;
    let how = docked_areas::Arrangement::get(cx);
    PLACES
        .into_iter()
        .map(|(id, anchor, split)| {
            let side_by_side = how.is_side_by_side(anchor);
            // `getToolWindowMoveActionIcon`.
            let path = match (anchor, split) {
                (Anchor::Left, false) if side_by_side => actions::MOVE_TO_LEFT,
                (Anchor::Left, true) if side_by_side => actions::MOVE_TO_LEFT_SIDE_BY_SIDE,
                (Anchor::Right, false) if side_by_side => actions::MOVE_TO_RIGHT_SIDE_BY_SIDE,
                (Anchor::Right, true) if side_by_side => actions::MOVE_TO_RIGHT,
                (Anchor::Left, false) => actions::MOVE_TO_LEFT_TOP,
                (Anchor::Left, true) => actions::MOVE_TO_LEFT_BOTTOM,
                (Anchor::Bottom, false) => actions::MOVE_TO_BOTTOM_LEFT,
                (Anchor::Bottom, true) => actions::MOVE_TO_BOTTOM_RIGHT,
                (Anchor::Right, true) => actions::MOVE_TO_RIGHT_BOTTOM,
                (Anchor::Right, false) => actions::MOVE_TO_RIGHT_TOP,
            };
            let mut item = MenuItem::new(id, place_name(anchor, split, side_by_side, cx));
            item.icon = jolt_ui::popup_menu::MenuIcon::Path(path.into());
            item.set_enabled((anchor, split) != (tool.anchor, tool.split));
            MenuEntry::Item(item)
        })
        .collect()
}

impl Workbench {
    /// The Presentation Assistant shows an action that is about to be performed.
    pub(super) fn announce(&mut self, id: &str, cx: &mut Context<Self>) {
        if !crate::presentation_assistant::is_on(cx) {
            return;
        }
        // One that isn't enabled leaves its shortcut to another, which is announced then.
        let editor = self.editors.read(cx).active_editor();
        if editor.and_then(|(_, editor)| editor.read(cx).markdown_action(id)).is_some_and(|(enabled, _)| !enabled) {
            return;
        }
        let tool = self.tool_windows.iter().find(|tool| activate_action(tool.id) == id);
        if tool.is_none_or(|tool| self.available(tool)) {
            crate::presentation_assistant::before_action(id, tool.map(|tool| tool.title.clone()), cx);
        }
    }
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

#[cfg(test)]
mod tests {
    use gpui::Modifiers;

    use super::*;

    /// As the reference does with two tool windows at the bottom.
    #[test]
    fn close_clicks_on_a_header() {
        let (none, shift) = (Modifiers::none(), Modifiers::shift());
        let with = |modifiers: Modifiers, control: bool, alt: bool| Modifiers { control, alt, ..modifiers };
        let sides = |part| {
            let clicks = [
                (MouseButton::Middle, none),
                (MouseButton::Left, shift),
                (MouseButton::Middle, with(none, true, false)),
                (MouseButton::Left, with(shift, true, false)),
                (MouseButton::Middle, with(none, false, true)),
                (MouseButton::Left, with(shift, false, true)),
            ];
            clicks.map(|(button, modifiers)| hides_side(part, button, modifiers))
        };
        assert_eq!(sides(HeaderPart::Tabs), [false, false, true, true, false, false]);
        assert_eq!(sides(HeaderPart::Rest), [false, true, true, true, false, false]);
    }
}
