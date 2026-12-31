// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/ReopenClosedTabAction.kt

//! The tabs that were closed in each group, which open again one after the other.

use super::*;

/// `RemovedTabInfo`, with its group.
pub(super) struct ClosedTab {
    pub path: MachinePathBuf,
    pub side: usize,
    /// Its place among the group's tabs.
    index: usize,
    pinned: bool,
}

impl EditorArea {
    /// `EditorWindow.closeFile`: remembers tab `index`, which is about to close in `side`.
    pub(super) fn note_closed(&mut self, index: usize, side: usize, cx: &App) {
        let tab = &self.tabs[index];
        // A comparison doesn't open again (`EditorHistoryManager` keeps no `DiffVirtualFile`), and the log isn't valid any more.
        if !tab.has_file() {
            return;
        }
        let place = self.members(side, cx).iter().position(|&member| member == index).unwrap_or_default();
        self.closed.push(ClosedTab { path: tab.path.clone(), side, index: place, pinned: tab.pinned_in(side) });
        if self.closed.iter().filter(|old| old.side == side).count() >= jolt_settings::view_modes::tab_limit(cx)
            && let Some(oldest) = self.closed.iter().position(|old| old.side == side)
        {
            self.closed.remove(oldest);
        }
    }

    /// `EditorWindow.hasClosedTabs`.
    pub(super) fn has_closed(&self, side: usize) -> bool {
        self.closed.iter().any(|old| old.side == side)
    }

    /// `ReopenClosedTabAction.isReopenAvailable` with the focus where it is now. Outside of the editors, the last file opens too.
    pub(crate) fn can_reopen(&self, window: &Window, cx: &App) -> bool {
        self.has_closed(self.side()) || (!self.focus_handle.contains_focused(window, cx) && self.history.files().next().is_some())
    }

    /// `ReopenClosedTabAction.actionPerformed`.
    pub(crate) fn reopen_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.side();
        if self.has_closed(side) {
            self.reopen_closed_in(side, window, cx);
        } else if !self.focus_handle.contains_focused(window, cx) {
            let last = self.history.files().next().filter(|path| self.has_file(path, cx)).cloned();
            last.into_iter().for_each(|last| self.open(last, window, cx));
        }
    }

    /// `EditorWindow.restoreClosedTab`.
    pub(crate) fn reopen_closed_in(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.closed.iter().rposition(|old| old.side == side) else { return };
        let old = self.closed.remove(last);
        if !self.has_file(&old.path, cx) {
            return;
        }
        let place = self.place(cx);
        let before = self.before_opening(side, &old.path, window, cx);
        let index = match self.tabs.iter().position(|tab| tab.path == old.path) {
            Some(index) if self.tabs[index].in_side(side) => index,
            Some(index) => {
                self.tabs[index].mirror(side, window, cx);
                self.restore_view(index, cx);
                self.put_back(index, side, (old.index, old.pinned));
                index
            }
            None => {
                let index = self.open_tab(side, None, old.path, false, window, cx);
                self.put_back(index, side, (old.index, old.pinned));
                self.normalize_groups();
                index
            }
        };
        self.choose_side(index, side);
        self.activate(index, window, cx);
        self.left_tab(place);
        self.trim_group(side, before, cx);
    }

    fn put_back(&mut self, index: usize, side: usize, (place, pinned): (usize, bool)) {
        if self.tabs[index].in_side(side) {
            self.tabs[index].set_pinned(side, pinned);
            tab_order::put(&mut self.tabs, side, index, Some(place));
        }
    }

    /// The closed tabs of groups that are gone go with them. The last group of all stays, empty, as the first one.
    pub(super) fn forget_closed(&mut self, last: Option<usize>) {
        if let Some(last) = last {
            self.closed.iter_mut().filter(|old| old.side == last).for_each(|old| old.side = 0);
        }
        let groups = &self.groups;
        self.closed.retain(|old| groups.layout.contains(old.side) || groups.floating.contains_key(&old.side));
    }
}
