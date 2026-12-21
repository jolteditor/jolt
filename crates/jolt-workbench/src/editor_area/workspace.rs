// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorsSplitters.kt
// - platform/platform-impl/src/com/intellij/ide/actions/RecentLocationsAction.java
// - platform/bookmarks/src/com/intellij/ide/bookmark/actions/ToggleBookmarkAction.kt
// - platform/editor-ui-api/src/com/intellij/ide/ui/UISettingsState.kt

use super::*;
use jolt_settings::ProjectProperties;
use jolt_ui::list_popup::{ListEntry, ListItem};
use serde_json::{Value, json};
type Location = (PathBuf, usize);
const KEY: &str = "editor.workspace";
const RECENT_FILES: usize = 50;
const RECENT_LOCATIONS: usize = 25;

#[derive(Default)]
pub(super) struct History {
    pub recent: Vec<PathBuf>,
    pub bookmarks: Vec<Location>,
}
impl History {
    pub fn visit(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(RECENT_FILES);
    }
}
pub(super) fn view(content: &TabContent, cx: &App) -> Option<(usize, f32, f32)> {
    if let TabContent::Editor(ed) = content { Some(ed.read(cx).viewport()) } else { None }
}
fn restore_view(content: &TabContent, state: &Value, cx: &mut App) {
    if let TabContent::Editor(ed) = content
        && let Ok(view) = serde_json::from_value(state.clone())
    {
        ed.update(cx, |ed, cx| ed.restore_viewport(view, cx));
    }
}
impl EditorArea {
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
                "tabs":tabs, "active":active, "layout":self.groups.layout, "next":self.groups.next,
                "selected":self.groups.selected, "recent":self.history.recent, "bookmarks":self.history.bookmarks,
                "back":self.back.iter().rev().take(RECENT_LOCATIONS).collect::<Vec<_>>(),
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
                let i = EditorTab::open(&mut self.tabs, 0, None, path, false, |p| Self::load(p, window, cx));
                let tab = &mut self.tabs[i];
                tab.attach(cx);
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
        self.history.bookmarks = serde_json::from_value(data["bookmarks"].clone()).unwrap_or_default();
        self.back = serde_json::from_value(data["back"].clone()).unwrap_or_default();
        self.back.reverse();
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

    fn jump(&mut self, path: PathBuf, pos: Option<usize>, line: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !path.is_file() {
            return;
        }
        self.remember(cx);
        self.open_at_path(path, OpenMode::Focus, window, cx);
        if let Some(pos) = pos
            && let Some(TabContent::Editor(ed)) = self.active.map(|i| &self.tabs[i].content)
        {
            ed.update(cx, |ed, cx| {
                let doc = ed.document();
                let offset = if line { doc.char_index(pos.min(doc.line_count() - 1), 0) } else { pos.min(doc.len_chars()) };
                ed.select_range(offset, offset, cx);
            });
        }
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
            "ToggleBookmark" => {
                if let Some(loc) = here {
                    self.toggle_bookmark(loc, cx);
                }
                return true;
            }
            "RecentFiles" => {
                targets.extend(
                    self.history
                        .recent
                        .iter()
                        .filter(|p| p.is_file() && here.as_ref().is_none_or(|(current, _)| *p != current))
                        .map(|p| (p.clone(), None)),
                );
                "Recent Files"
            }
            "RecentLocations" => {
                for (p, n) in self.back.iter().rev().chain(self.forward.iter().rev()).take(RECENT_LOCATIONS) {
                    let target = (p.clone(), Some(*n));
                    if p.is_file() && !targets.contains(&target) {
                        targets.push(target);
                    }
                }
                "Recent Locations"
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
                        self.jump(p.clone(), Some(*line), true, window, cx);
                    }
                    return true;
                }
                targets.extend(marks.into_iter().map(|(p, n)| (p, Some(n))));
                "Bookmarks"
            }
            _ => return false,
        };
        let lines = id == "ShowBookmarks";
        let mut entries: Vec<_> = targets
            .iter()
            .enumerate()
            .map(|(i, (p, n))| {
                let name = p.strip_prefix(&self.root).unwrap_or(p).display().to_string();
                let label = match n {
                    None => name,
                    Some(n) if lines => format!("{name}:{}", n + 1),
                    Some(n) => {
                        let line = self
                            .tabs
                            .iter()
                            .find(|t| &t.path == p)
                            .and_then(|t| match &t.content {
                                TabContent::Editor(ed) => Some(ed.read(cx).document().position_of(*n).0),
                                _ => None,
                            })
                            .or_else(|| match jolt_editor::document::open(p) {
                                Opened::Text(doc) => Some(doc.position_of(*n).0),
                                _ => None,
                            });
                        format!("{name}:{}", line.unwrap_or(0) + 1)
                    }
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
                    a.jump(path.clone(), *pos, lines, window, cx);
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
