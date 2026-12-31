// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogTabsManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/IdeVcsLogManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogContentUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/OpenAnotherLogTabAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/SelectContentTabStep.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabbedContentTabLabel.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ToolWindowContentUi.java

//! The tabs of the Git tool window: the log, further ones of it with filters and a look of their own, the console, the commits
//! of updates and the histories of files. Those of a kind can share a tab ([`VcsTabs`]).

use gpui::EntityId;
use jolt_settings::{LogProperties, VcsAppOption};
use jolt_ui::content_tab_strip::ContentTabStrip;
use jolt_ui::list_popup::{self, ListEntry, ListItem, ListPopup, PopupWindow};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry};
use jolt_vcs_log::Filters;

use super::content_tabs::HeaderTab;
use super::vcs_tabs::{Shown, TabGroup, VcsTab, VcsTabs};
use super::*;
use crate::commit_view::{PreviewChange, ShowDiff};
use crate::contents::Content;
use crate::editor_area::DiffSource;
use crate::file_history_view::{FileHistories, FileHistoryView};
use crate::log_view::{LogFilters, LogRequest, OPEN_IN_EDITOR};

/// `OpenAnotherLogTabAction.InToolWindow`.
pub(super) const OPEN_ANOTHER_TAB: &str = "Vcs.Log.OpenAnotherTab";
const LOG_SETTINGS: &str = "Vcs.Log.ShowSettingsAction";
const SHOW_HISTORY: &str = "Vcs.ShowTabbedFileHistory";
pub(super) const SHOW_CONSOLE: &str = "Vcs.ShowConsoleTab";

/// Whether a group's tabs aren't merged, if that isn't always so at first (`ContentUtilEx.isSplitMode`).
fn split_option(group: TabGroup) -> Option<VcsAppOption> {
    match group {
        TabGroup::Logs => None,
        TabGroup::Updates => Some(VcsAppOption::SplitUpdates),
        TabGroup::Histories => Some(VcsAppOption::SplitHistories),
    }
}

/// `TabGroupId.getDisplayName`.
fn group_name(group: TabGroup, cx: &App) -> SharedString {
    match group {
        TabGroup::Logs => crate::main_menu::log_message("vcs.log.tab.name", &[], cx),
        TabGroup::Updates => crate::main_menu::message("messages.VcsBundle", "vcs.update.tab.name", &[], cx).into(),
        TabGroup::Histories => FileHistories::group_name(cx),
    }
}

/// A further tab of the log.
struct LogTab {
    number: u64,
    view: Entity<GitLogView>,
    _events: [Subscription; 3],
}

impl LogTab {
    fn shown(&self) -> Shown {
        Shown::View(TabGroup::Logs, self.view.entity_id())
    }
}

/// The tabs of the Git tool window, and what they show but for the histories.
pub(super) struct GitTabs {
    pub(super) tabs: VcsTabs,
    logs: Vec<LogTab>,
    updates: Vec<Content<GitLogView>>,
    pub(super) strip: ContentTabStrip,
}

impl GitTabs {
    /// The log's, and the further ones that were open when the project was closed (`createTabs`).
    pub(super) fn restored(root: &MachinePath, log: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let mut restored = Self { tabs: VcsTabs::new(), logs: Vec::new(), updates: Vec::new(), strip: ContentTabStrip::new(cx) };
        let mut has_unfiltered = false;
        for number in LogProperties::open_tabs(root) {
            let properties = LogProperties::of_tab(root, number);
            // `closeTabsWithoutFilters`: one of those is enough.
            if LogFilters::kept(&properties, cx).is_empty() && std::mem::replace(&mut has_unfiltered, true) {
                properties.forget();
            } else {
                restored.add(root, log, number, None, window, cx);
            }
        }
        restored.keep(root);
        restored
    }

    fn add(
        &mut self,
        root: &MachinePath,
        log: &Entity<GitLogView>,
        number: u64,
        filters: Option<LogFilters>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Entity<GitLogView> {
        let data = log.read(cx).data().clone();
        let view = cx.new(|cx| GitLogView::in_tab(root.to_owned(), data, number, filters, cx));
        let events = Workbench::listen_to_log(&view, window, cx);
        let tab = LogTab { number, view: view.clone(), _events: events };
        self.tabs.add(tab.shown(), true);
        self.logs.push(tab);
        view
    }

    /// Remembers the further tabs of the log, in their order.
    fn keep(&self, root: &MachinePath) {
        let shown = self.tabs.all().iter().flat_map(|tab| &tab.shows);
        let numbers: Vec<u64> =
            shown.filter_map(|shown| self.logs.iter().find(|log| log.shown() == *shown)).map(|log| log.number).collect();
        if LogProperties::open_tabs(root) != numbers {
            LogProperties::set_open_tabs(root, &numbers);
        }
    }
}

impl Workbench {
    /// Hears what a tab of the log asks for, and what it wants compared (`VcsLogEditorDiffPreview`).
    pub(super) fn listen_to_log(view: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Self>) -> [Subscription; 3] {
        let source = DiffSource::Log(view.entity_id());
        let preview = source.clone();
        [
            cx.subscribe_in(view, window, |this, view, request: &LogRequest, window, cx| this.log_request(view, request, window, cx)),
            cx.subscribe_in(view, window, move |this, view, event: &ShowDiff, window, cx| {
                if this.editors.read(cx).own_window_of(view).is_some() {
                    window.activate_window();
                }
                let (chain, index, source) = (event.0.clone(), event.1, source.clone());
                this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, source, window, cx));
            }),
            cx.subscribe_in(view, window, move |this, _, event: &PreviewChange, window, cx| {
                this.editors.update(cx, |editors, cx| editors.update_preview(event, preview.clone(), window, cx));
            }),
        ]
    }

    /// All tabs of the log in the tool window, the project's first.
    pub(super) fn logs(&self) -> impl Iterator<Item = &Entity<GitLogView>> {
        let further = self.vcs_tabs.logs.iter().map(|log| &log.view);
        std::iter::once(&self.log_view).chain(further).chain(self.vcs_tabs.updates.iter().map(|tab| &tab.view))
    }

    /// The window that shows the log: the frame, its floating tool window, or one that its editor tab was moved to.
    pub(super) fn window_of_log(&self, view: &Entity<GitLogView>, cx: &App) -> gpui::AnyWindowHandle {
        let floating = || self.floating.get(VCS_TOOL_WINDOW).filter(|_| self.logs().any(|log| log == view));
        self.editors.read(cx).own_window_of(view).or_else(|| floating().map(|window| (*window).into())).unwrap_or(self.main_window)
    }

    /// Those and the ones in the editor.
    pub(super) fn all_logs(&self, cx: &App) -> Vec<Entity<GitLogView>> {
        self.logs().chain(self.editors.read(cx).logs()).cloned().collect()
    }

    pub(super) fn log_by_id(&self, id: EntityId, cx: &App) -> Option<Entity<GitLogView>> {
        self.all_logs(cx).into_iter().find(|log| log.entity_id() == id)
    }

    /// A number that no tab of the log has.
    fn free_log_number(&self, cx: &App) -> u64 {
        let in_tool_window = self.vcs_tabs.logs.iter().map(|log| log.number);
        in_tool_window.chain(self.editors.read(cx).log_numbers()).max().unwrap_or(0) + 1
    }

    /// `openAnotherEditorLogTab`: another tab of the log in the editor.
    pub(super) fn open_log_in_editor(&mut self, filters: LogFilters, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.free_log_number(cx);
        self.editors.update(cx, |editors, cx| editors.open_log(number, filters, window, cx));
    }

    /// The first further tab that is filtered by just that (`IdeVcsLogManager.findLogUi`).
    pub(super) fn further_log_with(&self, filters: &Filters, cx: &App) -> Option<Entity<GitLogView>> {
        let is_filtered = |view: &GitLogView| {
            let of_view = view.filters();
            of_view.text.is_empty() && of_view.filters.are_same_as(filters)
        };
        self.vcs_tabs.logs.iter().find(|log| is_filtered(log.view.read(cx))).map(|log| log.view.clone())
    }

    /// The tab of the log in front, if it is one of those.
    fn selected_log(&self) -> Option<&Entity<GitLogView>> {
        match self.vcs_tabs.tabs.shown() {
            Shown::Log => Some(&self.log_view),
            Shown::View(_, id) => self.logs().find(|log| log.entity_id() == id),
            Shown::Console => None,
        }
    }

    /// The tab of the log in front, else the project's log.
    pub(crate) fn shown_log(&self) -> &Entity<GitLogView> {
        self.selected_log().unwrap_or(&self.log_view)
    }

    /// The history in the Git tool window's place, if it is selected there.
    pub(super) fn shown_history(&self, cx: &App) -> Option<Entity<FileHistoryView>> {
        let Shown::View(TabGroup::Histories, id) = self.vcs_tabs.tabs.shown() else { return None };
        self.file_histories.read(cx).get(id).cloned()
    }

    pub(super) fn select_vcs_tab(&mut self, shown: Shown, cx: &mut Context<Self>) {
        if !self.vcs_tabs.tabs.select(shown) {
            return;
        }
        let further = self.vcs_tabs.logs.iter().map(|log| &log.view).chain(self.vcs_tabs.updates.iter().map(|tab| &tab.view));
        for log in further.cloned().collect::<Vec<_>>() {
            let is_in_front = matches!(shown, Shown::View(_, id) if id == log.entity_id());
            log.update(cx, |log, cx| log.set_in_front(is_in_front, cx));
        }
        cx.notify();
    }

    /// `GitUpdateInfoAsLog.findOrCreateLogUi`: the tab with the commits `start..end` that an update brought, a new one if there is
    /// none, brought to the front if asked.
    pub(crate) fn show_received(&mut self, range: &str, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let is_of_range = |tab: &&Content<GitLogView>| tab.view.read(cx).filters().filters.branch.is_some_and(|branch| branch == [range]);
        let shown = match self.vcs_tabs.updates.iter().find(is_of_range) {
            Some(tab) if select => Shown::View(TabGroup::Updates, tab.view.entity_id()),
            Some(_) => return,
            None => {
                let (root, data) = (self.root.clone(), self.log_view.read(cx).data().clone());
                let view = cx.new(|cx| GitLogView::of_update(root, data, range.to_owned(), cx));
                let [requests, comparisons, previews] = Self::listen_to_log(&view, window, cx);
                let events = Subscription::join(requests, Subscription::join(comparisons, previews));
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                let title = jolt_ui::date_format::date_time(now.as_secs() as i64).into();
                let shown = Shown::View(TabGroup::Updates, view.entity_id());
                self.vcs_tabs.tabs.add(shown, VcsAppOption::SplitUpdates.is_on(cx));
                self.vcs_tabs.updates.push(Content { view, title, pinned: false, _events: events });
                shown
            }
        };
        if select {
            self.select_vcs_tab(shown, cx);
            self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
            self.activate(VCS_TOOL_WINDOW, window, cx);
        } else {
            self.select_vcs_tab(self.vcs_tabs.tabs.shown(), cx);
        }
    }

    /// Selects the tab of a history, a new one if it has none.
    pub(super) fn select_history(&mut self, history: &Entity<FileHistoryView>, cx: &mut Context<Self>) {
        let shown = Shown::View(TabGroup::Histories, history.entity_id());
        self.vcs_tabs.tabs.add(shown, VcsAppOption::SplitHistories.is_on(cx));
        self.select_vcs_tab(shown, cx);
    }

    /// `VcsLogTabsManager.openAnotherToolWindowLogTab`: another tab of the log, in front and with the focus.
    pub(super) fn open_log_tab(&mut self, filters: LogFilters, window: &mut Window, cx: &mut Context<Self>) -> Entity<GitLogView> {
        let number = self.free_log_number(cx);
        LogProperties::of_tab(&self.root, number).forget();
        let view = self.vcs_tabs.add(&self.root, &self.log_view, number, Some(filters), window, cx);
        self.vcs_tabs.keep(&self.root);
        self.select_vcs_tab(Shown::View(TabGroup::Logs, view.entity_id()), cx);
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        self.activate(VCS_TOOL_WINDOW, window, cx);
        view
    }

    /// `OpenAnotherLogTabAction.InToolWindow`: with the filters of the tab in front.
    pub(crate) fn open_another_log_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filters = match (self.selected_log(), self.shown_history(cx)) {
            (Some(log), _) => log.read(cx).filters(),
            (_, Some(history)) => history.read(cx).filters_for_log(),
            _ => LogFilters::default(),
        };
        self.open_log_tab(filters, window, cx);
    }

    /// `Vcs.Log.ToolWindow.TabActions.DropDown`: what else can be opened, below its button.
    pub(super) fn show_tab_actions(&mut self, button: &gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let can_show_console = self.can_show_console();
        let present = |entry: MenuEntry| {
            let MenuEntry::Item(mut item) = entry else { return Some(entry) };
            match item.id.as_ref() {
                LOG_SETTINGS => item.set_enabled(true),
                OPEN_IN_EDITOR => {
                    item.text = crate::main_menu::own_text(&item.id, cx).map_or(item.text, |text| text.text.into());
                    item.set_enabled(true);
                }
                SHOW_HISTORY => {
                    let shown = crate::main_menu::present_main_menu(&item.id, &item.text, cx).filter(|shown| shown.visible)?;
                    item.text = shown.text.into();
                    item.set_enabled(shown.enabled);
                }
                SHOW_CONSOLE if !can_show_console => return None,
                SHOW_CONSOLE => item.set_enabled(true),
                id => {
                    if let Some(text) = crate::main_menu::own_text(id, cx) {
                        item.text = text.text.into();
                    }
                }
            }
            Some(MenuEntry::Item(item))
        };
        let entries = ActionGroups::entries("Vcs.Log.ToolWindow.TabActions.DropDown", cx).into_iter().filter_map(present).collect();
        let entries = list_popup::shown_icons(list_popup::from_menu(entries), cx);
        let project = (self.toolbar.project_name.clone(), self.root.clone());
        let (main, origin) = (window.window_handle(), under_button(*button, window));
        let this = cx.weak_entity();
        let choose = move |id: SharedString, cx: &mut App| match id.as_ref() {
            LOG_SETTINGS => jolt_settings::open_at(Some(project), "vcs.log", cx),
            // The header belongs to no log whose filters it could take.
            OPEN_IN_EDITOR => {
                let open = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.open_log_in_editor(LogFilters::default(), window, cx)
                };
                _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| open(this, window, cx)));
            }
            _ => _ = main.update(cx, |_, window, cx| window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx)),
        };
        self.toolbar_popup = Some(PopupWindow::open(None, entries, jolt_ui::list_popup::ListStyle::actions(), origin, window, choose, cx));
    }

    /// Closes tabs, by their numbers; the project's log stays.
    fn close_vcs_tabs(&mut self, closes: impl Fn(usize) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.is_active(VCS_TOOL_WINDOW, window, cx);
        let ids: Vec<usize> = self.vcs_tabs.tabs.all().iter().map(|tab| tab.id).filter(|id| closes(*id)).collect();
        for shown in ids.into_iter().flat_map(|id| self.vcs_tabs.tabs.remove(id)).collect::<Vec<_>>() {
            let source = match shown {
                Shown::View(TabGroup::Logs, id) => {
                    let of_tab = self.vcs_tabs.logs.iter().position(|log| log.shown() == shown);
                    let number = of_tab.map(|index| self.vcs_tabs.logs.remove(index).number);
                    number.into_iter().for_each(|number| LogProperties::of_tab(&self.root, number).forget());
                    Some(DiffSource::Log(id))
                }
                Shown::View(TabGroup::Updates, id) => {
                    self.vcs_tabs.updates.retain(|tab| tab.view.entity_id() != id);
                    Some(DiffSource::Log(id))
                }
                Shown::View(TabGroup::Histories, id) => {
                    let closed = self.file_histories.update(cx, |histories, cx| histories.close(id, cx));
                    closed.map(|history| DiffSource::History(id, history.read(cx).of().file_name().into()))
                }
                Shown::Console => {
                    self.vcs_console.tab = None;
                    None
                }
                Shown::Log => None,
            };
            if let Some(source) = source {
                self.editors.update(cx, |editors, cx| editors.close_preview(&source, cx));
            }
        }
        self.vcs_tabs_changed(had_focus, window, cx);
    }

    /// After tabs were closed, merged or split.
    fn vcs_tabs_changed(&mut self, had_focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.vcs_tabs.keep(&self.root);
        self.select_vcs_tab(self.vcs_tabs.tabs.shown(), cx);
        if had_focus {
            cx.defer_in(window, |this, window, cx| this.activate(VCS_TOOL_WINDOW, window, cx));
        }
    }

    /// Puts all tabs of a group in one with a list, or gives each in that tab one of its own; those that come later go the same way
    /// (`ToolWindowContentUi.createMergeTabsAction`, `createSplitTabsAction`).
    fn merge_or_split(&mut self, id: usize, merge: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.vcs_tabs.tabs.get(id).and_then(|tab| tab.shown().group()) else { return };
        let had_focus = self.is_active(VCS_TOOL_WINDOW, window, cx);
        if merge {
            self.vcs_tabs.tabs.merge(group)
        } else {
            self.vcs_tabs.tabs.split(id)
        }
        if let Some(option) = split_option(group) {
            option.set(!merge, cx);
        }
        self.vcs_tabs_changed(had_focus, window, cx);
    }

    fn toggle_vcs_tab_pinned(&mut self, id: usize, cx: &mut Context<Self>) {
        self.vcs_tabs.tabs.toggle_pinned(id);
        cx.notify();
    }

    /// Brings a log to the front, in the editor or among the tool window's tabs.
    pub(super) fn bring_log_to_front(&mut self, log: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editors.update(cx, |editors, cx| editors.select_log(log, window, cx)) {
            self.select_log(log, cx);
        }
    }

    /// Brings a tab of the log in the tool window to the front.
    pub(super) fn select_log(&mut self, log: &Entity<GitLogView>, cx: &mut Context<Self>) {
        let of_log = |shown: &&Shown| matches!(shown, Shown::View(_, id) if *id == log.entity_id());
        let shown = self.vcs_tabs.tabs.all().iter().flat_map(|tab| &tab.shows).find(of_log);
        self.select_vcs_tab(shown.copied().unwrap_or(Shown::Log), cx);
    }

    pub(super) fn select_vcs_tab_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(shown) = self.vcs_tabs.tabs.all().get(index).map(VcsTab::shown) {
            self.select_vcs_tab(shown, cx);
        }
    }

    /// Runs an action of a tab's menu.
    pub(super) fn perform_on_vcs_tab(&mut self, index: usize, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, shown)) = self.vcs_tabs.tabs.all().get(index).map(|tab| (tab.id, tab.shown())) else { return };
        match action {
            "pin" => self.toggle_vcs_tab_pinned(id, cx),
            "close" => self.close_vcs_tabs(|other| other == id, window, cx),
            "close-others" => {
                self.close_vcs_tabs(|other| other != id, window, cx);
                self.select_vcs_tab(shown, cx);
            }
            "merge" | "split" => self.merge_or_split(id, action == "merge", window, cx),
            _ => self.close_vcs_tabs(|_| true, window, cx),
        }
    }

    /// What a view is called among those of its group (`TabDescriptor.getDisplayName`), which may be nothing.
    fn name_in_group(&self, group: TabGroup, id: EntityId, cx: &App) -> SharedString {
        let name = match group {
            TabGroup::Logs => self.log_by_id(id, cx).map(|log| log.read(cx).name_of_filters().into()),
            TabGroup::Updates => self.vcs_tabs.updates.iter().find(|tab| tab.view.entity_id() == id).map(|tab| tab.title.clone()),
            TabGroup::Histories => self.file_histories.read(cx).title(id),
        };
        name.unwrap_or_default()
    }

    /// `ContentUtilEx.getFullName`.
    fn title_of(&self, shown: Shown, cx: &App) -> SharedString {
        match shown {
            Shown::Log => self.log_view.read(cx).display_name().into(),
            Shown::Console => crate::main_menu::message("messages.VcsBundle", "vcs.console.toolwindow.display.name", &[], cx).into(),
            Shown::View(group, id) => {
                let (group, name) = (group_name(group, cx), self.name_in_group(group, id, cx));
                if name.is_empty() { group } else { format!("{group}: {name}").into() }
            }
        }
    }

    /// The tabs for the header, and which is selected.
    pub(super) fn vcs_header_tabs(&self, cx: &App) -> (Vec<HeaderTab>, usize) {
        let tab = |tab: &VcsTab| {
            let (shown, is_closeable) = (tab.shown(), tab.shown() != Shown::Log);
            let group = shown.group().map(|group| group_name(group, cx));
            HeaderTab {
                is_closeable,
                pinned: is_closeable.then_some(tab.pinned),
                group: group.clone().filter(|_| tab.shows.len() > 1),
                merges_into: group.filter(|_| !tab.is_merged),
                ..HeaderTab::new(self.title_of(shown, cx))
            }
        };
        (self.vcs_tabs.tabs.all().iter().map(tab).collect(), self.vcs_tabs.tabs.selected())
    }

    /// The header's tabs of the Git tool window (`ContentTabLabel`s).
    pub(super) fn render_vcs_tabs(&self, active: bool, cx: &Context<Self>) -> gpui::Div {
        let (tabs, selected) = self.vcs_header_tabs(cx);
        let several = tabs.len() > 1;
        let render = |(index, header): (usize, HeaderTab)| {
            let tab = &self.vcs_tabs.tabs.all()[index];
            let (tab, is_log, is_merged) = (tab.id, tab.shown() == Shown::Log, tab.is_merged);
            let has_choices = header.group.is_some();
            let shown = ContentTab::new(("vcs-tab", tab), header.title).selected(index == selected).active(active).multiple(several);
            let shown = if is_log {
                // It can't be closed: the tool window goes, unless there is another tab.
                shown.on_close_click(cx.listener(move |this, event, window, cx| {
                    if this.vcs_tabs.tabs.all().len() == 1 {
                        this.header_close_click(VCS_TOOL_WINDOW, window_actions::HeaderPart::Tabs, event, window, cx)
                    }
                }))
            } else {
                let pinned = header.pinned == Some(true);
                shown
                    .closeable(
                        pinned,
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| match pinned {
                            // Alt closes the others, here too (`ContentTabLabel.handleMouseClick`).
                            _ if event.modifiers().alt => this.close_vcs_tabs(|other| other != tab, window, cx),
                            true => this.toggle_vcs_tab_pinned(tab, cx),
                            false => this.close_vcs_tabs(|other| other == tab, window, cx),
                        }),
                    )
                    .on_close_click(cx.listener(move |this, _, window, cx| this.close_vcs_tabs(|other| other == tab, window, cx)))
            };
            let shown = if is_merged {
                let select =
                    cx.processor(move |this, bounds: gpui::Bounds<Pixels>, window, cx| this.select_group_tab(tab, bounds, window, cx));
                shown.on_click_bounds(select).choices(has_choices)
            } else {
                shown.on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let Some(index) = this.vcs_tab_index(tab) else { return };
                    this.select_header_tab(VCS_TOOL_WINDOW, index, window, cx);
                    // `ContentTabLabel`: Alt closes the others.
                    if event.modifiers().alt {
                        this.close_vcs_tabs(|other| other != tab, window, cx);
                    }
                }))
            };
            // A content tab's `PopupHandler`: its own menu.
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .child(shown)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.tool_options(VCS_TOOL_WINDOW, ToolMenu::Tab(index), event.position, window, cx)
                    }),
                )
                .into_any_element()
        };
        let tabs = tabs.into_iter().enumerate().map(render).collect();
        let id = self.vcs_tabs.tabs.get(selected).map(|tab| (selected, tab.id as u64));
        self.vcs_tabs.strip.render(tabs, id, cx)
    }

    /// `TabbedContentTabLabel.selectContent`: a group's tab, and with several in it their list under it.
    fn select_group_tab(&mut self, tab: usize, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.vcs_tab_index(tab) else { return };
        self.select_header_tab(VCS_TOOL_WINDOW, index, window, cx);
        // `PopupState.isRecentlyHidden`: the press of this click closed it.
        let just_closed = self.history_list_closed.get().is_some_and(|at| at.elapsed() < jolt_ui::popup_menu::RECENTLY);
        let has_several = self.vcs_header_tabs(cx).0.get(index).is_some_and(|tab| tab.group.is_some());
        if !has_several || just_closed {
            return;
        }
        let Some(popup) = self.list_of_group(index, cx) else { return };
        let origin = window.bounds().origin + content_tabs::under_tab(bounds, cx);
        let (this, main, closed_at) = (cx.weak_entity(), window.window_handle(), self.history_list_closed.clone());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            closed_at.set(Some(std::time::Instant::now()));
            let Some(chosen) = id.and_then(|id| id.parse().ok()) else { return };
            let _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.select_in_group(index, chosen, window, cx)));
        };
        self.toolbar_popup = Some(PopupWindow::open_popup(popup, origin, window, chosen, cx));
    }

    /// Where the tab of a number is.
    fn vcs_tab_index(&self, id: usize) -> Option<usize> {
        self.vcs_tabs.tabs.all().iter().position(|tab| tab.id == id)
    }

    /// The list of what the tab at `index` stands for, if that is a group (`SelectContentTabStep`).
    pub(super) fn list_of_group(&self, index: usize, cx: &mut App) -> Option<Entity<ListPopup>> {
        let tab = self.vcs_tabs.tabs.all().get(index).filter(|tab| tab.is_merged)?;
        let entry = |(index, shown): (usize, &Shown)| {
            let Shown::View(group, id) = *shown else { return None };
            let name = self.name_in_group(group, id, cx);
            let text = if name.trim().is_empty() { group_name(group, cx) } else { name };
            Some(ListEntry::Item(ListItem::new(index.to_string(), text)))
        };
        let (entries, front) = (tab.shows.iter().enumerate().filter_map(entry).collect(), tab.front().to_string());
        Some(cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_speed_search();
            popup.select_initially(&front, cx);
            popup
        }))
    }

    /// What was `chosen` in that list.
    pub(super) fn select_in_group(&mut self, index: usize, chosen: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.vcs_tabs.tabs.all().get(index).and_then(|tab| tab.shows.get(chosen).copied()) else { return };
        self.select_vcs_tab(shown, cx);
        self.select_header_tab(VCS_TOOL_WINDOW, index, window, cx);
    }
}
