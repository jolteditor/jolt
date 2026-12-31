// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/editor/DefaultVcsLogFile.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/editor/VcsLogEditor.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogTabsManager.kt

//! Tabs of the Git log beside those of the files.

use jolt_settings::LogProperties;
use serde_json::{Value, json};

use super::*;
use crate::log_data::LogData;
use crate::log_view::{GitLogView, LogFilters, LogRequest};
use crate::nav_bar::LogItem;

/// `VcsLogFileType`'s icon (`AllIcons.Vcs.Branch`).
const LOG_ICON: &str = "expui/general/vcs.svg";

/// A tab of the log (`DefaultVcsLogFile`), which shows in one group only.
pub(super) struct EditorLog {
    /// Its number among all tabs of the log, by which its filters and its look are kept.
    number: u64,
    pub view: Entity<GitLogView>,
    /// Whether it was in front when it was last told so.
    was_in_front: std::cell::Cell<Option<bool>>,
    _renamed: gpui::Subscription,
}

impl EditorLog {
    /// Forgets how the log looks, as its tab was closed (`installFilesListener`).
    pub fn forget(&self, root: &MachinePath) {
        LogProperties::of_tab(root, self.number).forget();
    }
}

/// The path of the tab of a log: no file has it.
fn log_key(number: u64) -> MachinePathBuf {
    MachinePathBuf::from(format!("log:{number}"))
}

impl EditorTab {
    fn log(&self) -> Option<&EditorLog> {
        match &self.content {
            TabContent::Log(log) => Some(log),
            _ => None,
        }
    }

    /// `FORBID_TAB_SPLIT`: whether it can't be in two groups.
    pub(super) fn is_single(&self) -> bool {
        !self.has_file()
    }
}

impl EditorArea {
    /// What the tabs of the log show.
    pub(crate) fn set_log(&mut self, data: Entity<LogData>) {
        self.log = Some(data);
    }

    fn editor_logs(&self) -> impl Iterator<Item = &EditorLog> {
        self.tabs.iter().filter_map(EditorTab::log)
    }

    /// The logs in tabs here.
    pub(crate) fn logs(&self) -> impl Iterator<Item = &Entity<GitLogView>> {
        self.editor_logs().map(|log| &log.view)
    }

    /// Selects the tab of a log, if it has one here.
    pub(crate) fn select_log(&mut self, log: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.tabs.iter().position(|tab| tab.log().is_some_and(|other| other.view == *log)) else { return false };
        self.show_tab(index, window, cx);
        true
    }

    /// The window that the log's tab was moved to.
    pub(crate) fn own_window_of(&self, log: &Entity<GitLogView>) -> Option<gpui::AnyWindowHandle> {
        let tab = self.tabs.iter().find(|tab| tab.log().is_some_and(|other| other.view == *log))?;
        self.groups.floating.get(&tab.side).copied()
    }

    /// The log in the selected tab, as the navigation bar shows it.
    pub(crate) fn active_log(&self) -> Option<LogItem> {
        let tab = self.tabs.get(self.active?).filter(|tab| tab.log().is_some())?;
        Some(LogItem { path: tab.path.clone(), name: tab.name.clone(), icon: tab.icon })
    }

    pub(crate) fn log_numbers(&self) -> impl Iterator<Item = u64> {
        self.editor_logs().map(|log| log.number)
    }

    /// `openAnotherEditorLogTab`: another tab of the log, which gets the focus.
    pub(crate) fn open_log(&mut self, number: u64, filters: LogFilters, window: &mut Window, cx: &mut Context<Self>) {
        LogProperties::of_tab(&self.root, number).forget();
        let active = self.active;
        let Some(index) = self.add_log(number, Some(filters), self.side(), active, cx) else { return };
        self.normalize_groups();
        self.activate(index, window, cx);
    }

    /// `VcsLogEditor` in a new tab after the one at `active`: the log filtered by `filters`, or as when it was last open.
    fn add_log(
        &mut self,
        number: u64,
        filters: Option<LogFilters>,
        side: usize,
        active: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let (root, data) = (self.root.clone(), self.log.clone()?);
        let view = cx.new(|cx| GitLogView::in_tab(root, data, number, filters, cx).in_editor(cx));
        // `VcsLogEditorUtil.updateTabName`.
        let renamed = cx.subscribe(&view, |this, view, request: &LogRequest, cx| {
            if matches!(request, LogRequest::DisplayNameChanged) {
                let tab = this.tabs.iter_mut().find(|tab| tab.log().is_some_and(|log| log.view == view));
                tab.into_iter().for_each(|tab| tab.name = view.read(cx).display_name().into());
                cx.notify();
            }
        });
        let name = view.read(cx).display_name().into();
        cx.emit(EditorAreaEvent::LogOpened(view.clone()));
        let content = TabContent::Log(EditorLog { number, view, was_in_front: Default::default(), _renamed: renamed });
        let place = self.place_after(active, side, cx);
        let index = self.add_tab(side, active, log_key(number), false, place, move |_| content);
        (self.tabs[index].name, self.tabs[index].icon) = (name, LOG_ICON);
        Some(index)
    }

    /// How the tab of a log is kept for the next time that the project is opened.
    pub(super) fn kept_log(tab: &EditorTab) -> Option<Value> {
        Some(json!({ "log": tab.log()?.number, "side": tab.side, "pinned": tab.pins, "places": tab.places }))
    }

    /// Opens the tab of a log again, by what [`Self::kept_log`] kept, if it is one.
    pub(super) fn restore_log(&mut self, row: &Value, cx: &mut Context<Self>) -> Option<usize> {
        let number = row["log"].as_u64()?;
        let is_unfiltered = |log: &EditorLog| log.view.read(cx).filters().is_empty();
        let has_unfiltered = self.editor_logs().any(is_unfiltered);
        let properties = LogProperties::of_tab(&self.root, number);
        // `closeTabsWithoutFilters`: one of those is enough.
        if has_unfiltered && LogFilters::kept(&properties, cx).is_empty() {
            properties.forget();
            return None;
        }
        self.add_log(number, None, 0, None, cx)
    }

    /// The logs in front show what was read since they last were; the others wait (`VcsLogUiEx.setValid`).
    pub(super) fn update_logs_in_front(&self, cx: &mut Context<Self>) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let Some(log) = tab.log() else { continue };
            let is_in_front = self.selected(tab.side) == Some(index);
            // Reading the view here would make this window its current one, though another may show it.
            if log.was_in_front.replace(Some(is_in_front)) != Some(is_in_front) {
                let view = log.view.clone();
                cx.defer(move |cx| view.update(cx, |view, cx| view.set_in_front(is_in_front, cx)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use jolt_vcs_log::Filters;

    use super::*;
    use crate::change_diff::{ChangeRequest, Revision};

    /// The tabs with their titles, the selected one in brackets.
    fn tabs(area: &EditorArea, cx: &App) -> String {
        let title = |index| match area.active == Some(index) {
            true => format!("[{}]", area.tab_title(index, cx)),
            false => area.tab_title(index, cx).to_string(),
        };
        area.members(0, cx).into_iter().map(title).collect::<Vec<_>>().join(" | ")
    }

    /// The rows of Recent Files, and of the Switcher.
    fn recent(area: &EditorArea, cx: &App) -> [String; 2] {
        [true, false].map(|recent| {
            let names = area.switcher_items(recent, cx).files.into_iter().map(|file| file.name.to_string());
            names.collect::<Vec<_>>().join(" | ")
        })
    }

    /// A log's tab has no file on the disk, and its comparison's goes with it.
    #[gpui::test]
    fn a_log_is_no_file(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
            crate::test_support::load_groups(cx);
        });
        let data = cx.new(|cx| LogData::new(root.clone().into(), cx));
        let area = cx.add_window(|_, cx| {
            let mut area = EditorArea::new(root.clone().into(), cx);
            area.set_log(data);
            area
        });
        let checks = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            area.open_at_path(root.join("a.txt").into(), OpenMode::Focus, window, cx);
            area.open_log(1, LogFilters::default(), window, cx);
            let menu = |index: usize, cx: &App| {
                let entries =
                    crate::context_menus::editor_tab_menu(&area.tab_context(index, FileInfo::default(), cx).expect("the tab"), cx);
                let items = entries.into_iter().filter_map(|entry| match entry {
                    jolt_ui::popup_menu::MenuEntry::Item(item) => Some(item.id.to_string()),
                    _ => None,
                });
                items.collect::<Vec<_>>()
            };
            let of_files = ["RenameFile", "OverrideFileTypeAction", "SplitVertically"];
            let shown = |index: usize, cx: &App| {
                of_files.into_iter().filter(|id| menu(index, cx).iter().any(|item| item == id)).collect::<Vec<_>>()
            };
            assert_eq!((shown(0, cx), shown(1, cx)), (of_files.to_vec(), vec![]));
            assert!(menu(1, cx).contains(&"CloseAllUnmodifiedEditors".to_owned()));

            let source = DiffSource::Log(area.logs().next().expect("the log").entity_id());
            let change = crate::change_diff::ChangeRequest::unversioned(MachinePath::new(&root), MachinePath::new(&root.join("a.txt")));
            area.show_change_diff(vec![change], 0, source, window, cx);
        };
        area.update(cx, checks).expect("the window");
        cx.run_until_parked();
        let close = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            assert_eq!(area.tabs.iter().filter(|tab| tab.is_diff()).count(), 1);
            assert_eq!(recent(area, cx), ["Repository Diff: a.txt | Log | a.txt"; 2]);
            // The widget with the file's name leaves comparisons out (`EditorHistoryManager`).
            assert_eq!(area.recent_files(cx).len(), 2);
            area.open_from_switcher(vec![log_key(1)], crate::switcher::OpenIn::RightSplit, window, cx);
            assert_eq!(recent(area, cx), ["Log | Repository Diff: a.txt | a.txt"; 2]);
            let log = area.tabs.iter().position(|tab| tab.log().is_some()).expect("the log");
            area.tab_action("CloseAllReadonly", log, window, cx);
            assert_eq!(tabs(area, cx), "[a.txt]");
            assert_eq!(recent(area, cx), ["a.txt"; 2]);
        };
        area.update(cx, close).expect("the window");
    }

    /// A comparison whose revisions can't be read says so in its tab, which is no file's, until another shows there.
    #[gpui::test]
    fn a_comparison_that_cannot_be_loaded(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
        });
        let area = cx.add_window(|_, cx| EditorArea::new(root.clone().into(), cx));
        let mut show = |revision: Revision| {
            let request = ChangeRequest {
                after: Some((revision, root.join("a.txt").into())),
                ..ChangeRequest::unversioned(MachinePath::new(&root), MachinePath::new("a.txt"))
            };
            let show = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
                area.show_change_diff(vec![request], 0, DiffSource::Changes, window, cx);
            };
            area.update(cx, show).expect("the window");
            cx.run_until_parked();
            let state = |area: &mut EditorArea, _: &mut Window, _: &mut Context<EditorArea>| {
                area.tabs.iter().map(|tab| (tab.is_diff(), tab.has_file())).collect::<Vec<_>>()
            };
            area.update(cx, state).expect("the window")
        };
        assert_eq!(show(Revision::Commit("0123456789012345678901234567890123456789".into())), [(false, false)]);
        assert_eq!(show(Revision::Local), [(true, false)]);
    }

    #[gpui::test]
    fn logs_in_tabs_come_back_with_their_filters(cx: &mut TestAppContext) {
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
        });
        let data = cx.new(|cx| LogData::new(root.clone().into(), cx));
        let mut new_area = || {
            let (root, data) = (root.clone(), data.clone());
            cx.add_window(move |_, cx| {
                let mut area = EditorArea::new(root.into(), cx);
                area.set_log(data);
                area
            })
        };
        let (area, again) = (new_area(), new_area());
        let of_branch = |name: &str| LogFilters {
            filters: Filters { branch: Some(vec![name.to_owned()]), ..Default::default() },
            ..Default::default()
        };
        let open = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            area.open_at_path(root.join("a.txt").into(), OpenMode::Focus, window, cx);
            area.open_log(1, of_branch("main"), window, cx);
            area.open_log(2, LogFilters::default(), window, cx);
            area.open_log(5, LogFilters::default(), window, cx);
            area.tab_action("PinActiveEditorTab", 1, window, cx);
            assert_eq!(tabs(area, cx), "Log: main | a.txt | Log | [Log]");
            assert!(area.tab_context(1, FileInfo::default(), cx).is_some_and(|tab| tab.tabs.enabled("SplitVertically") == Some(false)));
            assert!(area.active_path().is_none());
            assert_eq!(recent(area, cx), ["Log | Log | Log: main | a.txt"; 2]);
            assert_eq!(area.file_title(true, cx).as_deref(), Some("Log"));
            area.persist(cx);
        };
        area.update(cx, open).expect("the window");
        // Another start of Jolt: one log without filters is enough, and the selected one is gone.
        again.update(cx, |area, window, cx| area.restore(window, cx)).expect("the window");
        cx.run_until_parked();
        let restored = again.update(cx, |area, window, cx| {
            assert_eq!(recent(area, cx), ["Log: main | Log | a.txt"; 2]);
            let shown = (tabs(area, cx), area.log_numbers().collect::<Vec<_>>(), area.tabs[1].pinned_in(0));
            // A changed filter gives its tab another name, and a closed tab is forgotten.
            let log = area.logs().next().expect("the log").clone();
            log.update(cx, |log, cx| log.clear_filters(cx));
            area.close_tab(2, window, cx);
            shown
        });
        assert_eq!(restored.expect("the window"), ("[Log: main] | a.txt | Log".to_owned(), vec![1, 2], true));
        let after = again.update(cx, |area, _, cx| tabs(area, cx));
        assert_eq!(after.expect("the window"), "[Log] | a.txt");
        assert!(LogProperties::of_tab(MachinePath::new(&root), 2).texts("FILTERS.branch").is_none());
    }
}
