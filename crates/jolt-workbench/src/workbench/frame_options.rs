// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/actions/ChangeMainMenuModeActionGroup.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ViewStatusBarAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ViewToolbarAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ViewToolWindowButtonsAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/widget/StatusBarWidgetsActionGroup.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/status/widget/StatusBarWidgetSettings.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPaneNewButtonManager.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsInactiveFrameGraphics2D.kt

//! The parts of the frame that View | Appearance shows and hides: the main toolbar, the tool window bars, the status
//! bar and its widgets, and the room the islands keep at the window's edges without them.

use jolt_settings::{AppearanceOptions, MainMenuMode};
use jolt_ui::ide_scale::is_presentation_mode;
use jolt_ui::menu_bar::CHANGE_MODE;
use jolt_ui::popup_menu::{ActionTexts, MenuEntry, MenuIcon, MenuItem};

use super::*;
use crate::project_sidebar::SidebarState;

/// `StatusBarActionManager.TOGGLE_ACTION_ID_PREFIX`.
const TOGGLE_WIDGET: &str = "StatusBarWidgets.Toggle.";
/// `StatusBarWidgetsActionGroup.GROUP_ID`.
pub(crate) const WIDGETS_GROUP: &str = "ViewStatusBarWidgetsGroup";

/// The group of the main menu's three modes.
pub(crate) const MENU_MODES: &str = "ChangeMainMenuModeActionGroup";

/// `UseProjectColorsCheckboxAction`.
pub(super) const PROJECT_GRADIENT: &str = "ColoredHeaderAction";

/// A configurable widget of the status bar (`StatusBarWidgetFactory`).
struct WidgetFactory {
    id: &'static str,
    /// The key of its name in UIBundle, or the name itself.
    name: &'static str,
    /// `isEnabledByDefault`, in the New UI.
    default: bool,
    /// It is about the text editor (`StatusBarEditorBasedWidgetFactory.canBeEnabledOn`).
    of_editor: bool,
    /// Jolt has the widget.
    ported: bool,
}

/// `ColumnSelectionModeWidgetFactory`, whose widget needs an editor in column mode.
pub(crate) const COLUMN_MODE: &str = "InsertOverwrite";

/// The factories in the order they register (`StatusBarWidgetsManager`). A dev build's Dev Build
/// Info isn't a release's, and JSON Schema's isn't there without schemas to choose.
const WIDGETS: [WidgetFactory; 11] = {
    const fn widget(id: &'static str, name: &'static str, default: bool, of_editor: bool, ported: bool) -> WidgetFactory {
        WidgetFactory { id, name, default, of_editor, ported }
    }
    [
        widget("VfsRefresh", "status.bar.vfs.refresh.widget.name", false, false, false),
        widget("Position", "status.bar.position.widget.name", true, true, true),
        widget("LanguageServiceStatusBarWidget", "Language Services", true, false, true),
        widget("LineSeparator", "status.bar.line.separator.widget.name", true, true, true),
        widget("Encoding", "status.bar.encoding.widget.name", true, true, true),
        widget("PowerSaveMode", "Power Save Mode", false, false, false),
        widget(COLUMN_MODE, "status.bar.selection.mode.widget.name", true, true, true),
        widget("CodeStyleStatusBarWidget", "status.bar.code.style.widget.name", true, true, true),
        widget("git", "Git Branch", false, false, false),
        widget("ReadOnlyAttribute", "status.bar.read.only.widget.name", true, true, true),
        widget("Memory", "status.bar.memory.usage.widget.name", false, false, false),
    ]
};

impl WidgetFactory {
    fn name(&self, cx: &App) -> SharedString {
        if !self.name.starts_with("status.bar.") {
            return self.name.into();
        }
        ActionTexts::message("messages.UIBundle", self.name, &[], cx).unwrap_or_default()
    }

    /// `StatusBarWidgetSettings.isEnabled`.
    fn is_enabled(&self, options: &AppearanceOptions) -> bool {
        options.status_bar_widgets.get(self.id).copied().unwrap_or(self.default)
    }

    /// `StatusBarWidgetSettings.setEnabled`: what the factory says anyway isn't kept.
    fn set_enabled(&self, on: bool, options: &mut AppearanceOptions) {
        if on == self.default {
            options.status_bar_widgets.remove(self.id);
        } else {
            options.status_bar_widgets.insert(self.id.to_owned(), on);
        }
    }
}

pub(super) fn options(cx: &App) -> AppearanceOptions {
    cx.try_global::<AppearanceOptions>().cloned().unwrap_or_default()
}

/// Whether the widget `id` of the status bar is turned on.
fn is_widget_on(id: &str, cx: &App) -> bool {
    WIDGETS.iter().find(|widget| widget.id == id).is_some_and(|widget| widget.is_enabled(&options(cx)))
}

/// The ids of the widgets that are turned on, in the order of their factories.
pub(crate) fn widgets_on(cx: &App) -> Vec<&'static str> {
    let options = options(cx);
    WIDGETS.iter().filter(|widget| widget.ported && widget.is_enabled(&options)).map(|widget| widget.id).collect()
}

/// `StatusBarWidgetSettings.getWidgetOrder`.
pub(crate) fn widget_order(cx: &App) -> status_bar::WidgetOrder {
    status_bar::WidgetOrder(options(cx).status_bar_widget_order)
}

/// `StatusBarWidgetSettings.setWidgetOrder`.
pub(crate) fn keep_widget_order(order: &status_bar::WidgetOrder, cx: &mut App) {
    let mut options = options(cx);
    options.status_bar_widget_order = order.0.clone();
    set_options(options, cx);
}

/// Whether an option of the frame's (`ToggleAction.isSelected`) is on; none for another action.
pub fn frame_option(id: &str, cx: &App) -> Option<bool> {
    match id {
        "ViewToolButtons" => Some(options(cx).tool_window_bars),
        stripes::SHOW_NAMES => Some(options(cx).tool_window_names),
        "ViewStatusBar" => Some(options(cx).status_bar),
        "ViewToolBar" => Some(options(cx).main_toolbar),
        PROJECT_GRADIENT => Some(options(cx).project_colors_in_toolbar),
        _ if let Some(state) = SidebarState::of_action(id) => Some(project_sidebar::state(cx) == Some(state)),
        _ if menu_mode(id).is_some() => menu_mode(id).map(|mode| options(cx).main_menu == mode),
        _ => match id.strip_prefix(TOGGLE_WIDGET) {
            Some(widget) => WIDGETS.iter().find(|factory| factory.id == widget && factory.ported).map(|_| is_widget_on(widget, cx)),
            None => nav_bar_option(id, cx),
        },
    }
}

/// Turns an option of the frame's on or off (`ToggleAction.setSelected`); false for another action.
pub fn choose_frame_option(id: &str, cx: &mut App) -> bool {
    if choose_nav_bar_option(id, cx) {
        return true;
    }
    if let Some(state) = SidebarState::of_action(id) {
        project_sidebar::set_state(Some(state), cx);
        return true;
    }
    let Some(on) = frame_option(id, cx) else { return false };
    let mut options = options(cx);
    match id {
        "ViewToolButtons" => options.tool_window_bars = !on,
        stripes::SHOW_NAMES => options.show_tool_window_names(!on),
        "ViewStatusBar" => options.status_bar = !on,
        "ViewToolBar" => options.main_toolbar = !on,
        PROJECT_GRADIENT => options.project_colors_in_toolbar = !on,
        // `ChangeMainMenuModeAction.setSelected`: the one in use can't be turned off.
        _ if let Some(mode) = menu_mode(id) => options.main_menu = mode,
        _ => {
            let widget = id.strip_prefix(TOGGLE_WIDGET).and_then(|id| WIDGETS.iter().find(|widget| widget.id == id));
            widget.expect("an option that has a state").set_enabled(!on, &mut options)
        }
    }
    set_options(options, cx);
    true
}

/// Whether `id` is a `ChangeMainMenuModeAction`.
pub(crate) fn is_menu_mode(id: &str) -> bool {
    menu_mode(id).is_some()
}

/// The mode that a `ChangeMainMenuModeAction` changes to.
fn menu_mode(id: &str) -> Option<MainMenuMode> {
    let name = id.strip_prefix(CHANGE_MODE)?;
    MainMenuMode::ALL.into_iter().find(|mode| mode.name() == name)
}

/// The main menu's modes, one of them in use (`ChangeMainMenuModeActionGroup.getChildren`); none where the system has a menu bar.
pub(crate) fn menu_modes(cx: &App) -> Option<Vec<MenuEntry>> {
    let current = options(cx).main_menu;
    let entry = |mode: MainMenuMode| {
        let icon = if mode == current { MenuIcon::Checked } else { MenuIcon::Unchecked };
        MenuEntry::Item(MenuItem { icon, ..MenuItem::new(format!("{CHANGE_MODE}{}", mode.name()), mode.text(cx)) })
    };
    jolt_ui::window_header::has_main_menu(cx).then(|| MainMenuMode::ALL.map(entry).to_vec())
}

pub(super) fn set_options(options: AppearanceOptions, cx: &mut App) {
    cx.set_global(options);
    jolt_settings::save(cx);
    crate::main_menu::rebuild(cx);
    cx.refresh_windows();
}

/// The toggles of the widgets (`StatusBarActionManager.getActionsFor`), each with its name. At the
/// status bar only those that can show for what is open (`canBeEnabledOnStatusBar`): `editor` is
/// whether a text editor is, and whether that one selects columns.
fn widget_toggles(editor: Option<Option<bool>>, cx: &App) -> Vec<MenuEntry> {
    let options = options(cx);
    WIDGETS
        .iter()
        .filter(|widget| match editor {
            None => true,
            Some(editor) if widget.id == COLUMN_MODE => editor == Some(true),
            Some(editor) => editor.is_some() || !widget.of_editor,
        })
        .map(|widget| {
            MenuEntry::Item(MenuItem {
                enabled: widget.ported,
                unported: !widget.ported,
                icon: if widget.is_enabled(&options) { MenuIcon::Checked } else { MenuIcon::Unchecked },
                ..MenuItem::new(format!("{TOGGLE_WIDGET}{}", widget.id), widget.name(cx))
            })
        })
        .collect()
}

/// `StatusTextModeAction`: the status bar's messages in the navigation bar's place.
fn status_text_mode() -> MenuEntry {
    MenuEntry::Item(MenuItem {
        enabled: false,
        unported: true,
        icon: MenuIcon::Unchecked,
        ..MenuItem::new("StatusTextModeAction", "Status Text")
    })
}

/// View | Appearance | Status Bar Widgets (`StatusBarWidgetsActionGroup` in the main menu).
pub(crate) fn widgets_menu(cx: &App) -> Vec<MenuEntry> {
    let mut entries = vec![status_text_mode(), MenuEntry::Separator];
    entries.extend(widget_toggles(None, cx));
    entries
}

/// A right click on the status bar (`StatusBarWidgetsActionGroup` at `STATUS_BAR_PLACE`): Status
/// Text, the navigation bar's place (`NavbarLocationGroup`, the New UI's), then a toggle for each
/// widget, checked while it shows, and Hide for the widget under the mouse
/// (`HideCurrentWidgetAction`).
pub(super) fn status_bar_menu(editor: Option<bool>, hovered: Option<&str>, cx: &App) -> Vec<MenuEntry> {
    let option = |id: &str, text: &str| {
        let icon = if nav_bar_option(id, cx).unwrap_or(false) { MenuIcon::Checked } else { MenuIcon::Unchecked };
        MenuEntry::Item(MenuItem { icon, ..MenuItem::new(id, text) })
    };
    let mut navigation_bar = MenuItem::new("NavbarLocationGroup", "Navigation Bar");
    navigation_bar.submenu = Some(vec![
        option("NavBarLocationTop", "Top"),
        option("NavBarLocationBottom", "In Status Bar"),
        option("NavBarLocationHide", "Don't Show"),
        MenuEntry::Separator,
        option("ShowMembersInNavigationBar", "Show Members"),
    ]);
    let mut entries = vec![status_text_mode(), MenuEntry::Item(navigation_bar), MenuEntry::Separator];
    entries.extend(widget_toggles(Some(editor), cx));
    if let Some(widget) = hovered.and_then(|id| WIDGETS.iter().find(|widget| widget.id == id)) {
        let text = ActionTexts::message("messages.UIBundle", "status.bar.hide.widget.action.name", &[&widget.name(cx)], cx);
        // It turns the widget off as its toggle, which is on while the widget shows.
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item(MenuItem::new(format!("{TOGGLE_WIDGET}{}", widget.id), text.unwrap_or_default())));
    }
    entries
}

/// `Islands.emptyGap`: the room the islands keep at a side of the window without a bar there
/// (`updateToolWindowPaneBorders`, `onStatusBarVisibilityChanged`), which distraction free mode has none of.
pub(super) fn empty_gap(cx: &App) -> Pixels {
    let theme = cx.theme();
    if theme.is_islands() && !jolt_editor::ViewMode::get(cx).distraction_free {
        px(theme.int("Islands.emptyGap", 4) as f32)
    } else {
        px(0.)
    }
}

/// `updateStatusBarVisibility`.
pub(super) fn shows_status_bar(cx: &App) -> bool {
    options(cx).status_bar && !is_presentation_mode(cx)
}

/// The height the status bar takes at the frame's bottom, or without it the gap there.
pub(crate) fn status_bar_height(cx: &App) -> Pixels {
    if shows_status_bar(cx) { px(crate::status_bar::height(cx)) } else { empty_gap(cx) }
}

impl Workbench {
    /// How opaque the frame's parts around the islands are, by whether the window is active.
    pub(super) fn frame_opacity(&self, window: &Window, cx: &App) -> f32 {
        islands::frame_opacity(cx.theme(), jolt_ui::popup_window::is_active(window, cx))
    }

    /// `ToolWindowPaneNewButtonManager.updateToolStripesVisibility`: a stripe shows while the tool
    /// window bars do, or lie over the frame for a drag or a held key, unless it has no buttons.
    pub(super) fn shows_stripe(&self, side: Anchor, cx: &App) -> bool {
        // `overlayStripesIfHidden` during a drag, `ToolWindowManagerImpl.processState` for the keys.
        let overlaid = self.stripe_drag.is_some() || self.stripe_keys.is_held();
        if (!options(cx).tool_window_bars || is_presentation_mode(cx)) && !overlaid {
            return false;
        }
        let left = side == Anchor::Left;
        self.has_more_button(side)
            || self.tool_windows.iter().any(|tw| stripes::is_on_left_bar(tw) == left && tw.on_stripe && self.available(tw))
            // The dropped button may go to an empty one.
            || self.stripe_drag.is_some()
    }

    /// The room at the frame's sides: the stripes', or without one the gap there. The list of projects is at the left of that.
    pub(super) fn side_widths(&self, cx: &App) -> (Pixels, Pixels) {
        let width = |side| {
            // The stripe's border toward the content is a pixel wide.
            if self.shows_stripe(side, cx) { self.bar_metrics(side == Anchor::Left, cx).width + px(1.) } else { empty_gap(cx) }
        };
        (crate::project_sidebar::width(cx) + width(Anchor::Left), width(Anchor::Right))
    }
}

/// `ToolWindowManagerImpl.processState`: a modifier pressed twice and held shows the hidden tool
/// window bars while it is down.
#[derive(Default)]
pub(super) struct StripeKeys {
    state: KeyState,
    /// When the key was let go after the first press.
    released: Option<std::time::Instant>,
}

/// `KeyState`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum KeyState {
    #[default]
    Waiting,
    Pressed,
    Released,
    Held,
}

impl StripeKeys {
    /// `actionSystem.keyGestureDblClickTime`: how soon the second press has to follow.
    const SECOND_PRESS: std::time::Duration = std::time::Duration::from_millis(300);

    pub fn is_held(&self) -> bool {
        self.state == KeyState::Held
    }

    /// The key that shows them went down or up, `alone` without other modifiers; whether the bars
    /// show or hide by it (`dispatchKeyEvent`).
    pub fn changed(&mut self, pressed: bool, alone: bool, now: std::time::Instant) -> bool {
        let held = self.is_held();
        if self.state == KeyState::Released && self.released.is_none_or(|released| now - released > Self::SECOND_PRESS) {
            self.state = KeyState::Waiting;
        }
        self.state = match (self.state, pressed) {
            (_, true) if !alone => KeyState::Waiting,
            (KeyState::Waiting, true) => KeyState::Pressed,
            (KeyState::Released, true) => KeyState::Held,
            (state, true) => state,
            (KeyState::Pressed, false) => {
                self.released = Some(now);
                KeyState::Released
            }
            (_, false) => KeyState::Waiting,
        };
        held != self.is_held()
    }

    /// Another key went down (`resetHoldState`); whether the bars hide by it.
    pub fn reset(&mut self) -> bool {
        std::mem::take(&mut self.state) == KeyState::Held
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn bars_show_while_the_key_is_held_after_a_double_press() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut keys = StripeKeys::default();
        assert!(!keys.changed(true, true, at(0)));
        assert!(!keys.changed(false, true, at(50)));
        assert!(keys.changed(true, true, at(150)));
        assert!(keys.is_held());
        assert!(keys.changed(false, true, at(900)));
        assert!(!keys.is_held());
    }

    #[test]
    fn a_late_second_press_or_another_modifier_does_nothing() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut keys = StripeKeys::default();
        keys.changed(true, true, at(0));
        keys.changed(false, true, at(50));
        assert!(!keys.changed(true, true, at(400)));
        assert!(!keys.is_held());
        keys.changed(false, true, at(450));
        assert!(!keys.changed(true, false, at(500)));
        assert!(!keys.is_held());
    }

    #[test]
    fn a_widget_set_to_its_default_is_not_kept() {
        let mut options = AppearanceOptions::default();
        let position = WIDGETS.iter().find(|widget| widget.id == "Position").unwrap();
        assert!(position.is_enabled(&options));
        position.set_enabled(false, &mut options);
        assert!(!position.is_enabled(&options));
        position.set_enabled(true, &mut options);
        assert!(options.status_bar_widgets.is_empty());
    }
}
