// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/util/ContentUtilEx.java
// - platform/platform-impl/src/com/intellij/ui/content/impl/ContentManagerImpl.java
// - platform/platform-impl/src/com/intellij/ui/content/impl/TabbedContentImpl.java

//! Which tabs the Git tool window has, and what each of them shows. Those of a group can share one.

use gpui::EntityId;

/// What can share a tab (`TabGroupId`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TabGroup {
    /// The further tabs of the log.
    Logs,
    /// The commits of updates.
    Updates,
    /// The histories of files.
    Histories,
}

/// What a tab shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// The project's log.
    Log,
    /// What git says to the commands that change something.
    Console,
    /// A view of a group.
    View(TabGroup, EntityId),
}

impl Shown {
    pub(super) fn group(self) -> Option<TabGroup> {
        if let Self::View(group, _) = self { Some(group) } else { None }
    }
}

/// A tab of the header, which keeps its number while others come and go.
pub(super) struct VcsTab {
    pub(super) id: usize,
    pub(super) pinned: bool,
    /// What it stands for, never nothing; several only if it is merged.
    pub(super) shows: Vec<Shown>,
    /// Which of those it shows.
    front: usize,
    /// Whether it takes in what else its group gets (`TabbedContent`).
    pub(super) is_merged: bool,
}

impl VcsTab {
    pub(super) fn shown(&self) -> Shown {
        self.shows[self.front]
    }

    /// The number of what it shows among what it stands for.
    pub(super) fn front(&self) -> usize {
        self.front
    }

    fn group(&self) -> Option<TabGroup> {
        self.shown().group()
    }
}

/// The tabs in their order, the project's log first.
pub(super) struct VcsTabs {
    tabs: Vec<VcsTab>,
    /// The number of the selected one.
    selected: usize,
    last_id: usize,
}

impl VcsTabs {
    pub(super) fn new() -> Self {
        let log = VcsTab { id: 0, pinned: false, shows: vec![Shown::Log], front: 0, is_merged: false };
        Self { tabs: vec![log], selected: 0, last_id: 0 }
    }

    pub(super) fn all(&self) -> &[VcsTab] {
        &self.tabs
    }

    pub(super) fn get(&self, id: usize) -> Option<&VcsTab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    fn get_mut(&mut self, id: usize) -> Option<&mut VcsTab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// Where the selected one is.
    pub(super) fn selected(&self) -> usize {
        self.tabs.iter().position(|tab| tab.id == self.selected).unwrap_or(0)
    }

    /// What is in front.
    pub(super) fn shown(&self) -> Shown {
        self.tabs[self.selected()].shown()
    }

    pub(super) fn contains(&self, shown: Shown) -> bool {
        self.tabs.iter().any(|tab| tab.shows.contains(&shown))
    }

    fn insert(&mut self, at: usize, shows: Vec<Shown>, front: usize, is_merged: bool) -> usize {
        self.last_id += 1;
        self.tabs.insert(at, VcsTab { id: self.last_id, pinned: false, shows, front, is_merged });
        self.last_id
    }

    /// `addTabbedContent`: a tab of its own if the group is `split`, else in the group's tab, where it is in front.
    pub(super) fn add(&mut self, shown: Shown, split: bool) {
        if self.contains(shown) {
            return;
        }
        let merged = self.tabs.iter_mut().find(|tab| !split && tab.is_merged && tab.group() == shown.group());
        if let Some(tab) = merged {
            tab.shows.push(shown);
            tab.front = tab.shows.len() - 1;
        } else {
            self.insert(self.tabs.len(), vec![shown], 0, !split);
        }
    }

    /// `ChangesViewContentManager.addIntoCorrectPlace`: after the project's log, before all that has no order of its own.
    pub(super) fn add_console(&mut self) {
        if !self.contains(Shown::Console) {
            self.insert(1, vec![Shown::Console], 0, false);
        }
    }

    /// Brings it to the front; false if no tab has it.
    pub(super) fn select(&mut self, shown: Shown) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.shows.contains(&shown)) else { return false };
        tab.front = tab.shows.iter().position(|other| *other == shown).unwrap_or(0);
        self.selected = tab.id;
        true
    }

    pub(super) fn toggle_pinned(&mut self, id: usize) {
        if let Some(tab) = self.get_mut(id) {
            tab.pinned = !tab.pinned;
        }
    }

    /// Takes a tab away, and answers what it stood for. The one before a selected one is selected then (`doRemoveContent`). The
    /// project's log stays.
    pub(super) fn remove(&mut self, id: usize) -> Vec<Shown> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id == id).filter(|index| *index > 0) else { return Vec::new() };
        let tab = self.tabs.remove(index);
        if self.selected == id {
            self.selected = self.tabs[index - 1].id;
        }
        tab.shows
    }

    /// `ContentUtilEx.mergeTabs`: all of a group in one tab, the last.
    pub(super) fn merge(&mut self, group: TabGroup) {
        let selected = Some(self.shown()).filter(|shown| shown.group() == Some(group));
        let ids: Vec<usize> = self.tabs.iter().filter(|tab| tab.group() == Some(group)).map(|tab| tab.id).collect();
        let shows: Vec<Shown> = ids.into_iter().flat_map(|id| self.remove(id)).collect();
        if shows.is_empty() {
            return;
        }
        let front = selected.and_then(|shown| shows.iter().position(|other| *other == shown));
        let id = self.insert(self.tabs.len(), shows, front.unwrap_or(0), true);
        if front.is_some() {
            self.selected = id;
        }
    }

    /// `TabbedContentImpl.split`: a tab for each, at the end.
    pub(super) fn split(&mut self, id: usize) {
        let Some(shown) = self.get(id).map(VcsTab::shown) else { return };
        let was_selected = self.selected == id;
        for other in self.remove(id) {
            self.insert(self.tabs.len(), vec![other], 0, false);
        }
        if was_selected {
            self.select(shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(group: TabGroup, number: u64) -> Shown {
        Shown::View(group, EntityId::from(number))
    }

    /// Each tab as what it shows and what it stands for, by number; the selected one with a star.
    fn text(tabs: &VcsTabs) -> String {
        let name = |shown: &Shown| match shown {
            Shown::Log => "log".to_owned(),
            Shown::Console => "console".to_owned(),
            // The upper half tells how often the number was given.
            Shown::View(_, id) => (id.as_u64() as u32).to_string(),
        };
        let one = |tab: &VcsTab| {
            let names: Vec<_> = tab.shows.iter().map(name).collect();
            let shown = if names.len() > 1 { format!("{}({})", name(&tab.shown()), names.join(",")) } else { names[0].clone() };
            if tab.id == tabs.selected { format!("*{shown}") } else { shown }
        };
        tabs.tabs.iter().map(one).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn groups_share_a_tab_or_have_one_each() {
        let mut tabs = VcsTabs::new();
        tabs.add(view(TabGroup::Logs, 1), true);
        tabs.add(view(TabGroup::Updates, 2), false);
        tabs.add(view(TabGroup::Updates, 3), false);
        tabs.add(view(TabGroup::Logs, 4), true);
        tabs.add_console();
        tabs.add_console();
        assert_eq!(text(&tabs), "*log console 1 3(2,3) 4");
        assert!(tabs.select(view(TabGroup::Updates, 2)));
        assert_eq!(text(&tabs), "log console 1 *2(2,3) 4");
        assert!(!tabs.select(view(TabGroup::Updates, 9)));
        // The one before a removed selected one is selected.
        let updates = tabs.selected;
        assert_eq!(tabs.remove(updates), [view(TabGroup::Updates, 2), view(TabGroup::Updates, 3)]);
        assert_eq!(text(&tabs), "log console *1 4");
        assert_eq!(tabs.remove(0), []);
    }

    #[test]
    fn merging_and_splitting() {
        let mut tabs = VcsTabs::new();
        for number in [1, 2, 3] {
            tabs.add(view(TabGroup::Logs, number), true);
        }
        tabs.add(view(TabGroup::Histories, 4), false);
        tabs.select(view(TabGroup::Logs, 2));
        tabs.merge(TabGroup::Logs);
        assert_eq!(text(&tabs), "log 4 *2(1,2,3)");
        // What comes later has a tab of its own where that is the rule, and is merged with the others.
        tabs.add(view(TabGroup::Logs, 5), true);
        assert_eq!(text(&tabs), "log 4 *2(1,2,3) 5");
        tabs.select(Shown::Log);
        tabs.merge(TabGroup::Logs);
        assert_eq!(text(&tabs), "*log 4 1(1,2,3,5)");
        let merged = tabs.tabs[2].id;
        tabs.split(merged);
        assert_eq!(text(&tabs), "*log 4 1 2 3 5");
        tabs.select(view(TabGroup::Logs, 3));
        tabs.merge(TabGroup::Logs);
        let merged = tabs.selected;
        tabs.split(merged);
        assert_eq!(text(&tabs), "log 4 1 2 *3 5");
    }

    #[test]
    fn a_pin_is_of_a_tab() {
        let mut tabs = VcsTabs::new();
        tabs.add(view(TabGroup::Histories, 1), false);
        let id = tabs.tabs[1].id;
        tabs.toggle_pinned(id);
        tabs.add(view(TabGroup::Histories, 2), false);
        assert!(tabs.get(id).is_some_and(|tab| tab.pinned && tab.shows.len() == 2 && tab.front() == 1));
        tabs.split(id);
        assert!(tabs.tabs.iter().all(|tab| !tab.pinned));
    }
}
