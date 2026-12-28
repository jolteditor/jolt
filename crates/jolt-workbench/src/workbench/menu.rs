// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/MainMenuButton.kt
// - platform/platform-impl/src/com/intellij/platform/ide/menu/JMenuBasedIdeMenuBarHelper.kt (WinAltKeyProcessor)
// - platform/platform-impl/src/com/intellij/platform/ide/menu/FloatingMenuBarFlavor.kt (updateFullScreenControls)

//! The main menu in the window's header, where the system has no menu bar: the keys that open it, and what its items do.

use jolt_ui::floating_menu_bar::{FloatingMenuBar, FloatingMenuBarEvent};
use jolt_ui::menu_bar::{self, MenuBar, MenuBarEvent};

use super::*;

/// The menu bar of a window whose content is a `T`.
pub(crate) fn new_menu_bar<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Entity<MenuBar> {
    let bar = cx.new(|_| MenuBar::new(std::rc::Rc::new(|cx| crate::main_menu::MainMenus::current(cx))));
    // As from macOS's menu bar, the action goes to what has the focus.
    cx.subscribe_in(&bar, window, |_, _, event, window, cx| {
        let MenuBarEvent::Chosen(id) = event;
        window.dispatch_action(Box::new(jolt_ui::PerformAction { id: id.clone() }), cx);
    })
    .detach();
    bar
}

/// Alt with the letter of a menu that nothing else has for a shortcut (`ShowSubMenuAction`).
pub(crate) fn open_by_letter(
    bar: &Entity<MenuBar>,
    floating: Option<&Entity<FloatingMenuBar>>,
    keystroke: &gpui::Keystroke,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(letter) = menu_bar::letter_with_alt(keystroke, cx) else { return false };
    // The menu's button has these keys before the bar.
    bar.update(cx, |menu, cx| menu.open_by_letter(letter, window, cx))
        || floating.is_some_and(|bar| bar.update(cx, |bar, cx| bar.open_by_letter(letter, window, cx)))
}

/// The bar that a window in full screen has (`FloatingMenuBarFlavor.updateFullScreenControls`).
pub(crate) fn update_floating_menu_bar<T: 'static>(shown: &mut Option<Entity<FloatingMenuBar>>, window: &mut Window, cx: &mut Context<T>) {
    let has_one = window.is_fullscreen() && jolt_ui::window_header::has_main_menu(cx);
    if has_one == shown.is_some() {
        return;
    }
    *shown = has_one.then(|| {
        let bar = cx.new(|cx| FloatingMenuBar::new(std::rc::Rc::new(|cx| crate::main_menu::MainMenus::current(cx)), cx));
        cx.subscribe_in(&bar, window, |_, _, event, window, cx| match event {
            FloatingMenuBarEvent::Chosen(id) => window.dispatch_action(Box::new(jolt_ui::PerformAction { id: id.clone() }), cx),
            FloatingMenuBarEvent::ExitFullScreen => window.toggle_fullscreen(),
        })
        .detach();
        bar
    });
}

/// `WinAltKeyProcessor`: Alt pressed alone selects the menu on Windows, but not where pressing it twice shows the hidden
/// tool window bars.
pub(crate) fn keys_changed(bar: &Entity<MenuBar>, floating: Option<&Entity<FloatingMenuBar>>, window: &mut Window, cx: &mut App) {
    let alone = menu_bar::alt_alone(cx);
    let bars_hidden = !frame_options::options(cx).tool_window_bars || jolt_ui::ide_scale::is_presentation_mode(cx);
    if alone && !bars_hidden {
        match floating {
            Some(bar) => bar.update(cx, |bar, cx| bar.toggle_first(window, cx)),
            None => bar.update(cx, |menu, cx| menu.toggle_first(window, cx)),
        }
    }
}
