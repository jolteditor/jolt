// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/history/EditorHistoryManager.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt

use super::Kinds;
use super::*;
use crate::workers;
use jolt_editor::ViewState;
use jolt_settings::ProjectProperties;
use jolt_ui::advanced_settings::{MAX_RECENT_FILES, OPEN_README};
use serde_json::{Value, json};

use crate::files;
type Location = (MachinePathBuf, usize);
const KEY: &str = "editor.workspace";
/// The places kept for the next start.
const KEPT_PLACES: usize = 25;

#[derive(Default)]
pub(super) struct History {
    pub recent: Vec<MachinePathBuf>,
    /// The files last edited, the newest first (`RECENTLY_EDITED`).
    pub changed: Vec<MachinePathBuf>,
    /// How the closed files were looked at last (`HistoryEntry.getState`), the last one closed last.
    pub views: Vec<(MachinePathBuf, ViewState)>,
}
impl History {
    /// Those that are files, or were.
    pub fn files(&self) -> impl Iterator<Item = &MachinePathBuf> {
        self.recent.iter().filter(|path| !super::is_key_of_other(path))
    }

    pub fn visit(&mut self, path: &MachinePath) {
        Self::put_first(&mut self.recent, path);
    }

    pub fn edited(&mut self, path: &MachinePath) {
        Self::put_first(&mut self.changed, path);
    }

    fn put_first(files: &mut Vec<MachinePathBuf>, path: &MachinePath) {
        if files.first().is_some_and(|first| first == path) {
            return;
        }
        files.retain(|p| p != path);
        files.insert(0, path.to_owned());
        files.truncate(MAX_RECENT_FILES.most());
    }
}
fn view(content: &TabContent, cx: &App) -> Option<ViewState> {
    match content {
        TabContent::Editor(editor) => Some(editor.read(cx).saved_view(cx)),
        // As it was left before.
        TabContent::Loading(loading) => serde_json::from_value(loading.view.borrow().clone()).ok(),
        _ => None,
    }
}
fn restore_view(content: &TabContent, state: &Value, cx: &mut App) {
    let ed = match content {
        TabContent::Editor(editor) => editor,
        TabContent::Loading(loading) => return *loading.view.borrow_mut() = state.clone(),
        _ => return,
    };
    ed.update(cx, |ed, cx| {
        if let Ok(view) = serde_json::from_value(state.clone()) {
            ed.restore_view(&view, cx);
        } else if let Ok(view) = serde_json::from_value(state.clone()) {
            // Older workspaces stored the caret's offset and the scroll position.
            ed.restore_viewport(view, cx);
        }
    });
}

/// A file that was loading is looked at as it was before.
pub(super) fn take_view(before: &TabContent, content: &TabContent, cx: &mut App) {
    if let TabContent::Loading(loading) = before
        && !loading.view.borrow().is_null()
    {
        restore_view(content, &loading.view.borrow(), cx);
    }
}

/// The bookmarked lines that earlier versions kept with the open files.
pub(super) fn older_bookmarks(root: &MachinePath) -> Vec<Location> {
    let data = ProjectProperties::get_own(root, KEY).unwrap_or_default();
    serde_json::from_value(data["bookmarks"].clone()).unwrap_or_default()
}

impl EditorArea {
    /// `updateHistoryEntry`: before the tab at `index` closes, keeps how its file is looked at.
    pub(super) fn keep_view(&mut self, index: usize, cx: &App) {
        let Some(tab) = self.tabs.get(index).filter(|tab| tab.is_file()) else { return };
        if let Some(view) = view(&tab.content, cx) {
            let views = &mut self.history.views;
            views.retain(|(path, _)| *path != tab.path);
            views.push((tab.path.clone(), view));
            views.drain(..views.len().saturating_sub(MAX_RECENT_FILES.most()));
        }
    }

    /// `EditorHistoryManager.getState`: shows the file of a tab as it was when it was closed.
    pub(super) fn restore_view(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let view = self.history.views.iter().find(|(path, _)| *path == tab.path).map(|(_, view)| view);
        if let (Some(view), TabContent::Editor(editor)) = (view, &tab.content) {
            editor.update(cx, |editor, cx| editor.restore_view(view, cx));
        }
    }

    pub(crate) fn persist(&self, cx: &App) {
        self.chunk_commit.store();
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| !t.preview && (t.is_file() || matches!(t.content, TabContent::Log(_))))
            .map(|t| {
                if let Some(log) = Self::kept_log(t) {
                    return log;
                }
                let mirrors: Vec<_> = t.mirrors.iter().map(|(n, c)| (n, view(c, cx))).collect();
                json!({
                    "path":t.path, "side":t.side, "pinned":t.pins, "places":t.places,
                    "view":view(&t.content,cx), "mirrors":mirrors,
                })
            })
            .collect();
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.path);
        // Revisions and comparisons are gone with this run (`isPersistedInEditorHistory`).
        let kept: Vec<_> =
            self.history.recent.iter().filter(|path| self.revisions.get(path).is_none() && !super::is_diff_key(path)).collect();
        let back = self.places.back_places().filter(|place| self.revisions.get(&place.path).is_none());
        ProjectProperties::set_own(
            &self.root,
            KEY,
            json!({
                "tabs":tabs, "active":active, "layout":self.groups.layout, "sideTabs":self.groups.tab_limits, "next":self.groups.next,
                "selected":self.groups.selected, "recent":kept, "changed":self.history.changed, "views":self.history.views,
                "back":back.take(KEPT_PLACES).collect::<Vec<_>>(),
            }),
        );
    }
    pub(crate) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = ProjectProperties::get_own(&self.root, KEY) else { return };
        use groups::Layout;
        // Older workspaces stored a Boolean side and a single optional twin.
        self.groups.layout = serde_json::from_value(data["layout"].clone()).unwrap_or_else(|_| Layout::Split {
            id: 1,
            down: data["down"] == true,
            ratio: data["ratio"].as_f64().unwrap_or(0.5) as f32,
            children: Box::new([Layout::Leaf(0), Layout::Leaf(1)]),
        });
        self.groups.next = self.groups.layout.max_id().max(data["next"].as_u64().unwrap_or_default() as usize);
        if let Some(tabs) = data["tabs"].as_array() {
            let mut places = Vec::new();
            for row in tabs {
                let path = row["path"].as_str().map(MachinePathBuf::from).filter(|p| p.is_absolute() && files::exists(p, cx));
                let i = match path {
                    Some(path) => self.open_tab(0, None, path, false, window, cx),
                    None => {
                        let Some(log) = self.restore_log(row, cx) else { continue };
                        log
                    }
                };
                let tab = &mut self.tabs[i];
                tab.side = row["side"].as_u64().map_or(usize::from(row["side"] == true), |n| n as usize);
                if !self.groups.layout.contains(tab.side) {
                    tab.side = self.groups.layout.first()
                }
                restore_view(&tab.content, &row["view"], cx);
                let mut mirrors = row["mirrors"].as_array().cloned().unwrap_or_default();
                if !row["twin"].is_null() {
                    mirrors.push(json!([usize::from(tab.side == 0), row["twin"]]))
                }
                for pair in mirrors {
                    let Some(n) = pair[0].as_u64().map(|n| n as usize) else { continue };
                    if self.groups.layout.contains(n) {
                        tab.mirror(n, window, cx);
                        if let Some(other) = tab.mirrors.get(&n) {
                            restore_view(other, &pair[1], cx)
                        }
                    }
                }
                // Earlier versions had one order, and pinned a file in all groups.
                let in_all = (row["pinned"] == true).then(|| std::iter::once(tab.side).chain(tab.mirrors.keys().copied()).collect());
                tab.pins = in_all.or_else(|| serde_json::from_value(row["pinned"].clone()).ok()).unwrap_or_default();
                places.push((tab.path.clone(), row["places"].clone()));
            }
            // Each that opened moved the others.
            for (path, places) in places {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) {
                    tab.places = serde_json::from_value(places).unwrap_or_default();
                }
            }
        }
        self.groups.tab_limits = serde_json::from_value(data["sideTabs"].clone()).unwrap_or_default();
        self.groups.selected = serde_json::from_value(data["selected"].clone()).unwrap_or_default();
        if let Some(old) = data["selected"].as_array() {
            for (n, path) in old.iter().enumerate() {
                if let Some(path) = path.as_str() {
                    self.groups.selected.insert(n, path.into());
                }
            }
        }
        self.normalize_groups();
        self.history.recent = serde_json::from_value(data["recent"].clone()).unwrap_or_default();
        self.history.changed = serde_json::from_value(data["changed"].clone()).unwrap_or_default();
        self.history.views = serde_json::from_value(data["views"].clone()).unwrap_or_default();
        self.places.restore(serde_json::from_value(data["back"].clone()).unwrap_or_default());
        if !self.tabs.is_empty() {
            let active = self.tabs.iter().position(|t| t.path.as_os_str().to_str() == data["active"].as_str());
            let first = || self.members(self.tabs[0].side, cx).first().copied();
            let i = active.or_else(first).unwrap_or(0);
            self.activate(i, window, cx);
        }
    }

    /// `findAndOpenReadmeIfNeeded`: a project that opens for the first time shows its README, if it has no open file.
    pub(crate) fn open_readme_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // `runOnceForProject`'s key for "ShowReadmeOnStart".
        const LOOKED: &str = "RunOnceActivity.ShowReadmeOnStart";
        let is_empty = self.tabs.is_empty() && self.groups.floating.is_empty();
        if !is_empty || !OPEN_README.is_on() || ProjectProperties::get_own(&self.root, LOOKED).is_some() {
            return;
        }
        ProjectProperties::set_own(&self.root, LOOKED, json!(true));
        let mut names = [".github/README.md", "README.md", "docs/README.md"].map(String::from).to_vec();
        if cfg!(target_os = "linux") {
            names.extend(names.clone().iter().map(|name| name.to_lowercase()));
        }
        let names: Vec<MachinePathBuf> = names.iter().map(|name| self.root.join(name)).collect();
        let kinds = Kinds::read(&self.root, names.clone(), cx);
        workers::detach(workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            // Something else may be open by now.
            let is_empty = this.tabs.is_empty() && this.groups.floating.is_empty();
            if let Some(readme) = names.into_iter().find(|path| kinds.exists(path)).filter(|path| is_empty && kinds.is_file(path)) {
                this.open_at_path(readme, OpenMode::Focus, window, cx);
            }
        }));
    }

    /// `OpenFileDescriptor.navigate`: opens the file, the caret at a line's start.
    pub(super) fn jump(&mut self, path: MachinePathBuf, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_file(&path, cx) {
            return;
        }
        self.remember(cx);
        self.open_at_path(path.clone(), OpenMode::Focus, window, cx);
        if let Some(line) = line {
            self.go_to_line(&path, line, 0, window, cx);
        }
    }
    /// Whether Recent Files lists what the tab of `path` shows, or showed: a file that still exists, or a comparison or log that
    /// is open (`isAllowedInRecentFilesModel`; `DefaultVcsLogFile` ends with its tab).
    fn is_listed(&self, path: &MachinePath, cx: &App) -> bool {
        self.has_file(path, cx) || self.tabs.iter().any(|tab| tab.path == path)
    }

    /// The files of Recent Files, or of the Switcher: the open ones, the last looked at first (`RecentlySelectedEditorListener`).
    pub(crate) fn switcher_items(&self, recent: bool, cx: &App) -> crate::switcher::Items {
        let open: Vec<&MachinePathBuf> = self.tabs.iter().map(|tab| &tab.path).collect();
        let item = |path: &MachinePathBuf| self.recent_file(path, cx);
        let history = self.history.recent.iter().filter(|path| if recent { self.is_listed(path, cx) } else { open.contains(path) });
        let missing = open.iter().copied().filter(|path| !self.history.recent.contains(path));
        let mut files: Vec<_> = history.chain(missing).map(item).collect();
        if !recent && files.len() < 2 {
            // Too few tabs to switch between: the files that were open too.
            files = self.history.recent.iter().filter(|path| self.is_listed(path, cx)).map(item).collect();
        }
        let current = self.active.and_then(|index| self.tabs.get(index)).map(|tab| tab.path.clone());
        crate::switcher::Items {
            files,
            edited: self.history.changed.iter().filter(|path| files::is_file(path, cx)).map(item).collect(),
            tools: Vec::new(),
            current,
        }
    }

    fn recent_file(&self, path: &MachinePathBuf, cx: &App) -> crate::switcher::FileItem {
        if let Some(tab) = self.tabs.iter().find(|tab| tab.path == *path && !tab.has_file()) {
            return crate::switcher::FileItem {
                path: path.clone(),
                place: None,
                name: tab.name.clone(),
                folder: String::new(),
                icon: tab.icon,
                color: None,
                background: None,
                has_problems: false,
            };
        }
        let revision = self.revisions.get(path);
        let name = || path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        crate::switcher::FileItem {
            name: revision.map_or_else(name, |revision| revision.name()).into(),
            place: Some(revision.map_or(path.as_path(), |revision| MachinePath::new(revision.path())).to_owned()),
            folder: String::new(),
            icon: crate::project_view::file_icon_for(path),
            color: crate::file_statuses::FileStatuses::color(path, cx),
            background: (revision.is_none() && self.is_path_non_project(path)).then(|| crate::project_view::non_project_color(cx)),
            has_problems: crate::problem_files::ProblemFiles::contains(path, cx),
            path: path.clone(),
        }
    }

    /// The files that were open, the last one first, and the logs that are (`EditorHistoryManager.fileList`).
    pub(crate) fn recent_files(&self, cx: &App) -> Vec<crate::switcher::FileItem> {
        self.history
            .recent
            .iter()
            .filter(|path| self.is_listed(path, cx) && !super::is_diff_key(path))
            .map(|path| self.recent_file(path, cx))
            .collect()
    }

    /// Opens what was chosen in Recent Files (`navigate`).
    pub(crate) fn open_from_switcher(
        &mut self,
        paths: Vec<MachinePathBuf>,
        open: crate::switcher::OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::switcher::OpenIn;
        self.remember(cx);
        if open == OpenIn::RightSplit && paths.iter().any(|path| self.has_file(path, cx)) {
            return self.open_all_in_right_split(paths.into_iter().filter(|path| self.has_file(path, cx)).collect(), window, cx);
        }
        for path in paths.into_iter() {
            if self.has_file(&path, cx) {
                // `openEditorForFile` turns `reuseNotModifiedTabs` off meanwhile.
                let before = match self.before_opening(self.side(), &path, window, cx) {
                    opening::BeforeOpening::Reused(selected) => opening::BeforeOpening::Selected(Some(selected)),
                    before => before,
                };
                self.open_at(path, OpenMode::Focus, before, window, cx);
            } else if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
                self.show_tab(index, window, cx);
            } else {
                continue;
            }
            if let Some(index) = self.active.filter(|_| open == OpenIn::NewWindow) {
                self.detach(index, None, window, cx);
            }
        }
    }

    /// `SwitcherPanel.closeTabOrToolWindow`: takes the file off the recent ones and closes its tabs.
    pub(crate) fn close_recent(&mut self, path: &MachinePath, edited: bool, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            let count = (self.tabs.len(), self.tabs[index].mirrors.len());
            self.close_tab(index, window, cx);
            let left = self.tabs.get(index).map_or(0, |tab| tab.mirrors.len());
            if count == (self.tabs.len(), left) {
                break;
            }
        }
        let files = if edited { &mut self.history.changed } else { &mut self.history.recent };
        files.retain(|other| other != path);
        self.persist(cx);
        cx.notify();
    }

    pub(crate) fn navigation_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.go_to_bookmark_action(id, window, cx) {
            return true;
        }
        match id {
            "ReopenClosedTab" => self.reopen_closed(window, cx),
            "Back" | "Forward" => self.go_to_place(id == "Back", window, cx),
            "JumpToLastChange" | "JumpToNextChange" => self.go_to_edit(id == "JumpToNextChange", window, cx),
            "BookmarkOpenTabs" => {
                let files: Vec<_> = self.tabs.iter().filter(|tab| tab.is_file()).map(|tab| tab.path.clone()).collect();
                if !files.is_empty() {
                    crate::bookmarks::bookmark_open_tabs(&self.bookmarks, files, window, cx);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visits_are_bounded_unique_and_most_recent_first() {
        let mut history = History::default();
        let most = MAX_RECENT_FILES.most();
        for i in 0..=most {
            history.visit(MachinePath::new(&i.to_string()));
        }
        history.visit(MachinePath::new("1"));
        assert_eq!(history.recent.len(), most);
        assert_eq!(history.recent[0], MachinePath::new("1"));
        assert!(!history.recent.contains(&MachinePathBuf::from("0")));
        assert_eq!(history.recent.iter().filter(|p| p.as_path() == MachinePath::new("1")).count(), 1);
    }
}
