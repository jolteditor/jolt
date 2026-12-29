// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogTabsManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/IdeVcsLogManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogContentUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/OpenAnotherLogTabAction.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabbedContentTabLabel.java

//! The tabs of the Git tool window: the log, further ones of it with filters and a look of their own, the console, and the histories
//! of files, which share one.

use gpui::EntityId;
use jolt_settings::LogProperties;
use jolt_ui::content_tab_strip::ContentTabStrip;
use jolt_ui::list_popup::{self, PopupWindow};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry};

use super::content_tabs::HeaderTab;
use super::*;
use crate::commit_view::{PreviewChange, ShowDiff};
use crate::contents::{Content, ContentManager, Contents};
use crate::editor_area::DiffSource;
use crate::file_history_view::{FileHistories, FileHistoryView};
use crate::log_filters::Filters;
use crate::log_view::{LogFilters, LogRequest, OPEN_IN_EDITOR};

/// `OpenAnotherLogTabAction.InToolWindow`.
pub(super) const OPEN_ANOTHER_TAB: &str = "Vcs.Log.OpenAnotherTab";
const LOG_SETTINGS: &str = "Vcs.Log.ShowSettingsAction";
const SHOW_HISTORY: &str = "Vcs.ShowTabbedFileHistory";
pub(super) const SHOW_CONSOLE: &str = "Vcs.ShowConsoleTab";

/// Which tab of the Git tool window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VcsTab {
    /// The project's log, which always is the first.
    Log,
    /// A further one, by its number.
    FurtherLog(u64),
    /// What git says to the commands that change something.
    Console,
    /// The commits of all updates.
    Updates,
    Histories,
}

impl VcsTab {
    /// Whether it can stand for several tabs, listed by a click on it (`TabbedContent`).
    fn is_group(self) -> bool {
        matches!(self, Self::Updates | Self::Histories)
    }
}

/// A further tab of the log.
struct LogTab {
    number: u64,
    view: Entity<GitLogView>,
    pinned: bool,
    _events: [Subscription; 3],
}

/// The tabs of the Git tool window, in their order.
pub(super) struct VcsTabs {
    tabs: Vec<VcsTab>,
    selected: VcsTab,
    logs: Vec<LogTab>,
    updates: Contents<GitLogView>,
    updates_are_pinned: bool,
    pub(super) strip: ContentTabStrip,
}

impl VcsTabs {
    /// The log's, and the further ones that were open when the project was closed (`createTabs`).
    pub(super) fn restored(root: &Path, log: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let mut restored = Self {
            tabs: vec![VcsTab::Log],
            selected: VcsTab::Log,
            logs: Vec::new(),
            updates: Contents::new(cx),
            updates_are_pinned: false,
            strip: ContentTabStrip::new(cx),
        };
        let mut has_unfiltered = false;
        for number in LogProperties::open_tabs(root) {
            let properties = LogProperties::of_tab(root, number);
            // `closeTabsWithoutFilters`: one of those is enough.
            if LogFilters::kept(&properties).is_empty() && std::mem::replace(&mut has_unfiltered, true) {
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
        root: &Path,
        log: &Entity<GitLogView>,
        number: u64,
        filters: Option<LogFilters>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Entity<GitLogView> {
        let data = log.read(cx).data().clone();
        let view = cx.new(|cx| GitLogView::in_tab(root.to_owned(), data, number, filters, cx));
        let events = Workbench::listen_to_log(&view, window, cx);
        self.logs.push(LogTab { number, view: view.clone(), pinned: false, _events: events });
        self.tabs.push(VcsTab::FurtherLog(number));
        view
    }

    fn keep(&self, root: &Path) {
        let number = |tab: &VcsTab| if let VcsTab::FurtherLog(number) = tab { Some(*number) } else { None };
        let numbers: Vec<u64> = self.tabs.iter().filter_map(number).collect();
        if LogProperties::open_tabs(root) != numbers {
            LogProperties::set_open_tabs(root, &numbers);
        }
    }

    /// `ChangesViewContentManager.addIntoCorrectPlace`: after the project's log, before all that has no order of its own.
    pub(super) fn add_console(&mut self) {
        if self.position(VcsTab::Console).is_none() {
            self.tabs.insert(1, VcsTab::Console);
        }
    }

    pub(super) fn selected(&self) -> VcsTab {
        self.selected
    }

    fn position(&self, tab: VcsTab) -> Option<usize> {
        self.tabs.iter().position(|other| *other == tab)
    }

    fn log(&self, tab: VcsTab) -> Option<&LogTab> {
        self.logs.iter().find(|log| VcsTab::FurtherLog(log.number) == tab)
    }

    /// `ContentManagerImpl.doRemoveContent`: the tab before a removed selected one is selected.
    fn remove(&mut self, tab: VcsTab) {
        let Some(index) = self.position(tab) else { return };
        self.tabs.remove(index);
        self.logs.retain(|log| VcsTab::FurtherLog(log.number) != tab);
        if self.selected == tab {
            self.selected = self.tabs[index.saturating_sub(1)];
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
        std::iter::once(&self.log_view).chain(further).chain(self.vcs_tabs.updates.tabs.iter().map(|tab| &tab.view))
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
        match self.vcs_tabs.selected {
            VcsTab::Log => Some(&self.log_view),
            VcsTab::Updates => self.vcs_tabs.updates.selected().map(|tab| &tab.view),
            tab => self.vcs_tabs.log(tab).map(|log| &log.view),
        }
    }

    /// The tab of the log in front, else the project's log.
    pub(crate) fn shown_log(&self) -> &Entity<GitLogView> {
        self.selected_log().unwrap_or(&self.log_view)
    }

    /// The history in the Git tool window's place, if it is selected there.
    pub(super) fn shown_history(&self, cx: &App) -> Option<Entity<FileHistoryView>> {
        let selected = || self.file_histories.read(cx).contents().selected().map(|tab| tab.view.clone());
        (self.vcs_tabs.selected == VcsTab::Histories).then(selected).flatten()
    }

    pub(super) fn select_vcs_tab(&mut self, tab: VcsTab, cx: &mut Context<Self>) {
        if self.vcs_tabs.position(tab).is_none() {
            return;
        }
        self.vcs_tabs.selected = tab;
        for log in &self.vcs_tabs.logs {
            let is_in_front = VcsTab::FurtherLog(log.number) == tab;
            log.view.update(cx, |log, cx| log.set_in_front(is_in_front, cx));
        }
        for (index, update) in self.vcs_tabs.updates.tabs.iter().enumerate() {
            let is_in_front = tab == VcsTab::Updates && index == self.vcs_tabs.updates.selected;
            update.view.update(cx, |log, cx| log.set_in_front(is_in_front, cx));
        }
        cx.notify();
    }

    /// `GitUpdateInfoAsLog.findOrCreateLogUi`: the tab with the commits `start..end` that an update brought, a new one if there is
    /// none, brought to the front if asked.
    pub(crate) fn show_received(&mut self, range: &str, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        let is_of_range = |tab: &Content<GitLogView>| tab.view.read(cx).filters().filters.branch.is_some_and(|branch| branch == [range]);
        let updates = &mut self.vcs_tabs.updates;
        match updates.tabs.iter().position(is_of_range) {
            Some(index) if select => updates.selected = index,
            Some(_) => return,
            None => {
                let (root, data) = (self.root.clone(), self.log_view.read(cx).data().clone());
                let view = cx.new(|cx| GitLogView::of_update(root, data, range.to_owned(), cx));
                let [requests, comparisons, previews] = Self::listen_to_log(&view, window, cx);
                let events = Subscription::join(requests, Subscription::join(comparisons, previews));
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                let title = jolt_ui::date_format::date_time(now.as_secs() as i64).into();
                self.vcs_tabs.updates.push(Content { view, title, pinned: false, _events: events });
                if self.vcs_tabs.position(VcsTab::Updates).is_none() {
                    self.vcs_tabs.tabs.push(VcsTab::Updates);
                }
            }
        }
        if select {
            self.select_vcs_tab(VcsTab::Updates, cx);
            self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
            self.activate(VCS_TOOL_WINDOW, window, cx);
        } else {
            self.select_vcs_tab(self.vcs_tabs.selected, cx);
        }
    }

    /// The histories have their tab, which is selected.
    pub(super) fn select_histories_tab(&mut self, cx: &mut Context<Self>) {
        if self.vcs_tabs.position(VcsTab::Histories).is_none() {
            self.vcs_tabs.tabs.push(VcsTab::Histories);
        }
        self.select_vcs_tab(VcsTab::Histories, cx);
    }

    /// The last history was closed.
    pub(super) fn remove_histories_tab(&mut self, cx: &mut Context<Self>) {
        self.vcs_tabs.remove(VcsTab::Histories);
        self.select_vcs_tab(self.vcs_tabs.selected, cx);
    }

    /// `VcsLogTabsManager.openAnotherToolWindowLogTab`: another tab of the log, in front and with the focus.
    pub(super) fn open_log_tab(&mut self, filters: LogFilters, window: &mut Window, cx: &mut Context<Self>) -> Entity<GitLogView> {
        let number = self.free_log_number(cx);
        LogProperties::of_tab(&self.root, number).forget();
        let view = self.vcs_tabs.add(&self.root, &self.log_view, number, Some(filters), window, cx);
        self.vcs_tabs.keep(&self.root);
        self.select_vcs_tab(VcsTab::FurtherLog(number), cx);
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

    /// Closes tabs; the project's log stays.
    fn close_vcs_tabs(&mut self, closes: impl Fn(VcsTab) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.is_active(VCS_TOOL_WINDOW, window, cx);
        for tab in self.vcs_tabs.tabs.clone().into_iter().filter(|tab| *tab != VcsTab::Log && closes(*tab)) {
            match tab {
                // Which takes its tab away ([`Self::remove_histories_tab`]).
                VcsTab::Histories => self.file_histories.update(cx, |histories, cx| histories.close_all(cx)),
                VcsTab::Updates => {
                    while !self.vcs_tabs.updates.tabs.is_empty() {
                        let source = DiffSource::Log(self.vcs_tabs.updates.remove(0).view.entity_id());
                        self.editors.update(cx, |editors, cx| editors.close_preview(&source, cx));
                    }
                    self.vcs_tabs.updates_are_pinned = false;
                    self.vcs_tabs.remove(tab);
                }
                VcsTab::FurtherLog(number) => {
                    if let Some(source) = self.vcs_tabs.log(tab).map(|log| DiffSource::Log(log.view.entity_id())) {
                        self.editors.update(cx, |editors, cx| editors.close_preview(&source, cx));
                    }
                    self.vcs_tabs.remove(tab);
                    LogProperties::of_tab(&self.root, number).forget();
                }
                VcsTab::Console => {
                    self.vcs_console.tab = None;
                    self.vcs_tabs.remove(tab);
                }
                VcsTab::Log => {}
            }
        }
        self.vcs_tabs.keep(&self.root);
        self.select_vcs_tab(self.vcs_tabs.selected, cx);
        if had_focus {
            cx.defer_in(window, |this, window, cx| this.activate(VCS_TOOL_WINDOW, window, cx));
        }
    }

    fn toggle_vcs_tab_pinned(&mut self, tab: VcsTab, cx: &mut Context<Self>) {
        match tab {
            VcsTab::Histories => self.file_histories.update(cx, |histories, cx| histories.toggle_pinned_tab(cx)),
            VcsTab::Updates => self.vcs_tabs.updates_are_pinned = !self.vcs_tabs.updates_are_pinned,
            VcsTab::Console => self.vcs_console.tab.iter_mut().for_each(|tab| tab.pinned = !tab.pinned),
            tab => {
                let logs = &mut self.vcs_tabs.logs;
                logs.iter_mut().filter(|log| VcsTab::FurtherLog(log.number) == tab).for_each(|log| log.pinned = !log.pinned);
            }
        }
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
        if let Some(index) = self.vcs_tabs.updates.position(log) {
            self.vcs_tabs.updates.selected = index;
            return self.select_vcs_tab(VcsTab::Updates, cx);
        }
        let number = self.vcs_tabs.logs.iter().find(|tab| tab.view == *log).map(|tab| tab.number);
        self.select_vcs_tab(number.map_or(VcsTab::Log, VcsTab::FurtherLog), cx);
    }

    pub(super) fn select_vcs_tab_at(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.vcs_tabs.tabs.get(index) {
            self.select_vcs_tab(*tab, cx);
        }
    }

    /// Runs an action of a tab's menu.
    pub(super) fn perform_on_vcs_tab(&mut self, index: usize, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.vcs_tabs.tabs.get(index).copied() else { return };
        match action {
            "pin" => self.toggle_vcs_tab_pinned(tab, cx),
            "close" => self.close_vcs_tabs(|other| other == tab, window, cx),
            "close-others" => {
                self.close_vcs_tabs(|other| other != tab, window, cx);
                self.select_vcs_tab(tab, cx);
            }
            _ => self.close_vcs_tabs(|_| true, window, cx),
        }
    }

    /// The tabs for the header, and which is selected.
    pub(super) fn vcs_header_tabs(&self, cx: &App) -> (Vec<HeaderTab>, usize) {
        let histories = self.file_histories.read(cx);
        let tab = |tab: &VcsTab| match tab {
            VcsTab::Log => HeaderTab::new(self.log_view.read(cx).display_name().into()),
            VcsTab::Histories => HeaderTab {
                is_closeable: true,
                pinned: Some(histories.is_pinned()),
                group: (histories.contents().tabs.len() > 1).then(|| FileHistories::group_name(cx)),
                ..HeaderTab::new(histories.contents().group_title(&FileHistories::group_name(cx)))
            },
            VcsTab::Updates => {
                let (updates, name) =
                    (&self.vcs_tabs.updates, crate::main_menu::message("messages.VcsBundle", "vcs.update.tab.name", &[], cx));
                HeaderTab {
                    is_closeable: true,
                    pinned: Some(self.vcs_tabs.updates_are_pinned),
                    group: (updates.tabs.len() > 1).then(|| name.clone().into()),
                    ..HeaderTab::new(updates.group_title(&name))
                }
            }
            VcsTab::Console => HeaderTab {
                is_closeable: true,
                pinned: self.vcs_console.tab.as_ref().map(|tab| tab.pinned),
                ..HeaderTab::new(crate::main_menu::message("messages.VcsBundle", "vcs.console.toolwindow.display.name", &[], cx).into())
            },
            VcsTab::FurtherLog(_) => {
                let log = self.vcs_tabs.log(*tab);
                let title = log.map(|log| log.view.read(cx).display_name()).unwrap_or_default();
                let group = Some(crate::main_menu::log_message("vcs.log.tab.name", &[], cx));
                let pinned = log.map(|log| log.pinned);
                HeaderTab { is_closeable: true, pinned, merges_into: group, ..HeaderTab::new(title.into()) }
            }
        };
        let selected = self.vcs_tabs.position(self.vcs_tabs.selected).unwrap_or(0);
        (self.vcs_tabs.tabs.iter().map(tab).collect(), selected)
    }

    /// The header's tabs of the Git tool window (`ContentTabLabel`s).
    pub(super) fn render_vcs_tabs(&self, active: bool, cx: &Context<Self>) -> gpui::Div {
        let (tabs, selected) = self.vcs_header_tabs(cx);
        let several = tabs.len() > 1;
        let render = |(index, header): (usize, HeaderTab)| {
            let tab = self.vcs_tabs.tabs[index];
            let id = match tab {
                VcsTab::Log => "vcs-tab-log".to_owned(),
                VcsTab::FurtherLog(number) => format!("vcs-tab-log-{number}"),
                VcsTab::Console => "vcs-tab-console".to_owned(),
                VcsTab::Updates => "vcs-tab-updates".to_owned(),
                VcsTab::Histories => "vcs-tab-history".to_owned(),
            };
            let has_choices = header.group.is_some();
            let shown = ContentTab::new(SharedString::from(id), header.title).selected(index == selected).active(active).multiple(several);
            let shown = if tab == VcsTab::Log {
                // It can't be closed: the tool window goes, unless there is another tab.
                shown.on_close_click(cx.listener(move |this, event, window, cx| {
                    if this.vcs_tabs.tabs.len() == 1 {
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
            let shown = if tab.is_group() {
                let select =
                    cx.processor(move |this, bounds: gpui::Bounds<Pixels>, window, cx| this.select_group_tab(tab, bounds, window, cx));
                shown.on_click_bounds(select).choices(has_choices)
            } else {
                shown.on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let Some(index) = this.vcs_tabs.position(tab) else { return };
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
        self.vcs_tabs.strip.render(tabs, Some(selected), cx)
    }

    /// `TabbedContentTabLabel.selectContent`: a group's tab, and with several in it their list under it.
    fn select_group_tab(&mut self, tab: VcsTab, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.vcs_tabs.position(tab) else { return };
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

    /// The list of what the tab at `index` stands for, if that is a group.
    pub(super) fn list_of_group(&self, index: usize, cx: &mut App) -> Option<Entity<jolt_ui::list_popup::ListPopup>> {
        match self.vcs_tabs.tabs.get(index)? {
            VcsTab::Updates => Some(self.vcs_tabs.updates.list(cx)),
            VcsTab::Histories => Some(self.file_histories.clone().update(cx, |histories, cx| histories.contents().list(cx))),
            _ => None,
        }
    }

    /// What was `chosen` in that list.
    pub(super) fn select_in_group(&mut self, index: usize, chosen: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.vcs_tabs.tabs.get(index) {
            Some(VcsTab::Updates) if chosen < self.vcs_tabs.updates.tabs.len() => self.vcs_tabs.updates.selected = chosen,
            Some(VcsTab::Histories) => self.file_histories.update(cx, |histories, cx| histories.select(chosen, cx)),
            _ => return,
        }
        self.select_header_tab(VCS_TOOL_WINDOW, index, window, cx);
    }
}
