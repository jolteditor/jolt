// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/usageView/impl/UsageViewContentManagerImpl.java
// - platform/usageView-impl/src/com/intellij/usages/impl/SearchForUsagesRunnable.java
// - platform/usageView/src/com/intellij/usages/UsageLimitUtil.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowManagerNotifications.kt

//! The Find tool window in the frame: its options, and what its views ask of the frame.

use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};
use jolt_ui::tool_window_balloon::{BalloonLink, MessageType};

use super::*;
use crate::find_files::{PROJECT_FILES, SearchSource};
use crate::usage_view::{LanguageUsages, UsageSearch, UsageView, ViewSettings, history};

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

/// How long a repeated search waits for a language server to have its file.
const OPEN_TIME: std::time::Duration = std::time::Duration::from_secs(10);
const OPEN_CHECK: std::time::Duration = std::time::Duration::from_millis(50);

impl Workbench {
    /// Runs a search in the Find tool window. The servers find the usages of a name in an open file only: one that has been
    /// closed since opens first.
    pub(super) fn find_usages(&mut self, search: UsageSearch, window: &mut Window, cx: &mut Context<Self>) {
        let find = |this: &mut Self, search: UsageSearch, window: &mut Window, cx: &mut Context<Self>| {
            let new_tab = crate::find_files::opens_new_tab(cx);
            this.usage_views.update(cx, |views, cx| views.find(search, new_tab, window, cx));
        };
        let closed = match &search {
            UsageSearch::Language(usages) if usages.has_options() && !usages.can_run(cx) => usages.clone(),
            _ => return find(self, search, window, cx),
        };
        self.editors.update(cx, |editors, cx| editors.navigate_to(closed.path.clone(), closed.offset, false, window, cx));
        cx.spawn_in(window, async move |this, cx| {
            let start = std::time::Instant::now();
            while start.elapsed() < OPEN_TIME && !cx.update(|_, cx| closed.can_run(cx)).unwrap_or(true) {
                cx.background_executor().timer(OPEN_CHECK).await;
            }
            this.update_in(cx, |this, window, cx| find(this, search, window, cx)).ok();
        })
        .detach();
    }

    /// `ShowSettingsAndFindUsages` and `SearchTarget2UsageTarget.showSettings`: the options, then the search with them.
    pub(super) fn show_usages_options(&mut self, usages: LanguageUsages, can_reuse_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.editors.read(cx).search_everywhere(cx).0;
        let scope = source.all_scopes().find(|(_, name, _)| *name == usages.scope.name).map_or(PROJECT_FILES, |(index, ..)| index);
        let (this, name) = (cx.weak_entity(), usages.name.clone());
        let find = move |source: SearchSource, scope, window: &mut Window, cx: &mut App| {
            let search = UsageSearch::Language(usages.in_scope(source.usage_scope(scope)));
            this.update(cx, |this, cx| this.find_usages(search, window, cx)).ok();
        };
        crate::usage_view::options_dialog::show(name, source, scope, can_reuse_tab, window, find, cx);
    }

    /// `rerunAndRecallFromHistory`.
    fn run_recent(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(search) = self.usage_views.read(cx).history().search(name).cloned() else { return };
        // `startFindInProject`: it is the last search in files again.
        if let UsageSearch::Find(request) = &search {
            self.editors.update(cx, |editors, _| editors.set_find_model(request.model.clone()));
        }
        self.find_usages(search, window, cx);
    }

    /// `ShowRecentFindUsagesGroup`: the last searches, the newest first.
    pub(super) fn show_recent_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = ActionTexts::text(history::ACTION, None, cx).map(Into::into);
        let entries = self.usage_views.read(cx).history().group_entries();
        let place = self.file_popup_place(window, cx);
        let style = jolt_ui::list_popup::ListStyle { above: place.above, speed_search: true, ..Default::default() };
        let choose = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| this.run_recent(&id, window, cx);
        jolt_ui::popup_menu::ContextMenu::show_list_with(
            self,
            |this| &mut this.context_menu,
            title,
            entries,
            place.position,
            style,
            choose,
            window,
            cx,
        );
    }

    /// `ShowRecentFindUsagesAction`: the last searches but the newest, over the middle of a view's tree.
    fn show_other_recent_usages(&mut self, view: &Entity<UsageView>, window: &mut Window, cx: &mut Context<Self>) {
        let title = message("messages.FindBundle", "recent.find.usages.action.title", &[], cx);
        let entries = self.usage_views.read(cx).history().other_entries(cx);
        let style = jolt_ui::list_popup::ListStyle { own_icon_room: true, ..Default::default() };
        let popup = cx.new(|cx| jolt_ui::list_popup::ListPopup::new(Some(title), entries, cx).with_style(style));
        let size = popup.read(cx).size_for_window(window, cx);
        let position = jolt_ui::popup_window::centered(view.read(cx).tree_bounds(cx), size, cx);
        let choose = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| this.run_recent(&id, window, cx);
        jolt_ui::popup_menu::ContextMenu::show_popup(self, |this| &mut this.context_menu, popup, position, None, choose, window, cx);
    }

    pub(super) fn usage_views_event(
        &mut self,
        _: &Entity<UsageViews>,
        event: &UsageViewsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            UsageViewsEvent::Show(activate) => {
                self.set_on_stripe(layout::FIND, true);
                if *activate {
                    self.show_tool_window(layout::FIND, window, cx);
                } else {
                    self.make_visible(layout::FIND, window, cx);
                }
            }
            // `setAvailable(false)`: without a tab it leaves the stripe too.
            UsageViewsEvent::Hide => {
                self.hide_tool_window(layout::FIND, window, cx);
                self.set_on_stripe(layout::FIND, false);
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
            UsageViewEvent::Options(usages) => self.show_usages_options(usages, true, window, cx),
            UsageViewEvent::GroupBy(position) => {
                let (shown, view, main) = (view.downgrade(), view.downgrade(), window.window_handle());
                self.toolbar_popup = jolt_ui::list_popup::PopupWindow::open_group(
                    move |cx| shown.read_with(cx, |view, cx| view.group_by_entries(cx)).ok(),
                    window.bounds().origin + position,
                    window,
                    move |id, cx| {
                        let view = view.clone();
                        main.update(cx, |_, window, cx| view.update(cx, |view, cx| view.perform(&id, window, cx)).ok()).ok();
                    },
                    cx,
                );
            }
            UsageViewEvent::ContextMenu(position) => {
                let entries = view.read(cx).menu_entries(self.usage_views.read(cx).history(), cx);
                jolt_ui::popup_menu::ContextMenu::show(
                    self,
                    |this| &mut this.context_menu,
                    entries,
                    position,
                    move |this, id, window, cx| {
                        if id == history::VIEW_ACTION {
                            return this.show_other_recent_usages(&view, window, cx);
                        }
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
                self.editors.update(cx, |editors, cx| editors.replace_in_files(changes, window, cx));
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
        let mut options = |suffix: SharedString, run: std::rc::Rc<dyn Fn(&mut Window, &mut App)>| {
            let text = message(USAGES, "link.display.name.find.options", &[], cx);
            links.push(BalloonLink { prefix: Default::default(), text, suffix, run });
        };
        match search {
            UsageSearch::Find(request) if nothing => {
                let action = if request.replace { "ReplaceInPath" } else { "FindInPath" };
                let suffix = ActionShortcuts::text(action, cx).map(|shortcut| format!("\u{a0}({shortcut})")).unwrap_or_default();
                let (editors, request) = (self.editors.downgrade(), request.clone());
                let run = move |window: &mut Window, cx: &mut App| {
                    editors.update(cx, |editors, cx| editors.find_again(&request, window, cx)).ok();
                };
                options(suffix.into(), std::rc::Rc::new(run));
            }
            UsageSearch::Language(usages) if nothing && usages.has_options() => {
                let (this, usages) = (cx.weak_entity(), usages.clone());
                let run = move |window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.show_usages_options(usages.clone(), true, window, cx)).ok();
                };
                options(crate::usage_view::popup::options_shortcut(cx), std::rc::Rc::new(run));
            }
            _ => {}
        }
        if skipped && let Some(request) = search.find().cloned() {
            let views = self.usage_views.downgrade();
            links.push(BalloonLink {
                prefix: format!("{} ", message(USAGES, "message.occurrences.in.project.configuration.files.are.skipped", &[], cx)).into(),
                text: message(USAGES, "message.include.them", &[], cx),
                suffix: Default::default(),
                run: std::rc::Rc::new(move |window, cx| {
                    let mut request = request.clone();
                    request.project_files = true;
                    let new_tab = crate::find_files::opens_new_tab(cx);
                    views.update(cx, |views, cx| views.find(UsageSearch::Find(request), new_tab, window, cx)).ok();
                }),
            });
        }
        let target = stripes::balloon_target(layout::FIND, &self.stripe_bounds, &self.stripe_buttons);
        self.tool_window_balloon.update(cx, |balloon, cx| {
            // `AllIcons.Actions.Find`.
            let icon = Some("expui/general/search.svg".into());
            balloon.show(icon, text.into(), MessageType::Info, links, target, cx)
        });
    }

    /// Runs a choice of the gear's View Options; false for another one.
    pub(super) fn usage_option_chosen(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match id {
            "UsageView.AutoScroll" => ViewSettings::update(cx, |settings| settings.auto_scroll_to_source = !settings.auto_scroll_to_source),
            "UsageView.Sort" => ViewSettings::update(cx, |settings| settings.sort_alphabetically = !settings.sort_alphabetically),
            "UsageView.NewTab" => crate::find_files::toggle_new_tab(cx),
            _ => return false,
        }
        true
    }
}
