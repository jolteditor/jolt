// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/FullCommitDetailsListPanel.kt.

//! What commits change, over their details, as a dialog shows them.

use gpui::{AppContext as _, Context, Entity, EntityId, IntoElement, Render, Window};
use jolt_git::Commit;
use jolt_settings::kept_splitter;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_util::machine_path::MachinePathBuf;

use crate::changes_tree::browser_toolbar;
use crate::commit_changes_browser::CommitChangesBrowser;
use crate::commit_details_list::CommitDetailsList;
use crate::git::Repository;

/// `DETAILS_SPLITTER` and its default proportion.
const SPLITTER: &str = "Full.Commit.Details.List.Splitter";
const PROPORTION: f32 = 0.67;

pub(crate) struct FullCommitDetails {
    changes: Entity<CommitChangesBrowser>,
    details: Entity<CommitDetailsList>,
}

impl FullCommitDetails {
    /// In the dialog that has `dialog` as its content.
    pub fn new(repository: Repository, root: MachinePathBuf, dialog: EntityId, cx: &mut Context<Self>) -> Self {
        let details = cx.new(|cx| CommitDetailsList::new(root.clone(), cx));
        // DiffBundle `diff.count.differences.status.text` for none.
        let changes = cx.new(|cx| CommitChangesBrowser::new(repository, root, dialog, "No differences".into(), cx));
        cx.observe(&changes, |_, _, cx| cx.notify()).detach();
        Self { changes, details }
    }

    /// `commitsSelected`: shows commits, the oldest first.
    pub fn show(&mut self, commits: Vec<Commit>, cx: &mut Context<Self>) {
        self.details.update(cx, |details, cx| details.show_only(&commits, cx));
        self.changes.update(cx, |changes, cx| changes.show(commits, cx));
    }

    pub fn show_diff(&mut self, cx: &mut Context<Self>) {
        self.changes.update(cx, |changes, cx| changes.show_diff(cx));
    }
}

impl Render for FullCommitDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tree = self.changes.read(cx).tree().clone();
        let toolbar = ActionToolbar::new("commit-changes-toolbar").button(CommitChangesBrowser::diff_button(&self.changes, cx)).separator();
        let toolbar = browser_toolbar(toolbar, &tree, None, cx);
        let changes = CommitChangesBrowser::render(&self.changes, toolbar, window, cx);
        kept_splitter("commit-details-splitter", true, (SPLITTER, PROPORTION), changes, self.details.clone())
    }
}
