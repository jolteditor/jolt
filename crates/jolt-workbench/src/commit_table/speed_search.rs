// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogSpeedSearch.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/IndexSpeedSearch.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/FileHistorySpeedSearch.kt

//! Typing over a table of commits finds them by what its columns show. A file's history has it; the log itself waits for the
//! registry's `vcs.log.speedsearch`, which is off.

use gpui::{App, Context, KeyDownEvent, Window};
use jolt_settings::LogColumn;
use jolt_ui::list_selection::{ListSelection, TableKey};
use jolt_ui::speed_search::{SpeedSearch, SpeedSearchHost};

use super::{CommitTable, cells};

impl CommitTable {
    /// Typing finds the commits, which are all read.
    pub(crate) fn set_searchable(&mut self) {
        self.is_searchable = true;
    }

    /// Other rows are found with what is typed (`refreshSelection`).
    pub(super) fn search_again(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.speed_search.text().map(str::to_owned) else { return };
        let found = self.find_element(&text, cx);
        self.update_search_selection(found, cx);
    }

    /// A key of the table while the popup shows: a move goes from match to match, the others close it and go on. Whether it was one.
    pub(super) fn search_table_key(&mut self, key: &TableKey, cx: &mut Context<Self>) -> bool {
        let direction = match key.action.as_ref() {
            "selectPreviousRow" => "up",
            "selectNextRow" => "down",
            "selectFirstRow" => "home",
            "selectLastRow" => "end",
            action => {
                if action.starts_with("scroll") || action.starts_with("MOVE_") {
                    self.hide_search(cx);
                }
                return false;
            }
        };
        self.search_navigate(direction, cx)
    }

    /// Enter closes the popup and goes on.
    pub(super) fn search_enter(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "enter" {
            self.hide_search(cx);
        }
    }
}

impl SpeedSearchHost for CommitTable {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.speed_search
    }

    fn can_search(&self) -> bool {
        self.is_searchable
    }

    fn element_count(&self) -> usize {
        self.rows.len()
    }

    /// The columns are matched one by one.
    fn element_text(&self, _: usize, _: &App) -> Option<String> {
        None
    }

    /// `isMatchingMetadata` with the columns that show and the author, who is always looked at (`matchesInMemory`).
    fn element_matches(&mut self, index: usize, pattern: &str, _: &App) -> bool {
        let Some(row) = self.rows.row(index) else { return false };
        let matcher = self.speed_search.matcher(pattern);
        let now = chrono::Local::now();
        let hidden_author = (!self.columns.contains(&LogColumn::Author)).then_some(LogColumn::Author);
        self.columns.iter().copied().filter(|column| *column != LogColumn::Signature).chain(hidden_author).any(|column| {
            let text = cells::column_text(&row.commit, column, self.prefer_commit_date, &now);
            matcher.matching_fragments(&text).is_some()
        })
    }

    fn selected_element(&self) -> Option<usize> {
        self.selection.min()
    }

    /// `jumpToGraphRow`.
    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scroll_to_row(index, cx);
        self.set_selection(ListSelection::single(index), cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};
    use jolt_settings::LogColumn;

    use jolt_util::machine_path::MachinePath;

    use super::*;
    use crate::file_history_view::{FileHistoryView, HistoryOf};
    use crate::test_support::{commit, load_texts, repository};

    /// What is typed and the subject of the selected commit.
    fn state(table: &Entity<CommitTable>, cx: &mut VisualTestContext) -> (Option<String>, String) {
        cx.run_until_parked_with_frame();
        table.update(cx, |table, _| {
            let row = table.selection.single_row().or(table.selection.min()).unwrap();
            let subject = table.rows.row(row).unwrap().commit.subject.clone();
            (table.speed_search.text().map(str::to_owned), subject)
        })
    }

    #[gpui::test]
    fn typing_finds_a_historys_commits(cx: &mut TestAppContext) {
        let (_folder, repository) = repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        commit(MachinePath::new(&root), &[("a.txt", "b\n")], "change it");
        commit(MachinePath::new(&root), &[("a.txt", "c\n")], "add a line");
        commit(MachinePath::new(&root), &[("a.txt", "d\n")], "another change");
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
            cx.set_global(jolt_editor::CompletionSettings::default());
            jolt_ui::list_selection::bind_keys(cx);
            jolt_ui::speed_search::bind_keys(crate::commit_table::TABLE_KEY_CONTEXT, cx);
        });
        let _files = crate::test_support::know(MachinePath::new(&root), &[""], cx);
        let of = HistoryOf { repository_root: root.clone().into(), path: "a.txt".into(), revision: None };
        let (view, mut cx) = cx.add_window_view(|window, cx| {
            let data = cx.new(|cx| crate::log_data::LogData::new(root.clone().into(), cx));
            FileHistoryView::new(of, MachinePath::new(&root), data, window, cx)
        });
        let cx = &mut cx;
        let table = view.read_with(cx, |view, _| view.table().clone());
        cx.run_until_parked_with_frame();
        cx.update(|window, cx| {
            window.activate_window();
            table.focus_handle(cx).focus(window, cx);
        });
        let of = |text: &str, subject: &str| (Some(text.to_owned()), subject.to_owned());
        assert_eq!(state(&table, cx), (None, "another change".to_owned()));
        // The selected one is looked at first, then those below it.
        cx.simulate_input("ch");
        assert_eq!(state(&table, cx), of("ch", "another change"));
        cx.simulate_keystrokes("down");
        assert_eq!(state(&table, cx), of("ch", "change it"));
        cx.simulate_keystrokes("down");
        assert_eq!(state(&table, cx), of("ch", "another change"));
        cx.simulate_keystrokes("backspace backspace");
        cx.simulate_input("line");
        assert_eq!(state(&table, cx), of("line", "add a line"));
        // Without a match the selection stays.
        cx.simulate_input("x");
        assert_eq!(state(&table, cx), of("linex", "add a line"));
        cx.simulate_keystrokes("escape");
        assert_eq!(state(&table, cx), (None, "add a line".to_owned()));
        // Enter closes the popup, and the arrows go from row to row again.
        cx.simulate_input("first");
        assert_eq!(state(&table, cx), of("first", "first"));
        cx.simulate_keystrokes("enter up");
        assert_eq!(state(&table, cx), (None, "change it".to_owned()));
        // So do the page keys, also as the keymap's actions.
        cx.simulate_input("add");
        assert_eq!(state(&table, cx), of("add", "add a line"));
        cx.dispatch_action(jolt_ui::PerformAction { id: "EditorPageDown".into() });
        assert_eq!(state(&table, cx), (None, "first".to_owned()));
        // The author is found without a column of their own, the hash isn't.
        table.update(cx, |table, cx| {
            let commit = table.rows.row(0).unwrap().commit.clone();
            let (author, hash) = (commit.author.name, commit.hash.to_string());
            table.set_columns(vec![LogColumn::Commit], cx);
            assert!(table.element_matches(0, &author, cx) && !table.element_matches(0, &hash[..8], cx));
            table.set_columns(vec![LogColumn::Commit, LogColumn::Hash], cx);
            assert!(table.element_matches(0, &hash[..8], cx));
        });
    }
}
