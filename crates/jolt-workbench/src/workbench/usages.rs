// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/usageView/impl/UsageViewContentManagerImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/SearchForUsagesRunnable.java
// - platform/usageView-impl/src/com/intellij/usages/impl/UsageLimitUtil.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerNotifications.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabContentLayout.java

//! The Find tool window in the frame: its tabs in the header, their menus, and what its views ask
//! of the frame.

use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};
use jolt_ui::tool_window_balloon::{BalloonLink, MessageType};

use super::*;
use crate::usage_view::{UsageSearch, UsageView, ViewSettings};

fn message(bundle: &str, key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message(bundle, key, args, cx).unwrap_or_default()
}

const IDE: &str = "messages.IdeBundle";
const USAGES: &str = "messages.UsageViewBundle";

/// The gear's "View Options" group (`UsageViewContentManagerImpl`'s additional gear actions).
pub(super) fn usage_view_options(cx: &App) -> Vec<MenuEntry> {
    let settings = ViewSettings::get(cx);
    let item = |id: &'static str, text: SharedString, on: bool| {
        let mut item = MenuItem::new(id, text);
        item.icon = if on { MenuIcon::Checked } else { MenuIcon::Unchecked };
        MenuEntry::Item(item)
    };
    let new_tab = message("messages.FindBundle", "find.open.in.new.tab.action", &[], cx).replace('&', "");
    let mut group = MenuItem::new("UsageView.ViewOptions", message(IDE, "group.view.options", &[], cx));
    group.submenu = Some(vec![
        item(
            "UsageView.AutoScroll",
            message("messages.UIBundle", "autoscroll.to.source.action.name", &[], cx),
            settings.auto_scroll_to_source,
        ),
        item("UsageView.Sort", message(USAGES, "sort.alphabetically.action.text", &[], cx), settings.sort_alphabetically),
        item("UsageView.NewTab", new_tab.into(), crate::find_files::opens_new_tab(cx)),
    ]);
    vec![MenuEntry::Item(group)]
}

impl Workbench {
    pub(super) fn usage_views_event(
        &mut self,
        _: &Entity<UsageViews>,
        event: &UsageViewsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            UsageViewsEvent::Show(activate) => {
                if let Some(tool) = self.tool_windows.iter_mut().find(|tool| tool.id == layout::FIND) {
                    tool.on_stripe = true;
                }
                if *activate {
                    self.show_tool_window(layout::FIND, window, cx);
                } else {
                    self.make_visible(layout::FIND, window, cx);
                }
            }
            // `setAvailable(false)`: without a tab it leaves the stripe too.
            UsageViewsEvent::Hide => {
                self.hide_tool_window(layout::FIND, window, cx);
                if let Some(tool) = self.tool_windows.iter_mut().find(|tool| tool.id == layout::FIND) {
                    tool.on_stripe = false;
                }
            }
            UsageViewsEvent::Notify { search, nothing, skipped } => self.notify_by_find_balloon(search, *nothing, *skipped, cx),
            UsageViewsEvent::View(view, event) => self.usage_view_event(view.clone(), event.clone(), window, cx),
        }
        cx.notify();
    }

    fn usage_view_event(&mut self, view: Entity<UsageView>, event: UsageViewEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            UsageViewEvent::TooMany => {
                // `UsageLimitUtil.showTooManyUsagesWarning`.
                let options = jolt_ui::alert_dialog::AlertOptions {
                    title: message(USAGES, "find.excessive.usages.title", &[], cx),
                    message: message(USAGES, "find.excessive.usage.count.prompt", &[], cx),
                    options: vec![message(USAGES, "button.text.continue", &[], cx), message(USAGES, "button.text.abort", &[], cx)],
                    default: 0,
                    icon: jolt_ui::alert_dialog::AlertIcon::Warning,
                    do_not_ask: None,
                    help: false,
                };
                let view = view.downgrade();
                jolt_ui::alert_dialog::AlertDialog::show(
                    options,
                    window,
                    move |choice, cx| {
                        view.update(cx, |view, _| view.go_on(choice == Some(0))).ok();
                    },
                    cx,
                );
            }
            UsageViewEvent::Settings(request) => self.editors.update(cx, |editors, cx| editors.find_again(&request, window, cx)),
            UsageViewEvent::GroupBy(position) => {
                let entries = view.read(cx).group_by_entries(cx);
                let (view, main) = (view.downgrade(), window.window_handle());
                let popup = jolt_ui::list_popup::PopupWindow::open(
                    None,
                    entries,
                    Default::default(),
                    window.bounds().origin + position,
                    window,
                    move |id, cx| {
                        let view = view.clone();
                        main.update(cx, |_, window, cx| view.update(cx, |view, cx| view.perform(&id, window, cx)).ok()).ok();
                    },
                    cx,
                );
                self.toolbar_popup = Some(popup);
            }
            UsageViewEvent::ContextMenu(position) => {
                let entries = view.read(cx).menu_entries(cx);
                jolt_ui::popup_menu::ContextMenu::show(
                    self,
                    |this| &mut this.context_menu,
                    entries,
                    position,
                    move |_, id, window, cx| {
                        view.update(cx, |view, cx| view.perform(&id, window, cx));
                    },
                    window,
                    cx,
                );
            }
            UsageViewEvent::Open(path, offset, focus) => {
                self.editors.update(cx, |editors, cx| editors.navigate_to(path, offset, focus, window, cx))
            }
            UsageViewEvent::OpenInRightSplit(path, offset) => {
                self.editors.update(cx, |editors, cx| editors.open_in_right_split(path, Some(offset), window, cx))
            }
            UsageViewEvent::OpenAllInRightSplit(paths) => {
                self.editors.update(cx, |editors, cx| editors.open_all_in_right_split(paths, window, cx))
            }
            UsageViewEvent::SelectFolder(folder) => self.select_in_project(&folder, window, cx),
            UsageViewEvent::Replace(changes) => {
                self.editors.update(cx, |editors, cx| editors.replace_in_files(&changes, window, cx));
            }
            UsageViewEvent::Found | UsageViewEvent::Finished(..) | UsageViewEvent::Done => {}
        }
    }

    /// `SearchForUsagesRunnable.endSearchForUsages` and `notifyByFindBalloon`: a balloon at the Find
    /// button says that there is no usage, with a link to the search's popup, and that some were
    /// left out, with a link to a search that takes them.
    fn notify_by_find_balloon(&mut self, search: &UsageSearch, nothing: bool, skipped: bool, cx: &mut Context<Self>) {
        let (mut text, mut links) = (String::new(), Vec::new());
        if nothing {
            let (searched, scope) = search.nothing_found_texts(cx);
            text = format!("{searched}\n{}", message(USAGES, "search.result.nothing.in.0", &[&scope], cx));
        }
        // Find Usages' options have no dialog yet.
        if nothing && let Some(request) = search.find() {
            let action = if request.replace { "ReplaceInPath" } else { "FindInPath" };
            let suffix = ActionShortcuts::text(action, cx).map(|shortcut| format!("\u{a0}({shortcut})")).unwrap_or_default();
            let editors = self.editors.downgrade();
            let request = request.clone();
            links.push(BalloonLink {
                prefix: Default::default(),
                text: message(USAGES, "link.display.name.find.options", &[], cx),
                suffix: suffix.into(),
                run: std::rc::Rc::new(move |window, cx| {
                    editors.update(cx, |editors, cx| editors.find_again(&request, window, cx)).ok();
                }),
            });
        }
        if skipped && let Some(request) = search.find().cloned() {
            let views = self.usage_views.downgrade();
            links.push(BalloonLink {
                prefix: format!("{} ", message(USAGES, "message.occurrences.in.project.configuration.files.are.skipped", &[], cx)).into(),
                text: message(USAGES, "message.include.them", &[], cx),
                suffix: Default::default(),
                run: std::rc::Rc::new(move |_, cx| {
                    let mut request = request.clone();
                    request.project_files = true;
                    let new_tab = crate::find_files::opens_new_tab(cx);
                    views.update(cx, |views, cx| views.find(UsageSearch::Find(request), new_tab, cx)).ok();
                }),
            });
        }
        let bounds = self.stripe_bounds.clone();
        // The Find button, which may only just have come to the stripe, or else More's.
        let target = move || {
            let bounds = bounds.borrow();
            let button = bounds.get(layout::FIND).or_else(|| bounds.get(MORE_TOOL_WINDOWS))?;
            Some(gpui::point(button.right(), button.top() + px((f32::from(button.size.height) as i32 / 2) as f32)))
        };
        self.tool_window_balloon.update(cx, |balloon, cx| {
            // `AllIcons.Actions.Find`.
            let icon = Some("expui/general/search.svg".into());
            balloon.show_with_icon(icon, text.into(), MessageType::Info, links, std::rc::Rc::new(target), cx)
        });
    }

    /// The header's tabs, one for each search.
    pub(super) fn usage_tabs(&self, active: bool, cx: &Context<Self>) -> gpui::Div {
        let views = self.usage_views.read(cx);
        let (count, selected) = (views.tabs().len(), views.selected_index());
        let tab = |(index, tab): (usize, &crate::usage_view::contents::UsageTab)| {
            let (click, close) = (self.usage_views.downgrade(), self.usage_views.downgrade());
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
                        this.tool_options(layout::FIND, ToolMenu::Tab(index), event.position, window, cx)
                    }),
                )
                .child(
                    ContentTab::new(("usage-tab", index), tab.title.clone())
                        .selected(index == selected)
                        .active(active)
                        .multiple(count > 1)
                        .closeable(pinned, move |_, _, cx| {
                            close.update(cx, |views, cx| if pinned { views.toggle_pinned(index, cx) } else { views.close(index, cx) }).ok();
                        })
                        .on_click(move |event, window, cx| {
                            // `ContentTabLabel`: Alt closes the others.
                            let others = event.modifiers().alt;
                            click
                                .update(cx, |views, cx| {
                                    views.select(index, cx);
                                    if others {
                                        views.close_others(index, cx);
                                    }
                                    if let Some(handle) = views.focus_handle(cx) {
                                        handle.focus(window, cx);
                                    }
                                })
                                .ok();
                        }),
                )
                .into_any_element()
        };
        let tabs = views.tabs().iter().enumerate().map(tab).collect();
        self.usage_tab_strip.render(tabs, Some(selected), cx)
    }

    /// `TabContentLayout.showMorePopup`: the tabs that don't fit, by their whole titles.
    pub(super) fn show_hidden_usage_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, PopupWindow};
        let views = self.usage_views.read(cx);
        let hidden = self.usage_tab_strip.hidden();
        let tabs = hidden.into_iter().filter_map(|index| Some((index, views.tabs().get(index)?)));
        let entries = tabs.map(|(index, tab)| ListEntry::Item(ListItem::new(index.to_string(), tab.title.clone()))).collect();
        let popup = cx.new(|cx| ListPopup::new(None, entries, cx).with_speed_search());
        let origin = window.bounds().origin + self.usage_tab_strip.popup_origin();
        let (views, main) = (self.usage_views.downgrade(), window.window_handle());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            let Some(index) = id.and_then(|id| id.parse().ok()) else { return };
            main.update(cx, |_, window, cx| {
                views
                    .update(cx, |views, cx| {
                        views.select(index, cx);
                        if let Some(handle) = views.focus_handle(cx) {
                            handle.focus(window, cx);
                        }
                    })
                    .ok();
            })
            .ok();
        };
        self.toolbar_popup = Some(PopupWindow::open_popup(popup, origin, window, chosen, cx));
    }

    /// A tab's own actions (`ContentManagerImpl`, `TabbedContentAction`, `PinToolwindowTabAction`).
    pub(super) fn usage_tab_entries(&self, index: usize, cx: &App) -> Vec<MenuEntry> {
        let views = self.usage_views.read(cx);
        let several = views.tabs().len() > 1;
        let pinned = views.tabs().get(index).is_some_and(|tab| tab.pinned);
        let item = |id: &str, text: SharedString, shortcut: Option<&str>, enabled: bool| {
            let mut item = MenuItem::new(format!("usage-tab:{index}:{id}"), text);
            item.shortcut = shortcut.and_then(|id| ActionShortcuts::text(id, cx));
            item.set_enabled(enabled);
            MenuEntry::Item(item)
        };
        let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
        let pin = message(IDE, if pinned { "action.unpin.tab" } else { "action.pin.tab" }, &[], cx).replace('_', "");
        vec![
            item("close", message(IDE, "window.tabs.close.tab", &[], cx), Some("CloseActiveTab"), true),
            item("close-all", text("TW.CloseAllTabs"), None, true),
            item("close-others", text("TW.CloseOtherTabs"), None, several),
            MenuEntry::Separator,
            item("pin", pin.into(), None, true),
            MenuEntry::Separator,
            item("next", message(IDE, "action.text.select.next.tab", &[], cx), Some("NextTab"), several),
            item("previous", message(IDE, "action.text.select.previous.tab", &[], cx), Some("PreviousTab"), several),
            MenuEntry::Separator,
        ]
    }

    /// Runs a choice of the tabs' menu or the gear's View Options; false for another one.
    pub(super) fn usage_option_chosen(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if let Some((index, action)) = id.strip_prefix("usage-tab:").and_then(|rest| rest.split_once(':')) {
            let Ok(index) = index.parse::<usize>() else { return false };
            self.usage_views.update(cx, |views, cx| match action {
                "close" => views.close(index, cx),
                "close-all" => views.close_all(cx),
                "close-others" => views.close_others(index, cx),
                "pin" => views.toggle_pinned(index, cx),
                step => views.select_beside(step == "next", cx),
            });
            return true;
        }
        match id {
            "UsageView.AutoScroll" => ViewSettings::update(cx, |settings| settings.auto_scroll_to_source = !settings.auto_scroll_to_source),
            "UsageView.Sort" => ViewSettings::update(cx, |settings| settings.sort_alphabetically = !settings.sort_alphabetically),
            "UsageView.NewTab" => crate::find_files::toggle_new_tab(cx),
            _ => return false,
        }
        true
    }
}
