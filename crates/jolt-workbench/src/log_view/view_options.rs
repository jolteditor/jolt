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
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Context, Pixels, Point, SharedString, Window};
use jolt_protocol::GitLogViewChange;
use jolt_settings::log_properties::LogProperty;
use jolt_settings::{LogColumn, LogOption, LogProperties};
use jolt_ui::list_popup::{ListEntry, ListItem, PopupChain};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry};
use jolt_ui::tool_window_balloon::MessageType;

use super::{GitLogView, LogRequest};
use crate::changes_tree::toggle_entry;
use crate::main_menu::{log_message, message};
use crate::table_properties;

/// `MainVcsLogUiProperties.SHOW_LONG_EDGES`.
pub(super) const LONG_EDGES: LogProperty = ("SHOW_LONG_EDGES", false);
/// `VcsLogHighlighterProperty` of the factories, whose highlighters are on at first.
pub(super) const MY_COMMITS: LogProperty = ("Highlighter.MY_COMMITS", true);
pub(super) const MERGE_COMMITS: LogProperty = ("Highlighter.MERGE_COMMITS", true);
pub(super) const CURRENT_BRANCH: LogProperty = ("Highlighter.CURRENT_BRANCH", true);

const HIGHLIGHTERS: [(LogProperty, &str); 3] = [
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
            return table_properties::column_entries(&self.properties, cx);
        }
        let text = |id: &str| ActionTexts::text(id, None, cx).unwrap_or_default();
        let item = |id: &'static str, on: bool, enabled: bool| match toggle_entry(id, text(id), on, cx) {
            ListEntry::Item(item) => ListEntry::Item(item.enabled(enabled)),
            entry => entry,
        };
        let option = |option: LogOption, enabled: bool| item(option.action(), option.is_on(cx), enabled);
        let is_empty = self.table.read(cx).rows().is_empty();
        let mut entries = vec![
            ListEntry::Header(log_message("action.vcs.log.show.separator", &[], cx)),
            option(LogOption::CompactReferences, true),
            option(LogOption::TagNames, true),
            item(SHOW_LONG_EDGES, self.properties.is_on(LONG_EDGES), !is_empty),
            option(LogOption::CommitDate, self.properties.is_visible(LogColumn::Date)),
            option(LogOption::ReferencesOnTheLeft, true),
            ListEntry::Item(ListItem::new(COLUMNS, text(COLUMNS)).submenu(true)),
            ListEntry::Header(log_message("action.vcs.log.highlight.separator", &[], cx)),
        ];
        entries.extend(
            HIGHLIGHTERS
                .map(|(property, title)| toggle_entry(property.0, log_message(title, &[], cx), self.properties.is_on(property), cx)),
        );
        entries.push(item(NOT_PICKED, self.compared.is_some(), true));
        entries
    }

    fn choose_view_option(&mut self, id: &str, cx: &mut Context<Self>) {
        if LogOption::perform(id, cx) {
            return;
        }
        if table_properties::toggle_column(&self.properties, id) {
            return LogProperties::tell_changed(cx);
        }
        let highlighter = || HIGHLIGHTERS.into_iter().map(|(property, _)| property).find(|(name, _)| *name == id);
        match id {
            NOT_PICKED => return self.toggle_comparison(cx),
            SHOW_LONG_EDGES => {
                self.properties.toggle(LONG_EDGES);
                return self.change_view(GitLogViewChange::LongEdges(self.properties.is_on(LONG_EDGES)), cx);
            }
            _ => match highlighter() {
                Some(property) => self.properties.toggle(property),
                None => return,
            },
        }
        self.highlight_again(cx);
    }

    pub(super) fn show_view_options(&mut self, button: &gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        PopupChain::open_groups_below(button, Self::view_option_entries, Self::choose_view_option, Self::options_popup, window, cx);
    }

    /// Opens a menu in the window that shows the log.
    pub(crate) fn show_menu(
        &mut self,
        entries: Vec<MenuEntry>,
        position: Point<Pixels>,
        on_choose: impl Fn(SharedString, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_choose = Rc::new(on_choose);
        // What is chosen may change the log.
        let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let on_choose = on_choose.clone();
            window.defer(cx, move |window, cx| on_choose(id, window, cx));
        };
        ContextMenu::show(self, |log| &mut log.menu, entries, position, choose, window, cx);
    }

    pub(super) fn options_popup(&mut self) -> &mut Option<PopupChain> {
        &mut self.options_popup
    }

    fn toggle_comparison(&mut self, cx: &mut Context<Self>) {
        if self.compared.take().is_some() {
            self.highlight_again(cx);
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
        jolt_vcs_log::filters::compared_branch(self.filter.set.branch.as_deref()?, &self.refs)
    }

    /// Shows the commits of a branch alone and which of them the current branch lacks.
    pub(crate) fn show_and_compare(&mut self, branch: String, cx: &mut Context<Self>) {
        self.filter.set.branch = Some(vec![branch.clone()]);
        self.filters_changed(cx);
        self.compare_with(branch, cx);
    }

    fn compare_with(&mut self, name: String, cx: &mut Context<Self>) {
        // `getRepositoriesWithTargetBranches`: not with `HEAD`.
        if self.refs.refs.iter().any(|r| r.kind != jolt_git::RefKind::Tag && r.name == name) {
            self.compared = Some(ComparedBranch { name, target: self.comparison_target(), number: 0, not_picked: None });
            self.start_comparison(cx);
        }
    }

    fn comparison_target(&self) -> String {
        self.refs.current_branch.clone().unwrap_or_else(|| "HEAD".into())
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
            self.highlight_again(cx);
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
