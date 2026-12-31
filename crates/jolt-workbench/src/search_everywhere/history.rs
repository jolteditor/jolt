// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/SearchHistoryList.kt
// - platform/lang-impl/src/com/intellij/ide/actions/searcheverywhere/HistoryIterator.kt

//! The texts searched for on each tab, newest first, kept while the app runs.

use std::collections::{HashMap, HashSet};

use gpui::App;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

const HISTORY_LIMIT: usize = 50;
const ALL_TAB: &str = "AllTab";

/// `SearchHistoryList(isReversedOrder = true)` of one project.
#[derive(Default)]
struct SearchHistoryList(Vec<(String, &'static str)>);

impl SearchHistoryList {
    fn save(&mut self, text: &str, tab: &'static str) {
        self.0.retain(|item| item.0 != text || item.1 != tab);
        self.0.insert(0, (text.to_owned(), tab));
        // IntelliJ drops the first of the tab's texts, which in this order is the one just saved
        // (see fork-candidates); the oldest goes here.
        if self.0.iter().filter(|item| item.1 == tab).count() > HISTORY_LIMIT
            && let Some(oldest) = self.0.iter().rposition(|item| item.1 == tab)
        {
            self.0.remove(oldest);
        }
    }

    /// A tab's texts, or every tab's for All, each once.
    fn of(&self, tab: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        let texts = self.0.iter().filter(|item| tab == ALL_TAB || item.1 == tab).map(|item| item.0.clone());
        texts.filter(|text| seen.insert(text.clone())).take(HISTORY_LIMIT).collect()
    }
}

#[derive(Default)]
struct Histories(HashMap<MachinePathBuf, SearchHistoryList>);

impl gpui::Global for Histories {}

pub(super) fn save(root: &MachinePath, text: &str, tab: &'static str, cx: &mut App) {
    if !text.is_empty() {
        cx.default_global::<Histories>().0.entry(root.to_owned()).or_default().save(text, tab);
    }
}

/// `HistoryIterator`: steps through a tab's texts, round.
pub(super) struct HistoryIterator {
    pub list: Vec<String>,
    index: Option<usize>,
}

impl HistoryIterator {
    pub fn new(root: &MachinePath, tab: &str, cx: &App) -> Self {
        let list = cx.try_global::<Histories>().and_then(|histories| histories.0.get(root)).map(|list| list.of(tab));
        Self { list: list.unwrap_or_default(), index: None }
    }

    pub fn next(&mut self) -> String {
        self.step(self.index.map_or(0, |index| index + 1))
    }

    pub fn previous(&mut self) -> String {
        self.step(self.index.unwrap_or(0).checked_sub(1).unwrap_or(self.list.len().saturating_sub(1)))
    }

    fn step(&mut self, index: usize) -> String {
        let index = if index < self.list.len() { index } else { 0 };
        self.index = Some(index);
        self.list.get(index).cloned().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_tabs_texts_newest_first() {
        let mut list = SearchHistoryList::default();
        list.save("one", "Files");
        list.save("two", "Text");
        list.save("one", "Text");
        assert_eq!(list.of("Files"), ["one"]);
        assert_eq!(list.of("Text"), ["one", "two"]);
        assert_eq!(list.of(ALL_TAB), ["one", "two"]);
        for i in 0..60 {
            list.save(&i.to_string(), "Files");
        }
        assert_eq!(list.of("Files").len(), HISTORY_LIMIT);
        assert_eq!(list.of("Files")[0], "59");
    }

    #[test]
    fn goes_round() {
        let mut texts = HistoryIterator { list: vec!["a".into(), "b".into()], index: None };
        assert_eq!([texts.next(), texts.next(), texts.next()], ["a", "b", "a"]);
        assert_eq!(texts.previous(), "b");
        assert_eq!(HistoryIterator { list: vec![], index: None }.previous(), "");
    }
}
