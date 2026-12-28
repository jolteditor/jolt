// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/VcsLogToolbarPopupActionGroup.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ShowLongEdgesAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/PreferCommitDateAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/HighlightersActionGroup.java
// - plugins/git4idea/backend/src/branch/HighlightCherryPickedCommitsAction.java
// - plugins/git4idea/backend/src/branch/CherryPickedCommitsHighlighter.kt

//! The View Options of the log (`Vcs.Log.PresentationSettings`): what its table shows of the commits and which it highlights.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Pixels, Window};
use jolt_settings::LogOption;
use jolt_ui::list_popup::{ListEntry, ListItem, PopupChain};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::tool_window_balloon::MessageType;

use super::{GitLogView, LogRequest};
use crate::changes_tree::toggle_entry;
use crate::commit_table::cells::LogColumn;
use crate::log_filters;
use crate::main_menu::{log_message, message};

/// `MainVcsLogUiProperties.SHOW_LONG_EDGES`.
pub(super) const LONG_EDGES: &str = "SHOW_LONG_EDGES";
/// `VcsLogHighlighterProperty` of the factories, whose highlighters are on at first.
pub(super) const MY_COMMITS: &str = "Highlighter.MY_COMMITS";
pub(super) const MERGE_COMMITS: &str = "Highlighter.MERGE_COMMITS";
pub(super) const CURRENT_BRANCH: &str = "Highlighter.CURRENT_BRANCH";

const HIGHLIGHTERS: [(&str, &str); 3] = [
    (MY_COMMITS, "vcs.log.action.highlight.my.commits"),
    (MERGE_COMMITS, "vcs.log.action.highlight.merge.commits"),
    (CURRENT_BRANCH, "vcs.log.action.highlight.current.branch"),
];

const SHOW_LONG_EDGES: &str = "Vcs.Log.ShowLongEdges";
const COLUMNS: &str = "Vcs.Log.ToggleColumns";
const NOT_PICKED: &str = "Git.Log.HighlightCherryPickedCommits";

/// A branch compared with the current one, to show which of its commits this one lacks (`CherryPickedCommitsHighlighter`).
pub(super) struct ComparedBranch {
    pub(super) name: String,
    target: String,
    /// Tells the last comparison asked for from those before.
    number: usize,
    /// The commits that weren't picked, once they are found.
    pub(super) not_picked: Option<Arc<HashSet<String>>>,
}

impl GitLogView {
    /// The entries of the popup, or of its group of columns.
    fn view_option_entries(&self, group: Option<&str>, cx: &App) -> Vec<ListEntry> {
        if group.is_some() {
            return self.properties.column_entries(cx).collect();
        }
        let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
        let item = |id: &'static str, on: bool, enabled: bool| match toggle_entry(id, text(id), on, cx) {
            ListEntry::Item(item) => ListEntry::Item(item.enabled(enabled)),
            entry => entry,
        };
        let option = |option: LogOption, enabled: bool| item(option.action(), option.is_on(cx), enabled);
        let is_empty = self.table.read(cx).rows().commits.is_empty();
        let mut entries = vec![
            ListEntry::Header(log_message("action.vcs.log.show.separator", &[], cx)),
            option(LogOption::CompactReferences, true),
            option(LogOption::TagNames, true),
            item(SHOW_LONG_EDGES, self.properties.is_on(LONG_EDGES, false), !is_empty),
            option(LogOption::CommitDate, self.properties.is_visible(LogColumn::Date)),
            option(LogOption::ReferencesOnTheLeft, true),
            ListEntry::Item(ListItem::new(COLUMNS, text(COLUMNS)).submenu(true)),
            ListEntry::Header(log_message("action.vcs.log.highlight.separator", &[], cx)),
        ];
        entries.extend(
            HIGHLIGHTERS.map(|(name, title)| toggle_entry(name, log_message(title, &[], cx), self.properties.is_on(name, true), cx)),
        );
        entries.push(item(NOT_PICKED, self.compared.is_some(), true));
        entries
    }

    fn choose_view_option(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(option) = LogOption::of_action(id) {
            return option.toggle(cx);
        }
        if self.properties.toggle_column_entry(id) {
            return self.properties.apply(&self.table, cx);
        }
        match id {
            SHOW_LONG_EDGES => self.properties.toggle(LONG_EDGES, false),
            NOT_PICKED => return self.toggle_comparison(cx),
            _ if HIGHLIGHTERS.iter().any(|(name, _)| *name == id) => self.properties.toggle(id, true),
            _ => return,
        }
        self.show_commits(false, false, cx);
    }

    pub(super) fn show_view_options(&mut self, button: &gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        PopupChain::open_groups_below(button, Self::view_option_entries, Self::choose_view_option, Self::options_popup, window, cx);
    }

    fn options_popup(&mut self) -> &mut Option<PopupChain> {
        &mut self.options_popup
    }

    fn toggle_comparison(&mut self, cx: &mut Context<Self>) {
        if self.compared.take().is_some() {
            self.show_commits(false, false, cx);
        } else if let Some(branch) = self.filtered_branch() {
            self.compare_with(branch, cx);
        } else {
            // One popup leaves for the other.
            if let Some(popup) = self.options_popup.take() {
                popup.close(cx);
            }
            cx.emit(LogRequest::ChooseBranchToCompare);
        }
    }

    /// The part of the commit table that shows, in its window (`VcsLogUiUtil.getComponent`).
    pub(crate) fn table_bounds(&self, cx: &App) -> gpui::Bounds<Pixels> {
        self.table.read(cx).visible_bounds()
    }

    /// The branch whose commits alone show (`getComparedBranchFromFilters`), or the end of the only range that does.
    fn filtered_branch(&self) -> Option<String> {
        log_filters::compared_branch(self.filter.set.branch.as_deref()?, &self.log.refs)
    }

    /// Shows the commits of a branch alone and which of them the current branch lacks.
    pub(crate) fn show_and_compare(&mut self, branch: String, cx: &mut Context<Self>) {
        self.filter.set.branch = Some(vec![branch.clone()]);
        self.filters_changed(cx);
        self.compare_with(branch, cx);
    }

    fn compare_with(&mut self, name: String, cx: &mut Context<Self>) {
        // `getRepositoriesWithTargetBranches`: not with `HEAD`.
        if self.log.refs.refs.iter().any(|r| r.kind != jolt_git::RefKind::Tag && r.name == name) {
            self.compared = Some(ComparedBranch { name, target: self.comparison_target(), number: 0, not_picked: None });
            self.start_comparison(cx);
        }
    }

    fn comparison_target(&self) -> String {
        self.log.refs.current_branch.clone().unwrap_or_else(|| "HEAD".into())
    }

    fn start_comparison(&mut self, cx: &mut Context<Self>) {
        self.comparisons += 1;
        if let Some(compared) = &mut self.compared {
            compared.number = self.comparisons;
            let (branch, target) = (compared.name.clone(), compared.target.clone());
            cx.emit(LogRequest::CompareBranches { branch, target, number: self.comparisons });
        }
        cx.notify();
    }

    /// What a comparison found, or nothing when it failed.
    pub(crate) fn compared(&mut self, number: usize, not_picked: Option<HashSet<String>>, cx: &mut Context<Self>) {
        if let Some(compared) = self.compared.as_mut().filter(|compared| compared.number == number) {
            compared.not_picked = not_picked.map(Arc::new);
            self.show_commits(false, false, cx);
        }
    }

    /// The comparison ends when other commits show, and starts again when the log was read anew (`update`), unless another
    /// branch is checked out now.
    pub(super) fn update_comparison(&mut self, read_again: bool, cx: &mut Context<Self>) {
        let Some(compared) = &self.compared else { return };
        if self.filtered_branch().as_ref() != Some(&compared.name) {
            cx.emit(LogRequest::ComparisonEnded(compared.name.clone()));
            self.compared = None;
        } else if read_again && compared.target == self.comparison_target() {
            self.start_comparison(cx);
        } else if read_again {
            self.compared = None;
        }
    }

    /// That the commits of a branch aren't compared any more (`notifyUnhighlight`).
    pub(crate) fn tell_comparison_ended(&mut self, branch: &str, window: &mut Window, cx: &mut Context<Self>) {
        const FADEOUT: Duration = Duration::from_secs(5);
        let text = message("messages.GitBundle", "git.log.cherry.picked.highlighter.cancelled.message", &[branch], cx);
        let bounds = self.table_bounds(cx);
        let point = gpui::point(bounds.left() + (bounds.size.width / 2.).floor(), bounds.top());
        self.balloons.show_plain_message(MessageType::Info, text, point, FADEOUT, window, cx);
    }
}
