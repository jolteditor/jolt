// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/HighlightCherryPickedCommitsAction.java
// - plugins/git4idea/backend/src/branch/CherryPickedCommitsHighlighter.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchPopupBuilder.java

//! What the log's "Not Cherry-Picked Commits" asks for: a branch to compare with the current one, and the comparison.

use gpui::SharedString;
use jolt_ui::list_popup::{ListEntry, ListItem, PopupChain};

use super::*;
use crate::log_filters::{self, BranchAction};
use crate::main_menu::{git_message, message};

const GIT: &str = "messages.GitBundle";

impl Workbench {
    /// "Select Source Branch" (`selectBranchAndPerformAction`).
    pub(super) fn choose_branch_to_compare(&mut self, log: &Entity<GitLogView>, window: &mut Window, cx: &mut Context<Self>) {
        let log = log.clone();
        self.with_repository(window, cx, move |_, _, info, window, cx| Self::branch_to_compare(&log, &info.refs, window, cx));
    }

    fn branch_to_compare(log: &Entity<GitLogView>, refs: &[jolt_git::Ref], window: &mut Window, cx: &mut Context<Self>) {
        let is_favorite = |kind, name: &str| crate::branches_popup::is_favorite(kind, name, cx);
        let actions = log_filters::branch_actions(refs, &[], is_favorite);
        let title: SharedString = git_message("git.log.cherry.picked.highlighter.select.branch.popup", cx).into();
        let entries = move |group: Option<&str>, _: &App| {
            let of_group = |action: &BranchAction| match action {
                BranchAction::Group { text, actions } if Some(text.as_str()) == group => Some(actions.clone()),
                _ => None,
            };
            let actions = if group.is_some() { actions.iter().find_map(of_group).unwrap_or_default() } else { actions.clone() };
            actions.iter().filter_map(branch_entry).collect()
        };
        let log_view = log.downgrade();
        let choose = move |branch: SharedString, cx: &mut App| {
            log_view.update(cx, |view, cx| view.show_and_compare(branch.to_string(), cx)).ok();
        };
        let table = log.read(cx).table_bounds(cx);
        let table = gpui::Bounds::new(window.bounds().origin + table.origin, table.size);
        let at = jolt_ui::list_popup::chosen_at();
        let origin = move |size, cx: &App| at.unwrap_or_else(|| jolt_ui::popup_window::centered(table, size, cx));
        PopupChain::open_groups_at(Some(title), entries, origin, window, choose, cx);
    }

    pub(super) fn compare_branches(
        &mut self,
        log: Entity<GitLogView>,
        branch: String,
        target: String,
        number: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let title = git_message("git.log.cherry.picked.highlighter.process", cx);
        let source = branch.clone();
        let compare = async move { crate::picked_commits::not_picked(&repository, &source, &target).await };
        let comparison = self.run_in_background(title, String::new(), compare, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = comparison.await;
            this.update(cx, |_, cx| {
                let not_picked = result.map_err(|error| {
                    let title = message(GIT, "git.log.cherry.picked.highlighter.error.message", &[&branch], cx);
                    notify_error(&cx.weak_entity(), "git.could.not.compare.with.branch", &title, &error.to_string(), cx);
                });
                log.update(cx, |view, cx| view.compared(number, not_picked.ok(), cx));
            })
            .ok();
        })
        .detach();
    }
}

/// An entry with the name of a branch, by which it is chosen, or of a group of them.
fn branch_entry(action: &BranchAction) -> Option<ListEntry> {
    let item = |text: &String| ListItem::new(text.clone(), text.clone());
    match action {
        BranchAction::Values { text, favorite, .. } => favorite.is_some().then(|| ListEntry::Item(item(text))),
        BranchAction::Group { text, .. } => Some(ListEntry::Item(item(text).submenu(true))),
        BranchAction::Separator => Some(ListEntry::Separator),
    }
}
