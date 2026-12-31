// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/details/FullCommitDetailsListPanel.kt (ChangesBrowserWithLoadingPanel)
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushLog.java (PushLogChangesBrowser)

//! The files that the commits selected in a dialog change, all together, and their comparisons.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EntityId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div,
};
use jolt_git::Commit;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::loading_decorator::{DEFAULT_DELAY, LoadingDecorator, LoadingPlace};
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::{ActionButton, ActiveTheme as _};
use jolt_util::machine_path::MachinePathBuf;

use crate::change_diff::ChangeRequest;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, TreeKind, show_browser_menu, under_toolbar};
use crate::git::Repository;
use crate::log_changes::{CommitChanges, LogChange, zip_changes};
use crate::stage_tree::{self, Place};

pub(crate) struct CommitChangesBrowser {
    repository: Repository,
    root: MachinePathBuf,
    /// The dialog's content.
    dialog: EntityId,
    tree: Entity<ChangesTree>,
    loading: Entity<LoadingDecorator>,
    menu: ContextMenu,
    /// The files of the commits that were shown, by hash.
    read: HashMap<String, Vec<LogChange>>,
    shown: Vec<LogChange>,
    requests: usize,
}

impl CommitChangesBrowser {
    /// In the dialog that has `dialog` as its content, saying `empty` until commits are shown.
    pub fn new(repository: Repository, root: MachinePathBuf, dialog: EntityId, empty: SharedString, cx: &mut Context<Self>) -> Self {
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: root.clone(),
            icon: crate::log_view::commit_file_icon,
            inclusion: None,
            // `ChangesBrowserBase` registers Show Diff's shortcut on itself.
            actions: &["Diff.ShowDiff", "Diff.ShowStandaloneDiff"],
            opens: true,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        tree.update(cx, |tree, cx| tree.set_empty_text(Some(empty), cx));
        cx.subscribe(&tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open(_) | ChangesTreeEvent::Perform(_) => this.show_diff(cx),
            ChangesTreeEvent::SelectionChanged { .. } => cx.notify(),
            ChangesTreeEvent::ContextMenu(position) => {
                show_browser_menu(this.dialog, |this| &mut this.menu, *position, !this.shown.is_empty(), Self::show_diff, cx)
            }
            _ => {}
        })
        .detach();
        cx.observe(&tree, |_, _, cx| cx.notify()).detach();
        Self {
            repository,
            root,
            dialog,
            tree,
            loading: cx.new(|cx| LoadingDecorator::new(LoadingPlace::Middle, cx).delay(DEFAULT_DELAY)),
            menu: ContextMenu::default(),
            read: HashMap::new(),
            shown: Vec::new(),
            requests: 0,
        }
    }

    pub fn tree(&self) -> &Entity<ChangesTree> {
        &self.tree
    }

    /// Shows nothing but a text.
    pub fn clear(&mut self, empty: SharedString, cx: &mut Context<Self>) {
        self.requests += 1;
        self.show_changes(Vec::new(), empty, cx);
        self.loading.update(cx, |loading, cx| loading.stop(cx));
    }

    /// Shows what the commits, the oldest first, change together.
    pub fn show(&mut self, commits: Vec<Commit>, cx: &mut Context<Self>) {
        self.requests += 1;
        let request = self.requests;
        // The changes shown stay until the others are there, and an empty tree says nothing meanwhile
        // (`AsyncChangesTree.isEmptyTextVisible`).
        self.tree.update(cx, |tree, cx| tree.set_empty_text(None, cx));
        self.loading.update(cx, |loading, cx| loading.start(cx));
        let missing: Vec<Commit> = commits.iter().filter(|commit| !self.read.contains_key(&commit.hash)).cloned().collect();
        let repository = self.repository.clone();
        let task = cx.background_spawn(async move {
            let mut read = Vec::new();
            for commit in missing {
                let changes = CommitChanges::read(&repository, &commit.hash, &commit.parents).await.unwrap_or_default();
                read.push((changes.own, commit.hash));
            }
            read
        });
        cx.spawn(async move |this, cx| {
            let loaded = task.await;
            let show = |this: &mut Self, cx: &mut Context<Self>| {
                this.read.extend(loaded.into_iter().map(|(changes, hash)| (hash, changes)));
                if this.requests != request {
                    return;
                }
                let changes = commits.iter().flat_map(|commit| this.read.get(&commit.hash).cloned().unwrap_or_default()).collect();
                // DiffBundle `diff.count.differences.status.text` for none.
                this.show_changes(zip_changes(changes), "No differences".into(), cx);
                this.loading.update(cx, |loading, cx| loading.stop(cx));
            };
            this.update(cx, show).ok();
        })
        .detach();
    }

    fn show_changes(&mut self, changes: Vec<LogChange>, empty: SharedString, cx: &mut Context<Self>) {
        self.shown = changes;
        let shown: Vec<_> = self.shown.iter().map(LogChange::as_change).collect();
        let build = move |place: &Place, grouping| stage_tree::commit_changes(&shown, place, grouping);
        self.tree.update(cx, |tree, cx| {
            tree.set_nodes(Place::new(self.repository.root(), &self.root), build, cx);
            tree.expand_all(cx);
            tree.set_empty_text(Some(empty), cx);
        });
        cx.notify();
    }

    /// `ShowDiffAction` in the changes browser (`ChangesBrowserBase.showDiff`): the selected changes, or all of them from the
    /// selected one on, in a window over the dialog.
    pub fn show_diff(&mut self, cx: &mut Context<Self>) {
        let (chain, index) = {
            let (files, index) = self.tree.read(cx).selection_or_all(cx);
            let changes: HashMap<MachinePathBuf, &LogChange> =
                self.shown.iter().map(|change| (change.as_change().path.into(), change)).collect();
            let changes = files.into_iter().filter_map(|file| changes.get(&file.path));
            let request = |change: &&LogChange| ChangeRequest::compared(self.repository.root(), change);
            (changes.map(request).collect::<Vec<_>>(), index)
        };
        if !chain.is_empty() {
            crate::diff_window::open(chain, index, &self.root, self.dialog, cx);
        }
    }

    /// Whether a file is selected.
    pub fn has_selection(&self, cx: &App) -> bool {
        !self.tree.read(cx).selected_files(cx).is_empty()
    }

    /// The button that shows the comparison.
    pub fn diff_button(this: &Entity<Self>, cx: &App) -> ActionButton {
        let browser = this.read(cx);
        let can_show = browser.has_selection(cx) || !browser.shown.is_empty();
        let show = this.downgrade();
        ActionButton::new("commit-changes-diff", "expui/vcs/diff.svg")
            .action("Diff.ShowDiff", None)
            .disabled(!can_show)
            .on_click(move |_, _, cx| _ = show.update(cx, |this, cx| this.show_diff(cx)))
    }

    /// The files under a toolbar.
    pub fn render(this: &Entity<Self>, toolbar: ActionToolbar, window: &Window, cx: &App) -> AnyElement {
        let browser = this.read(cx);
        div()
            .id("commit-changes")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            // `hideViewerBorder`: its line at the top stays.
            .child(under_toolbar(browser.tree.clone(), true, cx.theme()))
            .child(browser.loading.clone())
            .children(browser.menu.render(window))
            .into_any_element()
    }
}
