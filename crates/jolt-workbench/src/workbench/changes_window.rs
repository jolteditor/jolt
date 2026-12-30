// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/vcs/CompareWithLocalDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/ChangesBrowserToolWindow.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/CompareRevisionsFromLogAction.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/history/ShowAllAffectedFromHistoryAction.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ShowDiffAfterWithLocalFromLogActionProvider.java

//! The Changes tool window in the frame: comparing the log's commits, showing the files of one, and what the window asks of the frame.

use std::sync::Arc;

use jolt_git::Commit;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::popup_menu::ContextMenu;
use jolt_vcs_log::LogRefs;

use super::*;
use crate::affected_files::{AffectedFiles, AffectedFilesOf};
use crate::annotate::ShowRevisionInLog;
use crate::changes_window::{ChangesContentEvent, ChangesWindow, ChangesWindowEvent, ShownChanges};
use crate::commit_files::{COPY_REVISION, existing_files};
use crate::compared_changes::{Compared, ComparedChanges, Comparison, GET, REFRESH};
use crate::context_menus::CREATE_PATCH;
use crate::editor_area::SaveReason;
use crate::git::Repository;

impl Workbench {
    /// Compares the older of two commits with the other, or a single one with the files on the disk
    /// (`GitLogDiffHandler.showDiffForPaths`).
    pub(super) fn compare_commits(&mut self, commits: &[Commit], cx: &mut Context<Self>) {
        let Some(repository) = Repository::discover(&self.root, cx) else { return };
        let (from, to) = match commits {
            [commit] => (commit, None),
            [newer, older] => (older, Some(newer.hash.clone())),
            _ => return,
        };
        let paths = self.shown_log().read(cx).compared_paths();
        self.show_comparison(Comparison { repository, of: Compared::Commits { from: from.hash.clone(), to, paths } }, cx);
    }

    /// `CompareWithLocalDialog.showChanges`, `GitShowDiffWithBranchPanel.showAsTab`.
    pub(crate) fn show_comparison(&mut self, comparison: Comparison, cx: &mut Context<Self>) {
        self.changes_window.update(cx, |shown, cx| shown.compare(comparison, cx));
    }

    /// `CommitChangesViewer.showCommitChanges`, with the references of the log.
    pub(super) fn show_affected_files(&mut self, of: AffectedFilesOf, refs: &Arc<LogRefs>, cx: &mut Context<Self>) {
        self.changes_window.update(cx, |shown, cx| shown.show_files(of, refs, cx));
    }

    pub(super) fn changes_window_event(
        &mut self,
        _: &Entity<ChangesWindow>,
        event: &ChangesWindowEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ChangesWindowEvent::Show => {
                self.editors.update(cx, |editors, cx| editors.close_preview(&DiffSource::Changes, cx));
                self.set_on_stripe(layout::CHANGES, true);
                self.show_tool_window(layout::CHANGES, window, cx);
                self.read_comparison(window, cx);
            }
            ChangesWindowEvent::Hide => {
                self.editors.update(cx, |editors, cx| editors.close_preview(&DiffSource::Changes, cx));
                self.hide_tool_window(layout::CHANGES, window, cx);
                self.set_on_stripe(layout::CHANGES, false);
            }
            ChangesWindowEvent::Content(shown, ChangesContentEvent::Perform(id)) => self.perform_on_shown_changes(shown, id, window, cx),
            ChangesWindowEvent::Content(shown, ChangesContentEvent::SelectionChanged { from_refresh }) => {
                let event = shown.preview_change(*from_refresh, cx);
                self.editors.update(cx, |editors, cx| editors.update_preview(&event, DiffSource::Changes, window, cx));
            }
            ChangesWindowEvent::Content(_, ChangesContentEvent::Failed(text)) => {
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
            ChangesWindowEvent::Content(_, ChangesContentEvent::OpenCommit(hash)) => {
                self.show_in_log(&ShowRevisionInLog { hash: hash.clone(), path: None }, window, cx);
            }
            ChangesWindowEvent::Content(shown, ChangesContentEvent::ContextMenu(position)) => {
                let entries = match shown {
                    ShownChanges::Compared(view) => view.read(cx).menu(cx),
                    ShownChanges::Affected(view) => view.read(cx).menu(cx),
                };
                let shown = shown.clone();
                let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                    this.perform_on_shown_changes(&shown, &id, window, cx)
                };
                ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
        }
        cx.notify();
    }

    /// Reads the shown comparison, the files on the disk as they are in the editors (`MyLoadingChangesPanel.reloadChanges`).
    fn read_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ShownChanges::Compared(view)) = self.changes_window.read(cx).shown(cx).cloned() else { return };
        if view.read(cx).of().is_with_local() {
            self.editors.update(cx, |editors, cx| editors.save_all(SaveReason::Asked, window, cx));
        }
        view.update(cx, |view, cx| view.read(cx));
    }

    fn perform_on_shown_changes(&mut self, shown: &ShownChanges, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match shown {
            ShownChanges::Compared(view) => self.perform_on_comparison(view, id, window, cx),
            ShownChanges::Affected(view) => self.perform_on_affected_files(view, id, window, cx),
        }
    }

    fn perform_on_affected_files(&mut self, view: &Entity<AffectedFiles>, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let shown = view.read(cx);
        match id {
            "Diff.ShowDiff" => {
                let Some((chain, index)) = shown.files(cx).chain(cx) else { return };
                self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, DiffSource::Changes, window, cx));
            }
            COPY_REVISION => jolt_ui::clipboard::write(shown.hash(), cx),
            _ => {
                if let Some(request) = shown.files(cx).request(id, cx) {
                    self.perform_on_files(request, window, cx);
                }
            }
        }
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
            "EditSource" => self.edit_files(&existing_files(shown.selected(cx), cx), window, cx),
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
