// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/CompareWithLocalDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/ChangesBrowserToolWindow.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/CompareRevisionsFromLogAction.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ShowDiffAfterWithLocalFromLogActionProvider.java

//! The Changes tool window in the frame: comparing the log's commits, and what the window asks of the frame.

use jolt_git::{Commit, Repository};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::ContextMenu;

use super::*;
use crate::compared_changes::{
    Compared, ComparedChanges, ComparedChangesEvent, ComparedChangesViews, ComparedChangesViewsEvent, Comparison, GET, REFRESH,
};
use crate::context_menus::CREATE_PATCH;
use crate::editor_area::SaveReason;

impl Workbench {
    /// Compares the older of two commits with the other, or a single one with the files on the disk
    /// (`GitLogDiffHandler.showDiffForPaths`).
    pub(super) fn compare_commits(&mut self, commits: &[Commit], cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root) else { return };
        let (from, to) = match commits {
            [commit] => (commit, None),
            [newer, older] => (older, Some(newer.hash.clone())),
            _ => return,
        };
        let paths = self.log_view.read(cx).compared_paths();
        self.show_comparison(Comparison { repository, of: Compared::Commits { from: from.hash.clone(), to, paths } }, cx);
    }

    /// `CompareWithLocalDialog.showChanges`, `GitShowDiffWithBranchPanel.showAsTab`.
    pub(crate) fn show_comparison(&mut self, comparison: Comparison, cx: &mut Context<Self>) {
        self.compared_changes.update(cx, |views, cx| views.show(comparison, cx));
    }

    pub(super) fn compared_changes_event(
        &mut self,
        _: &Entity<ComparedChangesViews>,
        event: &ComparedChangesViewsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComparedChangesViewsEvent::Show => {
                self.editors.update(cx, |editors, cx| editors.close_preview(&DiffSource::Changes, cx));
                self.set_on_stripe(layout::CHANGES, true);
                self.show_tool_window(layout::CHANGES, window, cx);
                self.read_comparison(window, cx);
            }
            ComparedChangesViewsEvent::Hide => {
                self.editors.update(cx, |editors, cx| editors.close_preview(&DiffSource::Changes, cx));
                self.hide_tool_window(layout::CHANGES, window, cx);
                self.set_on_stripe(layout::CHANGES, false);
            }
            ComparedChangesViewsEvent::View(view, ComparedChangesEvent::Perform(id)) => self.perform_on_comparison(view, id, window, cx),
            ComparedChangesViewsEvent::View(view, ComparedChangesEvent::SelectionChanged { from_refresh }) => {
                let event = view.read(cx).preview_change(*from_refresh, cx);
                self.editors.update(cx, |editors, cx| editors.update_preview(&event, DiffSource::Changes, window, cx));
            }
            ComparedChangesViewsEvent::View(_, ComparedChangesEvent::Failed(text)) => {
                // CommonBundle `title.error`.
                let options = AlertOptions {
                    title: "Error".into(),
                    message: text.clone(),
                    options: vec!["OK".into()],
                    default: 0,
                    icon: AlertIcon::Error,
                    do_not_ask: None,
                    help: None,
                };
                AlertDialog::show(options, window, |_, _| {}, cx);
            }
            ComparedChangesViewsEvent::View(view, ComparedChangesEvent::ContextMenu(position)) => {
                let entries = view.read(cx).menu(cx);
                let view = view.clone();
                let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                    this.perform_on_comparison(&view, &id, window, cx)
                };
                ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
        }
        cx.notify();
    }

    /// Reads the shown comparison, the files on the disk as they are in the editors (`MyLoadingChangesPanel.reloadChanges`).
    fn read_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.compared_changes.read(cx).shown().cloned() else { return };
        if view.read(cx).of().is_with_local() {
            self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        }
        view.update(cx, |view, cx| view.read(cx));
    }

    fn perform_on_comparison(&mut self, view: &Entity<ComparedChanges>, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let shown = view.read(cx);
        if !shown.can_perform(id, cx) {
            return;
        }
        match id {
            "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" => {
                let (chain, index) = shown.chain(cx);
                let source = if id == "Diff.ShowDiff" { DiffSource::Changes } else { DiffSource::Chain };
                self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, source, window, cx));
            }
            CREATE_PATCH => self.create_patch(shown.selected_or_all(cx), None, window, cx),
            GET => {
                let (files, title) = (shown.wanted_versions(cx), shown.get_title(cx));
                let root = shown.of().repository.root().to_path_buf();
                self.get_versions(root, files, title, Self::read_comparison, window, cx);
            }
            REFRESH => self.read_comparison(window, cx),
            _ => log::info!("action {id} is not ported yet"),
        }
    }
}
