// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/SelectContentStep.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ToolWindowContentUi.java
// - platform/platform-impl/src/com/intellij/ui/content/impl/ContentManagerImpl.java

//! The tabs in a tool window's header, their menu and the lists of them.

use std::time::Duration;

use jolt_ui::content_tab_strip::ContentTabStrip;
use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, PopupChain};
use jolt_ui::popup_menu::{MenuEntry, MenuItem};

use super::*;
use crate::contents::{Content, ContentManager};
use crate::tab_navigation::TabStep;

const IDE: &str = "messages.IdeBundle";
/// Before the tab's number and an action in the ids of its menu.
const PREFIX: &str = "content-tab:";
/// How long the list of all tabs waits before it opens the selected group's (`toggleContentPopup`'s alarm).
const GROUP_DELAY: Duration = Duration::from_millis(50);

/// A tab of a tool window's header, as its menu and the lists of tabs need it.
pub(super) struct HeaderTab {
    pub title: SharedString,
    /// The number after the title, for a tab that has one.
    pub count: Option<usize>,
    pub is_closeable: bool,
    /// Whether it is pinned, where it can be (`Content.isPinnable`).
    pub pinned: Option<bool>,
    /// The name of the group it stands for, with several tabs in it (`TabbedContent.hasMultipleTabs`).
    pub group: Option<SharedString>,
    /// The name of the group that it can be merged into (`Content.TAB_GROUP_ID_KEY`).
    pub merges_into: Option<SharedString>,
}

impl HeaderTab {
    /// A tab that always stays.
    pub fn new(title: SharedString) -> Self {
        Self { title, count: None, is_closeable: false, pinned: None, group: None, merges_into: None }
    }
}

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
        let simplified = count == 1 && manager.read(cx).simplifies_only_tab();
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
                        .simplified(simplified)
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
        let id = contents.selected().map(|tab| (selected, tab.view.entity_id().as_u64()));
        contents.strip.render(tabs, id, cx)
    }

    /// The tabs of a tool window's header, and the number of the selected one.
    pub(super) fn header_tabs(&self, tool: &str, cx: &App) -> (Vec<HeaderTab>, usize) {
        fn of<M: ContentManager>(manager: &Entity<M>, cx: &App) -> (Vec<HeaderTab>, usize) {
            let contents = manager.read(cx).contents();
            let has_pins = manager.read(cx).has_pins();
            let tab = |tab: &Content<M::View>| {
                let pinned = has_pins.then_some(tab.pinned);
                HeaderTab { is_closeable: true, pinned, ..HeaderTab::new(tab.title.clone()) }
            };
            (contents.tabs.iter().map(tab).collect(), contents.selected)
        }
        match tool {
            layout::FIND => of(&self.usage_views, cx),
            layout::HIERARCHY => of(&self.hierarchy_views, cx),
            layout::TERMINAL => of(&self.terminals, cx),
            layout::CHANGES => of(&self.changes_window, cx),
            layout::REPOSITORIES => of(&self.repository_browsers, cx),
            layout::PROBLEMS => self.problems_header_tabs(cx),
            VCS_TOOL_WINDOW => self.vcs_header_tabs(cx),
            _ => (Vec::new(), 0),
        }
    }

    /// Where the header of a tool window shows its tabs.
    fn tab_strip<'a>(&'a self, tool: &str, cx: &'a App) -> Option<&'a ContentTabStrip> {
        match tool {
            layout::FIND => Some(&self.usage_views.read(cx).contents().strip),
            layout::HIERARCHY => Some(&self.hierarchy_views.read(cx).contents().strip),
            layout::TERMINAL => Some(&self.terminals.read(cx).contents().strip),
            layout::CHANGES => Some(&self.changes_window.read(cx).contents().strip),
            layout::REPOSITORIES => Some(&self.repository_browsers.read(cx).contents().strip),
            layout::PROBLEMS => Some(&self.problems_tab_strip),
            VCS_TOOL_WINDOW => Some(&self.vcs_tabs.strip),
            _ => None,
        }
    }

    /// `ContentManager.setSelectedContentCB`: selects a tab and gives it the focus.
    pub(super) fn select_header_tab(&mut self, tool: &str, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match tool {
            layout::FIND => self.usage_views.update(cx, |views, cx| views.select(index, cx)),
            layout::HIERARCHY => self.hierarchy_views.update(cx, |views, cx| views.select(index, cx)),
            layout::TERMINAL => self.terminals.update(cx, |views, cx| views.select(index, cx)),
            layout::CHANGES => self.changes_window.update(cx, |views, cx| views.select(index, cx)),
            layout::REPOSITORIES => self.repository_browsers.update(cx, |views, cx| views.select(index, cx)),
            layout::PROBLEMS => self.select_problems_tab(index, cx),
            VCS_TOOL_WINDOW => self.select_vcs_tab_at(index, cx),
            _ => return,
        }
        if let Some(handle) = self.focus_handle_of(tool, cx) {
            handle.focus(window, cx);
        }
        cx.notify();
    }

    /// Selects the next or the previous tab (`selectNextContent`, `selectPreviousContent`).
    pub(super) fn step_header_tab(&mut self, tool: &str, step: TabStep, window: &mut Window, cx: &mut Context<Self>) {
        let (tabs, selected) = self.header_tabs(tool, cx);
        if let Some(target) = step.target(selected, tabs.len()) {
            self.select_header_tab(tool, target, window, cx);
        }
    }

    /// A tab's own actions (`ToolWindowContentUi.initContentActionGroup`).
    pub(super) fn tab_entries(&self, tool: &str, index: usize, cx: &App) -> Vec<MenuEntry> {
        let (tabs, _) = self.header_tabs(tool, cx);
        let Some(tab) = tabs.get(index) else { return Vec::new() };
        let several = tabs.len() > 1;
        let others = tabs.iter().enumerate().any(|(other, tab)| other != index && tab.is_closeable);
        let item = |action: &str, text: SharedString, shortcut: Option<&str>, enabled: bool| {
            let mut item = MenuItem::new(format!("{PREFIX}{index}:{action}"), text);
            item.shortcut = shortcut.and_then(|id| ActionShortcuts::text(id, cx));
            item.set_enabled(enabled);
            MenuEntry::Item(item)
        };
        let message = |key: &str, args: &[&str]| ActionTexts::message(IDE, key, args, cx).unwrap_or_default();
        let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
        let not_ported = |action: &str, text: SharedString, shortcut: Option<&str>| {
            let mut item = MenuItem::new(format!("{PREFIX}{index}:{action}"), text);
            item.shortcut = shortcut.and_then(|id| ActionShortcuts::text(id, cx));
            item.unported = true;
            MenuEntry::Item(MenuItem { enabled: false, ..item })
        };
        let mut entries = Vec::new();
        // `ToolWindowTabContextMenu`.
        if tool == layout::TERMINAL {
            entries.push(item("rename", text("Terminal.RenameSession"), None, true));
            const TO_EDITOR: &str = "MoveToolWindowTabToEditorAction";
            entries.push(not_ported("to-editor", text(TO_EDITOR), Some(TO_EDITOR)));
            entries.push(MenuEntry::Separator);
        }
        if tab.is_closeable {
            entries.push(item("close", message("window.tabs.close.tab", &[]), Some("CloseActiveTab"), true));
        }
        entries.push(item("close-all", text("TW.CloseAllTabs"), None, tabs.iter().any(|tab| tab.is_closeable)));
        entries.push(item("close-others", text("TW.CloseOtherTabs"), None, others));
        entries.push(MenuEntry::Separator);
        if tool == layout::TERMINAL {
            // `TW.SplitAndMoveRight` and `TW.SplitAndMoveDown` need another tab.
            for (id, needs_several) in
                [("TW.SplitRight", false), ("TW.SplitAndMoveRight", true), ("TW.SplitDown", false), ("TW.SplitAndMoveDown", true)]
            {
                if several || !needs_several {
                    entries.push(not_ported(id, text(id), None));
                }
            }
            entries.push(MenuEntry::Separator);
        }
        if let Some(pinned) = tab.pinned {
            let pin = message(if pinned { "action.unpin.tab" } else { "action.pin.tab" }, &[]).replace('_', "");
            entries.extend([item("pin", pin.into(), None, true), MenuEntry::Separator]);
        }
        entries.push(item("next", message("action.text.select.next.tab", &[]), Some("NextTab"), several));
        entries.push(item("previous", message("action.text.select.previous.tab", &[]), Some("PreviousTab"), several));
        // `ShowContentAction`.
        if several {
            entries.push(item("list", text("ShowContent"), Some("ShowContent"), true));
        }
        if let Some(group) = tab.group.as_ref() {
            let text = message("action.text.split.group", &[group]);
            entries.push(item("split", text, None, true));
        }
        if let Some(group) = tab.merges_into.as_ref() {
            entries.push(item("merge", message("action.text.merge.tabs.to.group", &[group]), None, true));
        }
        entries.push(MenuEntry::Separator);
        entries
    }

    /// `TabbedContentAction.CloseAllAction`, which a tool window's own menu has where it has tabs to close; a tab's only if there
    /// are others.
    pub(super) fn close_all_entry(&self, tool: &str, of_tab: bool, cx: &App) -> Option<MenuEntry> {
        let (tabs, _) = self.header_tabs(tool, cx);
        let shows = tabs.iter().any(|tab| tab.is_closeable) && (tabs.len() > 1 || !of_tab);
        // UIBundle's `tabbed.pane.close.all.action.name`.
        let mut item = MenuItem::new(format!("{PREFIX}0:close-all"), "Close All");
        item.shortcut = ActionShortcuts::text("CloseAllEditors", cx);
        shows.then_some(MenuEntry::Item(item))
    }

    /// Runs a choice of a tab's menu of `tool`; false for another menu's.
    pub(super) fn tab_option_chosen(&mut self, tool: &'static str, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((index, action)) = id.strip_prefix(PREFIX).and_then(|rest| rest.split_once(':')) else { return false };
        index.parse().is_ok_and(|index| self.perform_on_header_tab(tool, index, action, window, cx))
    }

    /// Runs an action of the tabs' menu on the selected tab; false if there is none that it applies to.
    pub(super) fn perform_on_selected_tab(
        &mut self,
        tool: &'static str,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (_, selected) = self.header_tabs(tool, cx);
        self.perform_on_header_tab(tool, selected, action, window, cx)
    }

    pub(super) fn perform_on_header_tab(
        &mut self,
        tool: &'static str,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (tabs, _) = self.header_tabs(tool, cx);
        let Some(tab) = tabs.get(index) else { return false };
        let applies = match action {
            "close" => tab.is_closeable,
            "close-all" => tabs.iter().any(|tab| tab.is_closeable),
            "close-others" => tabs.iter().enumerate().any(|(other, tab)| other != index && tab.is_closeable),
            "pin" => tab.pinned.is_some(),
            "rename" => tool == layout::TERMINAL,
            "split" => tab.group.is_some(),
            "merge" => tab.merges_into.is_some(),
            _ => tabs.len() > 1,
        };
        if !applies {
            return false;
        }
        match action {
            "next" => self.step_header_tab(tool, TabStep::Next, window, cx),
            "previous" => self.step_header_tab(tool, TabStep::Previous, window, cx),
            "list" => self.show_tabs(tool, window, cx),
            "rename" => self.rename_terminal(index, window, cx),
            _ => match tool {
                layout::FIND => perform(&self.usage_views, index, action, cx),
                layout::HIERARCHY => perform(&self.hierarchy_views, index, action, cx),
                layout::TERMINAL => perform(&self.terminals, index, action, cx),
                layout::CHANGES => perform(&self.changes_window, index, action, cx),
                layout::REPOSITORIES => perform(&self.repository_browsers, index, action, cx),
                VCS_TOOL_WINDOW => self.perform_on_vcs_tab(index, action, window, cx),
                _ => return false,
            },
        }
        true
    }

    /// `TabListAction`, while tabs don't fit.
    pub(super) fn hidden_tabs_button(&self, tool: &'static str, cx: &Context<Self>) -> Option<ActionButton> {
        self.tab_strip(tool, cx).filter(|strip| !strip.hidden().is_empty())?;
        let button = ActionButton::new(SharedString::from(format!("{tool}-tab-list")), general::CHEVRON_DOWN_LARGE)
            .action("TabList", Some(TOOLWINDOW_TITLE))
            .on_click(cx.listener(move |this, _, window, cx| this.show_hidden_tabs(tool, window, cx)));
        Some(button)
    }

    /// `TabContentLayout.showMorePopup`: the tabs that don't fit, by their whole titles.
    fn show_hidden_tabs(&mut self, tool: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(strip) = self.tab_strip(tool, cx) else { return };
        let (tabs, origin) = (strip.hidden(), strip.popup_origin());
        self.show_tab_list(tool, &tabs, None, origin, window, cx);
    }

    /// `ToolWindowContentUi.toggleContentPopup`: all tabs, under the selected one. A group of tabs shows its own at once.
    fn show_tabs(&mut self, tool: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let (tabs, selected) = self.header_tabs(tool, cx);
        let Some(bounds) = self.tab_strip(tool, cx).and_then(|strip| strip.tab_bounds(selected)) else { return };
        let origin = under_tab(bounds, cx);
        let all: Vec<usize> = (0..tabs.len()).collect();
        let popups = self.show_tab_list(tool, &all, Some(selected), origin, window, cx);
        if tabs[selected].group.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GROUP_DELAY).await;
                if let Ok(Some(list)) = this.update(cx, |this, cx| this.list_of_group(selected, cx)) {
                    cx.update(|cx| popups.open_step(0, list, cx));
                }
            })
            .detach();
        }
    }

    /// Lists `tabs` by their whole titles, to select one, with the one at `selected` selected at first (`SelectContentStep`); a
    /// group opens a list of its own (`SelectContentTabStep`).
    fn show_tab_list(
        &mut self,
        tool: &'static str,
        tabs: &[usize],
        selected: Option<usize>,
        origin: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PopupChain {
        let (all, _) = self.header_tabs(tool, cx);
        let tab = |&index: &usize| {
            let tab = all.get(index)?;
            let text = tab.group.as_ref().unwrap_or(&tab.title).clone();
            let mut item = ListItem::new(index.to_string(), text).submenu(tab.group.is_some());
            item.custom = tab.count.map(|count| jolt_ui::content_tab::counted_row(tab.title.clone(), count, window, cx));
            Some(ListEntry::Item(item))
        };
        let (entries, groups) = (tabs.iter().filter_map(tab).collect(), all.iter().map(|tab| tab.group.is_some()).collect::<Vec<_>>());
        let popup = cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_speed_search().with_steps_on_hover();
            if let Some(selected) = selected {
                popup.select_initially(&selected.to_string(), cx);
            }
            popup
        });
        let size = popup.read(cx).size_for_window(window, cx);
        let origin = jolt_ui::popup_window::fitted(window.bounds().origin + origin, size, window, cx);
        let (this, main) = (cx.weak_entity(), window.window_handle());
        let group = std::cell::Cell::new(selected.unwrap_or_default());
        let on_event = move |popups: &PopupChain, level: usize, event: &ListPopupEvent, cx: &mut App| {
            let index = match event {
                ListPopupEvent::Hovered => return popups.close_steps(level + 1, cx),
                ListPopupEvent::Chosen(id) => id.parse::<usize>().unwrap_or_default(),
                _ => return,
            };
            if level == 0 && groups.get(index) == Some(&true) {
                group.set(index);
                if let Ok(Some(list)) = this.update(cx, |this, cx| this.list_of_group(index, cx)) {
                    popups.open_step(0, list, cx);
                }
                return;
            }
            popups.close(cx);
            let _ = main.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| match level {
                    0 => this.select_header_tab(tool, index, window, cx),
                    _ => this.select_in_group(group.get(), index, window, cx),
                })
            });
        };
        PopupChain::open(popup, origin, window, on_event, |_| {}, cx)
    }
}

/// Where a popup shows under a tab, whose text its own starts under (`showUnderneathOf`).
pub(super) fn under_tab(tab: gpui::Bounds<Pixels>, cx: &App) -> gpui::Point<Pixels> {
    let text_left = jolt_ui::current_theme::tool_window::tab_insets(cx.theme()).left;
    jolt_ui::popup_window::underneath(tab, f32::from(text_left), cx)
}

fn perform<M: ContentManager>(manager: &Entity<M>, index: usize, action: &str, cx: &mut App) {
    manager.update(cx, |manager, cx| match action {
        "close" => manager.close(index, cx),
        "close-all" => manager.close_all(cx),
        "close-others" => manager.close_others(index, cx),
        _ => manager.toggle_pinned(index, cx),
    });
}
