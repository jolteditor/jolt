// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/find/findUsages/UsageHistory.java
// - platform/lang-impl/src/com/intellij/find/impl/ShowRecentFindUsagesGroup.java
// - platform/lang-impl/src/com/intellij/find/impl/ShowRecentFindUsagesAction.java

//! The last searches for usages and texts, to run one of them again.

use gpui::App;
use jolt_editor::DocumentChange;
use jolt_ui::list_popup::{ListEntry, ListItem, empty_menu};
use jolt_ui::popup_menu::ActionTexts;
use jolt_util::machine_path::MachinePath;

use super::UsageSearch;

/// The menu's action, and the one of the results' popup menu.
pub(crate) const ACTION: &str = "ShowRecentFindUsagesGroup";
pub(crate) const VIEW_ACTION: &str = "UsageView.ShowRecentFindUsages";
/// How many searches are kept.
const SIZE: usize = 15;

/// The searches by their descriptive names (`getLongDescriptiveName`), the last one the newest.
#[derive(Default)]
pub(crate) struct UsageHistory(Vec<(UsageSearch, String)>);

impl UsageHistory {
    /// Keeps `search` instead of an older one of the same name.
    pub fn add(&mut self, search: UsageSearch, name: String) {
        self.0.retain(|(_, other)| *other != name);
        self.0.push((search, name));
        if self.0.len() > SIZE {
            self.0.remove(0);
        }
    }

    /// The searches that can still run (`getAll`), the newest first.
    pub fn newest_first(&self, cx: &App) -> impl Iterator<Item = &(UsageSearch, String)> {
        self.0.iter().rev().filter(|(search, _)| search.is_valid(cx))
    }

    pub fn search(&self, name: &str) -> Option<&UsageSearch> {
        self.0.iter().find(|(_, other)| other == name).map(|(search, _)| search)
    }

    /// The places asked about follow the changes of their files.
    pub fn document_changed(&mut self, path: &MachinePath, change: &DocumentChange) {
        for (search, _) in &mut self.0 {
            search.document_changed(path, change);
        }
    }

    fn entries<'a>(names: impl Iterator<Item = &'a str>) -> Vec<ListEntry> {
        names.map(|name| ListEntry::Item(ListItem::new(name.to_owned(), name.to_owned()))).collect()
    }

    /// `ShowRecentFindUsagesGroup.getChildren`, with an empty group's filler.
    pub fn group_entries(&self, cx: &App) -> Vec<ListEntry> {
        let entries = Self::entries(self.newest_first(cx).map(|(_, name)| name.as_str()));
        if entries.is_empty() { empty_menu() } else { entries }
    }

    /// `ShowRecentFindUsagesAction`'s list, which leaves out the newest.
    pub fn other_entries(&self, cx: &App) -> Vec<ListEntry> {
        let entries = Self::entries(self.newest_first(cx).skip(1).map(|(_, name)| name.as_str()));
        if !entries.is_empty() {
            return entries;
        }
        let nothing = ActionTexts::message("messages.FindBundle", "recent.find.usages.action.nothing", &[], cx);
        Self::entries(std::iter::once(nothing.unwrap_or_default().as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find_files::FindRequest;

    #[gpui::test]
    fn it_keeps_the_last_searches_once_each(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut history = UsageHistory::default();
            let search = || UsageSearch::Find(FindRequest::whole_files("/".into(), cx));
            for number in 0..SIZE + 2 {
                history.add(search(), number.to_string());
            }
            let names = |history: &UsageHistory| history.newest_first(cx).map(|(_, name)| name.clone()).collect::<Vec<_>>();
            assert_eq!(names(&history).len(), SIZE);
            assert_eq!((names(&history)[0].as_str(), names(&history)[SIZE - 1].as_str()), ("16", "2"));
            history.add(search(), "5".into());
            assert_eq!(names(&history).len(), SIZE);
            assert_eq!(names(&history)[..2], ["5", "16"]);
        });
    }
}
