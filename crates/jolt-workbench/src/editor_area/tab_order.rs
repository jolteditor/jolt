// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt

//! The order of the tabs in each group, which a file has a place of its own in for each that shows it, as it is pinned in each on its own.

use super::*;

/// The places in the area's list of the group's tabs, in the order they have while they aren't sorted (`JBTabsImpl.visibleInfos`). New
/// tabs get their places in this one, also while it doesn't show.
pub(super) fn unsorted_members(tabs: &[EditorTab], side: usize) -> Vec<usize> {
    let mut members: Vec<_> = (0..tabs.len()).filter(|&index| tabs[index].in_side(side)).collect();
    members.sort_by_key(|&index| tabs[index].places.get(&side).copied().unwrap_or(usize::MAX));
    members
}

/// Gives the tabs `members` of a group their places in it.
fn put_in_order(tabs: &mut [EditorTab], side: usize, members: &[usize]) {
    for (place, &index) in members.iter().enumerate() {
        tabs[index].places.insert(side, place);
    }
}

/// Puts the tab at `index` at a place among the group's others, or after them.
pub(super) fn put(tabs: &mut [EditorTab], side: usize, index: usize, place: Option<usize>) {
    let mut members = unsorted_members(tabs, side);
    members.retain(|&member| member != index);
    members.insert(place.unwrap_or(usize::MAX).min(members.len()), index);
    put_in_order(tabs, side, &members);
}

impl EditorTab {
    pub(super) fn pinned_in(&self, side: usize) -> bool {
        self.pins.contains(&side)
    }

    pub(super) fn set_pinned(&mut self, side: usize, pinned: bool) {
        if pinned {
            self.pins.insert(side);
        } else {
            self.pins.remove(&side);
        }
    }

    /// Forgets its places in groups that no longer show it.
    pub(super) fn leave_others(&mut self) {
        let sides: Vec<_> = std::iter::once(self.side).chain(self.mirrors.keys().copied()).collect();
        self.places.retain(|side, _| sides.contains(side));
        self.pins.retain(|side| sides.contains(side));
    }
}

impl EditorArea {
    /// `EditorWindow.addComposite`: the place in a group for a new tab, after the selected one's as they show, or at the end.
    pub(super) fn place_after(&self, selected: Option<usize>, side: usize, cx: &App) -> Option<usize> {
        let selected = selected.filter(|_| !TabOptions::get(cx).open_at_end)?;
        self.members(side, cx).iter().position(|&member| member == selected).map(|place| place + 1)
    }

    /// Opens a tab as [`EditorTab::open`] does, at its place in the group.
    pub(super) fn add_tab(
        &mut self,
        side: usize,
        active: Option<usize>,
        path: MachinePathBuf,
        preview: bool,
        place: Option<usize>,
        load: impl FnOnce(&MachinePath) -> TabContent,
    ) -> usize {
        let is_open = self.tabs.iter().any(|tab| tab.path == path);
        // A preview takes the place of the one before it.
        let old = unsorted_members(&self.tabs, side).iter().position(|&index| self.tabs[index].preview && self.tabs[index].side == side);
        let place = match (place, old) {
            (_, Some(old)) if preview => Some(old),
            (Some(place), Some(old)) if old < place => Some(place - 1),
            _ => place,
        };
        let index = EditorTab::open(&mut self.tabs, side, active, path, preview, load);
        if !is_open {
            put(&mut self.tabs, side, index, place);
        }
        index
    }

    /// Shows the file of the tab at `index` in another group too, after its selected tab.
    pub(super) fn show_too(&mut self, index: usize, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs[index].in_side(side) {
            return;
        }
        let place = self.place_after(self.selected(side), side, cx);
        self.tabs[index].mirror(side, window, cx);
        if self.tabs[index].in_side(side) {
            put(&mut self.tabs, side, index, place);
        }
    }

    /// Moves the tab at `index` from its group to another, after its selected tab. If the file is open there, that tab stays.
    pub(super) fn move_to_group(&mut self, index: usize, side: usize, cx: &App) {
        let place = self.place_after(self.selected(side), side, cx);
        let tab = &mut self.tabs[index];
        let (is_open, was_pinned) = (tab.mirrors.remove(&side).is_some(), tab.pinned_in(tab.side));
        tab.side = side;
        if !is_open {
            tab.set_pinned(side, was_pinned);
            put(&mut self.tabs, side, index, place);
        }
        self.tabs[index].leave_others();
    }

    /// `JBTabsImpl.groupPinnedFirst` in each group.
    pub(super) fn keep_pinned_first(&mut self) {
        for side in self.sides() {
            let mut members = unsorted_members(&self.tabs, side);
            let pinned: Vec<_> = members.iter().map(|&index| self.tabs[index].pinned_in(side)).collect();
            for (first, pinned) in tab_layout::pinned_first(&pinned) {
                members.swap(first, pinned);
            }
            put_in_order(&mut self.tabs, side, &members);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, WindowHandle};

    fn area(root: &MachinePath, cx: &mut TestAppContext) -> WindowHandle<EditorArea> {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let root = root.to_owned();
        cx.add_window(|_, cx| EditorArea::new(root, cx))
    }

    fn project() -> (tempfile::TempDir, MachinePathBuf) {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().canonicalize().expect("its path");
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(root.join(name), format!("{name}\n")).expect("a file");
        }
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        (folder, root.into())
    }

    fn open(area: &mut EditorArea, names: &[&str], window: &mut Window, cx: &mut Context<EditorArea>) {
        for name in names {
            area.open_at_path(area.root.join(name), OpenMode::Focus, window, cx);
        }
    }

    /// The tabs of each group from the left, the pinned ones marked, and the selected one of each.
    fn shown(area: &EditorArea, cx: &App) -> String {
        let mut sides = Vec::new();
        area.groups.layout.leaves(&mut sides);
        let group = |&side: &usize| {
            let tab = |index: usize| {
                let mark = |is: bool, mark| if is { mark } else { "" };
                let tab = &area.tabs[index];
                format!("{}{}{}", tab.name, mark(tab.pinned_in(side), "^"), mark(area.selected(side) == Some(index), "*"))
            };
            area.members(side, cx).into_iter().map(tab).collect::<Vec<_>>().join(" ")
        };
        sides.iter().map(group).collect::<Vec<_>>().join(" | ")
    }

    fn act(area: &mut EditorArea, id: &str, name: &str, window: &mut Window, cx: &mut Context<EditorArea>) {
        let index = area.tabs.iter().position(|tab| tab.name == name).expect("the tab");
        assert!(area.tab_action(id, index, window, cx), "{id}");
        area.keep_pinned_first();
    }

    #[gpui::test]
    fn each_group_has_its_own_order_and_pins(cx: &mut TestAppContext) {
        let (_folder, root) = project();
        jolt_ui::advanced_settings::load([("editor.open.inactive.splitter", "false")]);
        let window = area(&root, cx);
        let first = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            open(area, &["a", "b", "c"], window, cx);
            act(area, "SplitVertically", "c", window, cx);
            assert_eq!(shown(area, cx), "a b c* | c*");
            // A new tab comes after the selected one, wherever the file is in the other group.
            open(area, &["b"], window, cx);
            open(area, &["a"], window, cx);
            assert_eq!(shown(area, cx), "a b c* | c b a*");
            act(area, "PinActiveEditorTab", "a", window, cx);
            assert_eq!(shown(area, cx), "a b c* | a^* b c");
            // It goes back to where it was in the group that it was closed in.
            act(area, "NextTab", "a", window, cx);
            assert_eq!(shown(area, cx), "a b c* | a^ b* c");
            act(area, "CloseContent", "b", window, cx);
            assert_eq!(shown(area, cx), "a b c* | a^* c");
            area.reopen_closed(window, cx);
            assert_eq!(shown(area, cx), "a b c* | a^ b* c");
            // One made beside another keeps its pin, one that goes to the opposite group doesn't.
            open(area, &["d"], window, cx);
            act(area, "PinActiveEditorTab", "d", window, cx);
            assert_eq!(shown(area, cx), "a b c* | a^ d^* b c");
            act(area, "MoveEditorToOppositeTabGroup", "d", window, cx);
            assert_eq!(shown(area, cx), "a b c d* | a^* b c");
            area.persist(cx);
        };
        window.update(cx, first).expect("the window");
        let again = area(&root, cx);
        let restored = again.update(cx, |area, window, cx| {
            area.restore(window, cx);
            let restored = shown(area, cx);
            act(area, "Unsplit", "d", window, cx);
            (restored, shown(area, cx))
        });
        assert_eq!(restored.expect("the window"), ("a b c d* | a^* b c".to_owned(), "a b c d*".to_owned()));
        jolt_ui::advanced_settings::load([]);
    }

    #[gpui::test]
    fn joined_groups_have_the_others_tabs_after_the_selected_one(cx: &mut TestAppContext) {
        let (_folder, root) = project();
        jolt_ui::advanced_settings::load([("editor.open.inactive.splitter", "false")]);
        let joined = area(&root, cx).update(cx, |area, window, cx| {
            open(area, &["a", "b"], window, cx);
            act(area, "SplitVertically", "b", window, cx);
            open(area, &["c", "d", "e"], window, cx);
            act(area, "PinActiveEditorTab", "e", window, cx);
            assert_eq!(shown(area, cx), "a b* | e^* c d b");
            act(area, "PrevSplitter", "e", window, cx);
            act(area, "UnsplitAll", "b", window, cx);
            shown(area, cx)
        });
        assert_eq!(joined.expect("the window"), "e^ b* d c a");
        let split = area(&root, cx).update(cx, |area, window, cx| {
            open(area, &["a", "b"], window, cx);
            act(area, "PinActiveEditorTab", "b", window, cx);
            act(area, "SplitVertically", "b", window, cx);
            shown(area, cx)
        });
        assert_eq!(split.expect("the window"), "b^* a | b^*");
        jolt_ui::advanced_settings::load([]);
    }
}
