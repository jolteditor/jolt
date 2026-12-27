// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java
// - platform/platform-impl/src/com/intellij/ui/content/impl/ContentManagerImpl.java

//! A tool window's closeable tabs in its header, and their menu.

use jolt_ui::popup_menu::{MenuEntry, MenuItem};

use super::*;
use crate::contents::{Content, ContentManager};
use crate::tab_navigation::TabStep;

const IDE: &str = "messages.IdeBundle";
/// Before the tab's number and an action in the ids of its menu.
const PREFIX: &str = "content-tab:";

impl Workbench {
    /// The header's tabs of `tool`.
    pub(super) fn content_tabs<M: ContentManager>(
        &self,
        tool: &'static str,
        manager: &Entity<M>,
        active: bool,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let contents = manager.read(cx).contents();
        let (count, selected) = (contents.tabs.len(), contents.selected);
        let tab = |(index, tab): (usize, &Content<M::View>)| {
            let (click, close, hide, view) = (manager.downgrade(), manager.downgrade(), manager.downgrade(), tab.view.clone());
            let pinned = tab.pinned;
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.tool_options(tool, ToolMenu::Tab(index), event.position, window, cx)
                    }),
                )
                .child(
                    ContentTab::new((tool, index), tab.title.clone())
                        .selected(index == selected)
                        .active(active)
                        .multiple(count > 1)
                        .closeable(pinned, move |event, _, cx| {
                            // Alt closes the others, here too (`ContentTabLabel.handleMouseClick`).
                            let others = event.modifiers().alt;
                            close
                                .update(cx, |manager, cx| match pinned {
                                    _ if others => manager.close_others(index, cx),
                                    true => manager.toggle_pinned(index, cx),
                                    false => manager.close(index, cx),
                                })
                                .ok();
                        })
                        // A pinned one closes too. Its own click may have moved it.
                        .on_close_click(move |_, _, cx| {
                            let close = |manager: &mut M, cx: &mut Context<M>| {
                                if let Some(index) = manager.contents().position(&view) {
                                    manager.close(index, cx);
                                }
                            };
                            hide.update(cx, close).ok();
                        })
                        .on_click(move |event, window, cx| {
                            // `ContentTabLabel`: Alt closes the others.
                            let others = event.modifiers().alt;
                            click
                                .update(cx, |manager, cx| {
                                    manager.select(index, cx);
                                    if others {
                                        manager.close_others(index, cx);
                                    }
                                    if let Some(handle) = manager.focus_handle(cx) {
                                        handle.focus(window, cx);
                                    }
                                })
                                .ok();
                        }),
                )
                .into_any_element()
        };
        let tabs = contents.tabs.iter().enumerate().map(tab).collect();
        contents.strip.render(tabs, Some(selected), cx)
    }

    /// `TabListAction`, while tabs don't fit.
    pub(super) fn hidden_tabs_button<M: ContentManager>(
        &self,
        tool: &'static str,
        manager: &Entity<M>,
        cx: &Context<Self>,
    ) -> Option<ActionButton> {
        if manager.read(cx).contents().strip.hidden().is_empty() {
            return None;
        }
        let manager = manager.clone();
        let button = ActionButton::new(SharedString::from(format!("{tool}-tab-list")), general::CHEVRON_DOWN_LARGE)
            .action("TabList", Some(TOOLWINDOW_TITLE))
            .on_click(cx.listener(move |this, _, window, cx| this.show_hidden_tabs(&manager, window, cx)));
        Some(button)
    }

    /// `TabContentLayout.showMorePopup`: the tabs that don't fit, by their whole titles.
    fn show_hidden_tabs<M: ContentManager>(&mut self, manager: &Entity<M>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, PopupWindow};
        let contents = manager.read(cx).contents();
        let tabs = contents.strip.hidden().into_iter().filter_map(|index| Some((index, contents.tabs.get(index)?)));
        let entries = tabs.map(|(index, tab)| ListEntry::Item(ListItem::new(index.to_string(), tab.title.clone()))).collect();
        let origin = window.bounds().origin + contents.strip.popup_origin();
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_speed_search());
        let (manager, main) = (manager.downgrade(), window.window_handle());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            let Some(index) = id.and_then(|id| id.parse().ok()) else { return };
            main.update(cx, |_, window, cx| {
                manager
                    .update(cx, |manager, cx| {
                        manager.select(index, cx);
                        if let Some(handle) = manager.focus_handle(cx) {
                            handle.focus(window, cx);
                        }
                    })
                    .ok();
            })
            .ok();
        };
        self.toolbar_popup = Some(PopupWindow::open_popup(popup, origin, window, chosen, cx));
    }
}

/// A tab's own actions (`ContentManagerImpl`, `TabbedContentAction`, `PinToolwindowTabAction`).
pub(super) fn entries<M: ContentManager>(manager: &M, index: usize, cx: &App) -> Vec<MenuEntry> {
    let tabs = &manager.contents().tabs;
    let several = tabs.len() > 1;
    let pinned = tabs.get(index).is_some_and(|tab| tab.pinned);
    let item = |id: &str, text: SharedString, shortcut: Option<&str>, enabled: bool| {
        let mut item = MenuItem::new(format!("{PREFIX}{index}:{id}"), text);
        item.shortcut = shortcut.and_then(|id| ActionShortcuts::text(id, cx));
        item.set_enabled(enabled);
        MenuEntry::Item(item)
    };
    let message = |key: &str| ActionTexts::message(IDE, key, &[], cx).unwrap_or_default();
    let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
    let pin = message(if pinned { "action.unpin.tab" } else { "action.pin.tab" }).replace('_', "");
    vec![
        item("close", message("window.tabs.close.tab"), Some("CloseActiveTab"), true),
        item("close-all", text("TW.CloseAllTabs"), None, true),
        item("close-others", text("TW.CloseOtherTabs"), None, several),
        MenuEntry::Separator,
        item("pin", pin.into(), None, true),
        MenuEntry::Separator,
        item("next", message("action.text.select.next.tab"), Some("NextTab"), several),
        item("previous", message("action.text.select.previous.tab"), Some("PreviousTab"), several),
        MenuEntry::Separator,
    ]
}

/// Runs an action of the tabs' menu on the selected tab; false without one.
pub(super) fn perform_on_selected<M: ContentManager>(manager: &Entity<M>, action: &str, cx: &mut App) -> bool {
    let contents = manager.read(cx).contents();
    if contents.tabs.is_empty() {
        return false;
    }
    perform(manager, contents.selected, action, cx);
    true
}

/// Runs a choice of the tabs' menu if it was shown for `manager`'s tool window; false for another one.
pub(super) fn chosen<M: ContentManager>(manager: &Entity<M>, id: &str, shown: bool, cx: &mut App) -> bool {
    let Some((index, action)) = id.strip_prefix(PREFIX).filter(|_| shown).and_then(|rest| rest.split_once(':')) else { return false };
    let Ok(index) = index.parse::<usize>() else { return false };
    perform(manager, index, action, cx);
    true
}

fn perform<M: ContentManager>(manager: &Entity<M>, index: usize, action: &str, cx: &mut App) {
    manager.update(cx, |manager, cx| match action {
        "close" => manager.close(index, cx),
        "close-all" => manager.close_all(cx),
        "close-others" => manager.close_others(index, cx),
        "pin" => manager.toggle_pinned(index, cx),
        "next" => manager.step(TabStep::Next, cx),
        _ => manager.step(TabStep::Previous, cx),
    });
}
