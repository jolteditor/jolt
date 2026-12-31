// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileEditorManagerImpl.kt

//! Which split a file opens in, and which tabs close for its tab.

use super::*;
use jolt_ui::advanced_settings::{OPEN_IN_OTHER_SPLIT, REUSE_UNCHANGED_TABS};

/// A group before a tab is added to it.
#[derive(Clone, Debug)]
pub(super) enum BeforeOpening {
    /// It has the tab already.
    HasTab,
    /// The path of the tab that is selected.
    Selected(Option<MachinePathBuf>),
    /// The selected tab, which closes for the new one.
    Reused(MachinePathBuf),
}

impl EditorArea {
    pub(super) fn open_at_path(&mut self, path: MachinePathBuf, mode: OpenMode, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side();
        let before = self.before_opening(side, &path, window, cx);
        self.open_at(path, mode, before, window, cx);
    }

    /// Opens a file in the current group, or shows its tab in another one (`FileEditorManagerImpl.findExistingWindow` and
    /// `findCurrentWindow`). `before` is the current group as it was.
    pub(super) fn open_at(
        &mut self,
        path: MachinePathBuf,
        mode: OpenMode,
        before: BeforeOpening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let side = self.side();
        // `forceUseActiveSplitter`.
        let stays_here = !OPEN_IN_OTHER_SPLIT.is_on();
        if !stays_here
            && let Some(t) = self.tabs.iter().find(|t| t.path == path && !t.in_side(side))
            && let Some(handle) = self.groups.floating.get(&t.side)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return;
        }
        let index = self.open_tab(side, self.active, path, matches!(mode, OpenMode::Preview), window, cx);
        if stays_here {
            self.show_too(index, side, window, cx);
        }
        let is_here = self.tabs[index].in_side(side);
        if is_here {
            self.choose_side(index, side);
        }
        self.normalize_groups();
        if matches!(mode, OpenMode::Focus) {
            self.activate(index, window, cx);
        } else {
            self.select_group(index);
            cx.notify();
        }
        if is_here {
            self.trim_group(side, before, cx)
        }
    }

    /// A group before it gets a tab for `path`.
    pub(super) fn before_opening(&self, side: usize, path: &MachinePath, window: &Window, cx: &App) -> BeforeOpening {
        if self.tabs.iter().any(|tab| tab.path == path && tab.in_side(side)) {
            return BeforeOpening::HasTab;
        }
        let Some(index) = self.selected(side) else { return BeforeOpening::Selected(None) };
        let tab = &self.tabs[index];
        // `EditorWindow.shouldCloseSelected`.
        let has_focus = self.active == Some(index) && self.side() == side && self.focus_handle.contains_focused(window, cx);
        if REUSE_UNCHANGED_TABS.is_on() && has_focus && !tab.pinned_in(side) && !tab.dirty() && !is_changed(&tab.path, cx) {
            return BeforeOpening::Reused(tab.path.clone());
        }
        BeforeOpening::Selected(Some(tab.path.clone()))
    }

    /// `EditorWindow.doTrimSize`: closes tabs of a group until there are no more than the limit. The active one was just opened, and
    /// the group was `before` that. Never evicts a changed text silently. Several views of a file share one save and recovery state.
    pub(super) fn trim_group(&mut self, side: usize, before: BeforeOpening, cx: &mut Context<Self>) {
        let was_selected = match before {
            BeforeOpening::HasTab => return,
            BeforeOpening::Reused(path) => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.path == path && tab.in_side(side)) {
                    self.close_in(index, side, cx);
                }
                None
            }
            BeforeOpening::Selected(path) => path,
        };
        let limit = jolt_settings::view_modes::tab_limit(cx);
        let count = |area: &Self| area.tabs.iter().filter(|tab| tab.in_side(side)).count();
        let mut doomed = Vec::new();
        let ignored = self.selected(side).map(|index| self.tabs[index].path.clone());
        if count(self) > limit {
            let unchanged_first = TabOptions::get(cx).unchanged_first;
            let mut members = self.members(side, cx);
            members.sort_by_cached_key(|&member| {
                let path = &self.tabs[member].path;
                let visited = self.history.recent.iter().position(|recent| recent == path);
                let goes_early = unchanged_first && !is_changed(path, cx);
                (was_selected.as_ref() == Some(path), closing_rank(visited, goes_early))
            });
            doomed = members.into_iter().map(|member| self.tabs[member].path.clone()).collect();
        }
        for path in doomed {
            if count(self) <= limit {
                break;
            }
            let closable = |(index, tab): &(usize, &EditorTab)| {
                tab.in_side(side)
                    && tab.path == path
                    && Some(&tab.path) != ignored.as_ref()
                    && Some(*index) != self.active
                    && !tab.pinned_in(side)
                    && !tab.dirty()
            };
            let Some((i, _)) = self.tabs.iter().enumerate().find(closable) else { continue };
            self.close_in(i, side, cx);
        }
        if let Some(i) = self.active {
            self.select_group(i)
        }
    }

    /// Closes a tab in one group; the other groups that show its file keep theirs.
    pub(super) fn close_in(&mut self, index: usize, side: usize, cx: &mut Context<Self>) {
        if self.tabs[index].mirrors.is_empty() {
            self.close(index, cx);
        } else {
            self.note_closed(index, side, cx);
            self.remove_view(index, side);
            self.normalize_groups();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};
    use jolt_ui::advanced_settings;

    /// An area of a project with files a to e, each of a line with its name.
    fn area(cx: &mut TestAppContext) -> (tempfile::TempDir, WindowHandle<EditorArea>) {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().canonicalize().expect("its path");
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(root.join(name), format!("{name}\n")).expect("a file");
        }
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let area = cx.add_window(|_, cx| EditorArea::new(root.into(), cx));
        (folder, area)
    }

    fn open(area: &mut EditorArea, names: &str, window: &mut Window, cx: &mut Context<EditorArea>) {
        for name in names.split(' ') {
            area.open_at_path(area.root.join(name), OpenMode::Focus, window, cx);
        }
    }

    /// The names in each group, `*` after its selected one and `!` after the active one of all.
    fn shown(area: &EditorArea, cx: &App) -> String {
        let mut groups = Vec::new();
        for side in area.sides() {
            let tab = |index: usize| {
                let mark = match () {
                    _ if area.active == Some(index) && area.side() == side => "!",
                    _ if area.selected(side) == Some(index) => "*",
                    _ => "",
                };
                format!("{}{mark}", area.tabs[index].name)
            };
            groups.push(area.members(side, cx).into_iter().map(tab).collect::<Vec<_>>().join(" "));
        }
        groups.join(" | ")
    }

    /// `editor.open.inactive.splitter`.
    #[gpui::test]
    fn a_file_opens_in_the_split_that_has_it_or_the_current_one(cx: &mut TestAppContext) {
        for (prefers_other, expected) in [("true", "a b! | c*"), ("false", "a b* | c a b!")] {
            advanced_settings::load([(OPEN_IN_OTHER_SPLIT.id, prefers_other)]);
            let (_folder, area) = area(cx);
            let opened = area.update(cx, |area, window, cx| {
                open(area, "a b", window, cx);
                area.open_in_right_split(area.root.join("c"), None, window, cx);
                assert_eq!(shown(area, cx), "a b* | c!");
                area.open_at_path(area.root.join("a"), OpenMode::Select, window, cx);
                area.open_at_path(area.root.join("b"), OpenMode::Focus, window, cx);
                shown(area, cx)
            });
            assert_eq!(opened.expect("the window"), expected, "{prefers_other}");
        }
        advanced_settings::load([]);
    }

    /// `editor.reuse.not.modified.tabs`.
    #[gpui::test]
    fn an_unchanged_tab_with_the_focus_makes_room(cx: &mut TestAppContext) {
        let (_folder, area) = area(cx);
        let mut step = |act: &mut dyn FnMut(&mut EditorArea, &mut Window, &mut Context<EditorArea>)| {
            let shown = area.update(cx, |area, window, cx| {
                act(area, window, cx);
                shown(area, cx)
            });
            cx.run_until_parked_with_frame();
            shown.expect("the window")
        };
        assert_eq!(step(&mut |area, window, cx| open(area, "a b", window, cx)), "a b!");
        advanced_settings::load([(REUSE_UNCHANGED_TABS.id, "true")]);
        assert_eq!(step(&mut |area, window, cx| open(area, "c", window, cx)), "a c!");
        // An open one only shows its tab.
        assert_eq!(step(&mut |area, window, cx| open(area, "a", window, cx)), "a! c");
        assert_eq!(step(&mut |area, window, cx| open(area, "b", window, cx)), "b! c");
        // From the Switcher nothing closes.
        let switch = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            area.open_from_switcher(vec![area.root.join("d")], crate::switcher::OpenIn::Tab, window, cx)
        };
        assert_eq!(step(&mut { switch }), "b d! c");
        // Nor a pinned one, a changed one, or one without the focus.
        assert_eq!(
            step(&mut |area, window, cx| {
                let active = area.active.expect("a tab");
                area.tabs[active].set_pinned(0, true);
                open(area, "e", window, cx)
            }),
            "b d e! c"
        );
        assert_eq!(
            step(&mut |area, _, cx| {
                let (_, editor) = area.active_editor().expect("an editor");
                editor.update(cx, |editor, cx| editor.replace_text(0, 0, "x", cx));
            }),
            "d b e! c"
        );
        assert_eq!(step(&mut |area, window, cx| open(area, "a", window, cx)), "d b e a! c");
        assert_eq!(
            step(&mut |area, window, cx| {
                window.blur(cx);
                let index = area.tabs.iter().position(|tab| &*tab.name == "e").expect("the tab");
                area.close(index, cx);
                open(area, "e", window, cx)
            }),
            "d b a e! c"
        );
        advanced_settings::load([]);
    }

    /// `ide.open.readme.md.on.startup`.
    #[gpui::test]
    fn the_readme_opens_the_first_time(cx: &mut TestAppContext) {
        for (is_on, name, expected) in [("true", "README.md", "README.md!"), ("true", "other.md", ""), ("false", "README.md", "")] {
            advanced_settings::load([(advanced_settings::OPEN_README.id, is_on)]);
            let (folder, area) = area(cx);
            std::fs::write(folder.path().join(name), "# Title\n").expect("the file");
            area.update(cx, |area, window, cx| area.open_readme_once(window, cx)).expect("the window");
            cx.run_until_parked();
            let opened = area.update(cx, |area, window, cx| {
                let first = shown(area, cx);
                if let Some(index) = area.active {
                    area.close(index, cx);
                }
                area.open_readme_once(window, cx);
                first
            });
            cx.run_until_parked();
            area.update(cx, |area, _, _| assert!(area.tabs.is_empty())).expect("the window");
            assert_eq!(opened.expect("the window"), expected, "{is_on} {name}");
        }
        advanced_settings::load([]);
    }
}
