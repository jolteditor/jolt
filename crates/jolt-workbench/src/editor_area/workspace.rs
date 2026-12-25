// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/history/EditorHistoryManager.kt
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ToggleBookmarkAction.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt

use super::*;
use jolt_editor::ViewState;
use jolt_settings::ProjectProperties;
use jolt_ui::list_popup::{ListEntry, ListItem};
use serde_json::{Value, json};
type Location = (PathBuf, usize);
const KEY: &str = "editor.workspace";
const RECENT_FILES: usize = 50;
/// The places kept for the next start.
const KEPT_PLACES: usize = 25;

#[derive(Default)]
pub(super) struct History {
    pub recent: Vec<PathBuf>,
    /// The files last edited, the newest first (`RECENTLY_EDITED`).
    pub changed: Vec<PathBuf>,
    pub bookmarks: Vec<Location>,
    /// How the closed files were looked at last (`HistoryEntry.getState`), the last one closed last.
    pub views: Vec<(PathBuf, ViewState)>,
}
impl History {
    pub fn visit(&mut self, path: &Path) {
        Self::put_first(&mut self.recent, path);
    }

    pub fn edited(&mut self, path: &Path) {
        Self::put_first(&mut self.changed, path);
    }

    fn put_first(files: &mut Vec<PathBuf>, path: &Path) {
        if files.first().is_some_and(|first| first == path) {
            return;
        }
        files.retain(|p| p != path);
        files.insert(0, path.to_owned());
        files.truncate(RECENT_FILES);
    }
}
fn view(content: &TabContent, cx: &App) -> Option<ViewState> {
    if let TabContent::Editor(ed) = content { Some(ed.read(cx).saved_view(cx)) } else { None }
}
fn restore_view(content: &TabContent, state: &Value, cx: &mut App) {
    let TabContent::Editor(ed) = content else { return };
    ed.update(cx, |ed, cx| {
        if let Ok(view) = serde_json::from_value(state.clone()) {
            ed.restore_view(&view, cx);
        } else if let Ok(view) = serde_json::from_value(state.clone()) {
            // Older workspaces stored the caret's offset and the scroll position.
            ed.restore_viewport(view, cx);
        }
    });
}
impl EditorArea {
    /// `updateHistoryEntry`: before the tab at `index` closes, keeps how its file is looked at.
    pub(super) fn keep_view(&mut self, index: usize, cx: &App) {
        let Some(tab) = self.tabs.get(index).filter(|tab| !tab.is_diff()) else { return };
        if let Some(view) = view(&tab.content, cx) {
            let views = &mut self.history.views;
            views.retain(|(path, _)| *path != tab.path);
            views.push((tab.path.clone(), view));
            views.drain(..views.len().saturating_sub(RECENT_FILES));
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
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| !t.preview && !t.is_diff())
            .map(|t| {
                let mirrors: Vec<_> = t.mirrors.iter().map(|(n, c)| (n, view(c, cx))).collect();
                json!({
                    "path":t.path, "side":t.side, "pinned":t.pinned,
                    "view":view(&t.content,cx), "mirrors":mirrors,
                })
            })
            .collect();
        let active = self.active.and_then(|i| self.tabs.get(i)).map(|t| &t.path);
        ProjectProperties::set(
            &self.root,
            KEY,
            json!({
                "tabs":tabs, "active":active, "layout":self.groups.layout, "sideTabs":self.groups.tab_limits, "next":self.groups.next,
                "selected":self.groups.selected, "recent":self.history.recent, "changed":self.history.changed, "bookmarks":self.history.bookmarks, "views":self.history.views,
                "back":self.places.back_places().take(KEPT_PLACES).collect::<Vec<_>>(),
                "closed":self.closed.iter().rev().take(RECENT_FILES).collect::<Vec<_>>(),
            }),
        );
    }
    pub(crate) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(data) = ProjectProperties::get(&self.root, KEY) else { return };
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
            for row in tabs {
                let Some(path) = row["path"].as_str().map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) else { continue };
                let i = self.open_tab(0, None, path, false, window, cx);
                let tab = &mut self.tabs[i];
                tab.side = row["side"].as_u64().map_or(usize::from(row["side"] == true), |n| n as usize);
                if !self.groups.layout.contains(tab.side) {
                    tab.side = self.groups.layout.first()
                }
                tab.pinned = row["pinned"] == true;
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
        self.history.bookmarks = serde_json::from_value(data["bookmarks"].clone()).unwrap_or_default();
        self.history.views = serde_json::from_value(data["views"].clone()).unwrap_or_default();
        self.places.restore(serde_json::from_value(data["back"].clone()).unwrap_or_default());
        self.closed = data["closed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                if let Some(path) = v.as_str() {
                    Some(ClosedTab { path: path.into(), index: usize::MAX, ..Default::default() })
                } else {
                    serde_json::from_value(v.clone()).ok()
                }
            })
            .collect();
        self.closed.reverse();
        if !self.tabs.is_empty() {
            let i = self.tabs.iter().position(|t| t.path.to_str() == data["active"].as_str()).unwrap_or(0);
            self.activate(i, window, cx);
        }
    }

    fn jump(&mut self, path: PathBuf, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if !path.is_file() {
            return;
        }
        self.remember(cx);
        self.open_at_path(path, OpenMode::Focus, window, cx);
        if let Some(line) = line
            && let Some(TabContent::Editor(ed)) = self.active.map(|i| &self.tabs[i].content)
        {
            ed.update(cx, |ed, cx| {
                let doc = ed.document();
                let offset = doc.char_index(line.min(doc.line_count() - 1), 0);
                ed.select_range(offset, offset, cx);
            });
        }
    }
    pub(crate) fn has_any_bookmarks(&self) -> bool {
        !self.history.bookmarks.is_empty()
    }

    /// Whether the file has bookmarks.
    pub(crate) fn has_bookmarks(&self, path: &Path) -> bool {
        self.history.bookmarks.iter().any(|(marked, _)| marked == path)
    }

    pub(super) fn toggle_bookmark(&mut self, loc: Location, cx: &mut Context<Self>) {
        let marks = &mut self.history.bookmarks;
        if let Some(i) = marks.iter().position(|x| x == &loc) {
            marks.remove(i);
        } else {
            marks.push(loc);
        }
        self.persist(cx);
        cx.notify();
    }

    /// The files of Recent Files, or of the Switcher: the open ones, the last looked at first.
    pub(crate) fn switcher_items(
        &self,
        recent: bool,
        problems: &std::collections::BTreeMap<PathBuf, Vec<jolt_lsp::types::Diagnostic>>,
        cx: &App,
    ) -> crate::switcher::Items {
        use crate::switcher::FileItem;
        let open: Vec<&PathBuf> = self.tabs.iter().filter(|tab| !tab.is_diff()).map(|tab| &tab.path).collect();
        let item = |path: &PathBuf| FileItem { has_problems: problems.contains_key(path), ..self.recent_file(path, cx) };
        let history = self.history.recent.iter().filter(|path| if recent { path.is_file() } else { open.contains(path) });
        let missing = open.iter().copied().filter(|path| !self.history.recent.contains(path));
        let mut files: Vec<_> = history.chain(missing).map(item).collect();
        if !recent && files.len() < 2 {
            // Too few tabs to switch between: the files that were open too.
            files = self.history.recent.iter().filter(|path| path.is_file()).map(item).collect();
        }
        let current = self.active.and_then(|index| self.tabs.get(index)).filter(|tab| !tab.is_diff()).map(|tab| tab.path.clone());
        crate::switcher::Items {
            files,
            edited: self.history.changed.iter().filter(|path| path.is_file()).map(item).collect(),
            tools: Vec::new(),
            current,
        }
    }

    fn recent_file(&self, path: &PathBuf, cx: &App) -> crate::switcher::FileItem {
        let theme = cx.theme();
        crate::switcher::FileItem {
            name: path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned().into(),
            folder: String::new(),
            icon: crate::project_view::file_icon_for(path),
            color: crate::commit_view::FileStatuses::of(path, cx).map(|status| crate::commit_view::status_color(status, theme)),
            background: self.is_path_non_project(path).then(|| crate::project_view::non_project_color(cx)),
            has_problems: false,
            path: path.clone(),
        }
    }

    /// The files that were open, the last one first (`EditorHistoryManager.fileList`).
    pub(crate) fn recent_files(&self, cx: &App) -> Vec<crate::switcher::FileItem> {
        self.history.recent.iter().filter(|path| path.is_file()).map(|path| self.recent_file(path, cx)).collect()
    }

    /// Opens what was chosen in Recent Files (`navigate`).
    pub(crate) fn open_from_switcher(
        &mut self,
        paths: Vec<PathBuf>,
        open: crate::switcher::OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::switcher::OpenIn;
        self.remember(cx);
        if open == OpenIn::RightSplit {
            return self.open_all_in_right_split(paths, window, cx);
        }
        for path in paths.into_iter().filter(|path| path.is_file()) {
            self.open_at_path(path, OpenMode::Focus, window, cx);
            if let Some(index) = self.active.filter(|_| open == OpenIn::NewWindow) {
                self.detach(index, None, window, cx);
            }
        }
    }

    /// `SwitcherPanel.closeTabOrToolWindow`: takes the file off the recent ones and closes its tabs.
    pub(crate) fn close_recent(&mut self, path: &Path, edited: bool, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(index) = self.tabs.iter().position(|tab| tab.path == path && !tab.is_diff()) {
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
        let here = self.active.and_then(|i| {
            let t = &self.tabs[i];
            let TabContent::Editor(ed) = &t.content else { return None };
            Some((t.path.clone(), ed.read(cx).caret().line))
        });
        let mut targets: Vec<(PathBuf, Option<usize>)> = vec![];
        let title = match id {
            "ReopenClosedTab" => {
                self.reopen_closed(window, cx);
                return true;
            }
            "Back" | "Forward" => {
                self.go_to_place(id == "Back", window, cx);
                return true;
            }
            "JumpToLastChange" | "JumpToNextChange" => {
                self.go_to_edit(id == "JumpToNextChange", window, cx);
                return true;
            }
            "ToggleBookmark" => {
                if let Some(loc) = here {
                    self.toggle_bookmark(loc, cx);
                }
                return true;
            }
            "ShowBookmarks" | "GotoNextBookmark" | "GotoPreviousBookmark" | "GotoNextBookmarkInEditor" | "GotoPreviousBookmarkInEditor" => {
                let mut marks = self.history.bookmarks.clone();
                marks.retain(|(p, _)| p.is_file() && (!id.ends_with("InEditor") || here.as_ref().is_some_and(|(path, _)| p == path)));
                if id != "ShowBookmarks" {
                    marks.sort();
                    let previous = id.contains("Previous");
                    if previous {
                        marks.reverse();
                    }
                    if let Some((p, line)) = marks
                        .iter()
                        .find(|m| here.as_ref().is_none_or(|current| if previous { *m < current } else { *m > current }))
                        .or(marks.first())
                    {
                        self.jump(p.clone(), Some(*line), window, cx);
                    }
                    return true;
                }
                targets.extend(marks.into_iter().map(|(p, n)| (p, Some(n))));
                "Bookmarks"
            }
            _ => return false,
        };
        let mut entries: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(i, (p, n))| {
                let name = p.strip_prefix(&self.root).unwrap_or(p).display().to_string();
                let label = match n {
                    None => name,
                    Some(n) => format!("{name}:{}", n + 1),
                };
                ListEntry::Item(ListItem::new(i.to_string(), label))
            })
            .collect();
        if entries.is_empty() {
            entries.push(ListEntry::Item(ListItem::new("empty", "Nothing to show").enabled(false)))
        }
        let size = window.viewport_size();
        let pos = point(size.width / 2., size.height / 2.);
        ContextMenu::show_list(
            self,
            |a| &mut a.context_menu,
            Some(title.into()),
            entries,
            pos,
            move |a, id, window, cx| {
                if let Ok(i) = id.parse::<usize>()
                    && let Some((path, pos)) = targets.get(i)
                {
                    a.jump(path.clone(), *pos, window, cx);
                }
            },
            window,
            cx,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visits_are_bounded_unique_and_most_recent_first() {
        let mut history = History::default();
        for i in 0..=RECENT_FILES {
            history.visit(Path::new(&i.to_string()));
        }
        history.visit(Path::new("1"));
        assert_eq!(history.recent.len(), RECENT_FILES);
        assert_eq!(history.recent[0], Path::new("1"));
        assert!(!history.recent.contains(&PathBuf::from("0")));
        assert_eq!(history.recent.iter().filter(|p| p.as_path() == Path::new("1")).count(), 1);
    }
}
