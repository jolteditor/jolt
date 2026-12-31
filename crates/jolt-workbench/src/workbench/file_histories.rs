// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/VcsLogFileHistoryProviderImpl.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/VcsLogFileHistoryUiProvider.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/TabbedShowHistoryAction.kt

//! The histories of files, which share a tab of the Git tool window, and those of folders, each in a tab of the log.

use jolt_ui::popup_menu::{ActionGroups, ContextMenu, present};
use jolt_ui::tool_window_balloon::BalloonLink;

use super::commit_actions::present_commit_action;
use super::commit_editing::{Editing, InLog};
use super::*;
use crate::editor_area::DiffSource;
use crate::file_history_view::{FileHistoryView, HistoryOf, HistoryRequest, SHOW_ALL_AFFECTED, show_in_log_text};
use crate::files;
use crate::filter_popups::FilterOwner as _;
use crate::log_filters;
use crate::log_view::{CommitTarget, LogFilters};
use crate::workers;

const CONTEXT_MENU: &str = "Vcs.FileHistory.ContextMenu";

impl Workbench {
    /// `TabbedShowHistoryAction`: the history of a file or of folders.
    pub(super) fn show_history(&mut self, paths: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        match paths {
            [path] if !files::is_folder(path, cx) => self.show_file_history(path, None, None, window, cx),
            folders => self.show_folder_history(folders, window, cx),
        }
    }

    /// `VcsLogDirectoryHistoryProvider.showFileHistoryUi`: a tab of the log with the folders' commits, which may be open already.
    fn show_folder_history(&mut self, folders: &[MachinePathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let filters = {
            let repository = self.log_view.read(cx).data().read(cx).repository();
            repository.and_then(|repository| log_filters::of_folders(repository.root(), folders, |path| files::is_folder(path, cx)))
        };
        let Some(filters) = filters else { return };
        if let Some(log) = self.further_log_with(&filters, cx) {
            self.select_log(&log, cx);
            self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
            return self.activate(VCS_TOOL_WINDOW, window, cx);
        }
        let log = self.open_log_tab(LogFilters { filters, ..LogFilters::default() }, window, cx);
        log.update(cx, |log, cx| log.begin_as_history(cx));
    }

    /// `VcsLogFileHistoryProvider.showFileHistory`: the history of a file, from the current branch or from a commit, at the commit
    /// `target` if there is one.
    pub(crate) fn show_file_history(
        &mut self,
        path: &MachinePath,
        revision: Option<String>,
        target: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The folder of a file that a commit deleted may be gone.
        let Some(repository) = path.ancestors().skip(1).find_map(|folder| crate::git::Repository::discover(folder, cx)) else { return };
        let Ok(relative) = path.strip_prefix(repository.root()) else { return };
        let (relative, repository_root, target) = (relative.to_owned(), repository.root().to_owned(), target.map(str::to_owned));
        let is_current = revision.is_none();
        // `VcsUtil.getLastCommitPath`: a file renamed since is known by its former name.
        let path = Box::pin(async move { if is_current { repository.last_commit_path(&relative).await } else { relative } });
        workers::detach(workers::then_in(path, self, window, cx, move |this, path, window, cx| {
            this.show_history_of(HistoryOf { repository_root: repository_root, path, revision }, target.as_deref(), window, cx);
        }));
    }

    fn show_history_of(&mut self, of: HistoryOf, target: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let log = self.log_view.read(cx).data().clone();
        let view = self.file_histories.update(cx, |histories, cx| histories.show(of, &log, window, cx));
        if let Some(target) = target {
            view.update(cx, |view, cx| view.go_to(target, cx));
        }
        self.select_history(&view, cx);
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        view.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// What the Git tool window has selected for actions on files: a history's file; in the log's table the repository's folder,
    /// and among a commit's changes the selected files.
    pub(super) fn files_of_vcs_tab(&self, window: &Window, cx: &App) -> Vec<MachinePathBuf> {
        if let Some(history) = self.shown_history(cx) {
            let of = history.read(cx).of();
            return Some(of.repository_root.join(&of.path)).filter(|path| files::exists(path, cx)).into_iter().collect();
        }
        self.shown_log().read(cx).selected_files(window, cx)
    }

    /// The commits of the history or the log, whichever is in front.
    pub(crate) fn shown_commit_table(&self, cx: &App) -> Entity<crate::commit_table::CommitTable> {
        match self.shown_history(cx) {
            Some(history) => history.read(cx).table().clone(),
            None => self.shown_log().read(cx).table().clone(),
        }
    }

    pub(super) fn history_request(
        &mut self,
        view: &Entity<FileHistoryView>,
        request: &HistoryRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let source = DiffSource::History(view.entity_id(), view.read(cx).of().file_name().into());
        match request {
            HistoryRequest::ContextMenu(position) => self.show_history_menu(view, *position, window, cx),
            HistoryRequest::ShowDiff(change) => {
                let chain = vec![change.clone()];
                self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, 0, source, window, cx));
            }
            HistoryRequest::PreviewDiff(change) => {
                let chain = vec![change.clone()];
                let event = crate::commit_view::PreviewChange { chain, index: 0, has_one_selected: true, from_refresh: false };
                self.editors.update(cx, |editors, cx| editors.update_preview(&event, source, window, cx));
            }
            HistoryRequest::Perform(id) => self.perform_on_history(view, id, window, cx),
            HistoryRequest::ShowInLog(hash) => {
                self.show_in_log(&crate::annotate::ShowRevisionInLog { hash: hash.clone(), path: None }, window, cx);
            }
            HistoryRequest::CommitNotShown(target, Some(hash)) => self.tell_not_in_history(view, target, hash, window, cx),
            HistoryRequest::CommitNotShown(target, None) => self.tell_commit_not_shown(target.clone(), None, window, cx),
            HistoryRequest::NotAHash(text) => self.tell_no_hash(text, cx),
        }
    }

    /// `FileHistoryUi.handleCommitNotFound`, for a commit that the log has.
    fn tell_not_in_history(
        &mut self,
        view: &Entity<FileHistoryView>,
        target: &CommitTarget,
        hash: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = |key: &str, args: &[&str]| crate::main_menu::log_message(key, args, cx);
        let history = view.read(cx);
        let is_filtered = history.has_branch_filter();
        let commit = target.presentation(cx);
        let key = if is_filtered { "file.history.commit.not.found.in.branch" } else { "file.history.commit.not.found" };
        let message = text(key, &[&commit, &history.of().file_name()]);
        let mut links = Vec::new();
        if is_filtered {
            let (view, target) = (view.downgrade(), target.clone());
            let show = move |_: &mut Window, cx: &mut App| {
                view.update(cx, |view, cx| view.go_to_among_all_branches(target.clone(), cx)).ok();
            };
            links.push(BalloonLink::action(text("file.history.commit.not.found.view.and.show.all.branches.link", &[]), show));
        }
        let (workbench, hash) = (cx.weak_entity(), hash.to_owned());
        let show = move |window: &mut Window, cx: &mut App| {
            let revision = crate::annotate::ShowRevisionInLog { hash: hash.clone(), path: None };
            workbench.update(cx, |this, cx| this.show_in_log(&revision, window, cx)).ok();
        };
        links.push(BalloonLink::action(text("file.history.commit.not.found.view.in.log.link", &[]), show));
        let kind = jolt_ui::notification_balloon::NotificationType::Warning;
        notify_in_tool_window(window, kind, "vcs.log.commit.not.found", "", &message, links, cx);
    }

    fn show_history_menu(
        &mut self,
        view: &Entity<FileHistoryView>,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let table = view.read(cx).table().clone();
        let commits = table.update(cx, |table, cx| table.action_commits(cx));
        let (known, view) = (self.in_log(commits, cx), view.clone());
        let show = move |this: &mut Self, of: InLog, window: &mut Window, cx: &mut Context<Self>| {
            this.show_history_menu_for(&view, &of, position, window, cx);
        };
        workers::then_in(known, self, window, cx, show).into_iter().for_each(gpui::Task::detach);
    }

    fn show_history_menu_for(
        &mut self,
        view: &Entity<FileHistoryView>,
        of: &InLog,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let commits = &of.commits;
        if commits.is_empty() {
            return;
        }
        let history = view.read(cx);
        let can_edit = self.can_edit(of, cx);
        let entries = present(ActionGroups::entries_at(CONTEXT_MENU, CONTEXT_MENU, cx), &|item| {
            match item.id.as_ref() {
                "Diff.ShowDiff" => item.text = history.compare_text(cx).unwrap_or_else(|| item.text.clone()),
                "Diff.ShowStandaloneDiff" => item.text = context_menus::STANDALONE_DIFF_TEXT.into(),
                "Vcs.Log.SelectInLog" => item.text = show_in_log_text(cx),
                _ => {}
            }
            match item.id.as_ref() {
                "Diff.ShowDiff"
                | "Diff.ShowStandaloneDiff"
                | "Vcs.GetVersion"
                | "Vcs.Log.OpenRepositoryVersion"
                | "Vcs.ShowDiffWithLocal"
                | "Vcs.Log.AnnotateRevisionAction"
                | SHOW_ALL_AFFECTED
                | "Vcs.Log.SelectInLog" => item.set_enabled(history.can_perform(&item.id, cx)),
                "Git.Fixup.To.Commit" | "Git.Squash.Into.Commit" => {
                    item.set_enabled(Editing::of_action(&item.id).is_some_and(&can_edit));
                    return commits.len() == 1;
                }
                _ => present_commit_action(item, commits),
            }
            true
        });
        drop(can_edit);
        let view = view.clone();
        ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |_, id, _, cx| view.update(cx, |view, cx| view.perform(&id, cx)),
            window,
            cx,
        );
    }

    /// An action of a history's menu or toolbar on its selected commits.
    fn perform_on_history(&mut self, view: &Entity<FileHistoryView>, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let history = view.read(cx);
        let version = history.selected_version(cx);
        let local = history.local_path();
        match (id, version) {
            ("Diff.ShowStandaloneDiff", _) => {
                let Some(change) = history.selected_change(cx) else { return };
                self.editors.update(cx, |editors, cx| editors.show_change_diff(vec![change], 0, DiffSource::Chain, window, cx));
            }
            ("Vcs.Log.OpenRepositoryVersion", Some(version)) => {
                self.editors.update(cx, |editors, cx| editors.open_repository_versions(vec![version], window, cx));
            }
            ("Vcs.ShowDiffWithLocal", Some(version)) => {
                let change = crate::change_diff::ChangeRequest::version_with_local(version, &local);
                self.editors.update(cx, |editors, cx| editors.show_change_diff(vec![change], 0, DiffSource::Chain, window, cx));
            }
            ("Vcs.Log.AnnotateRevisionAction", Some(version)) => {
                self.editors.update(cx, |editors, cx| editors.annotate_version(version, window, cx));
            }
            (SHOW_ALL_AFFECTED, _) => {
                let refs = history.refs().clone();
                if let Some(of) = history.affected_files(cx) {
                    self.show_affected_files(of, &refs, cx);
                }
            }
            // `GetVersionFromHistoryAction`: into the file that the history is of, wherever it was then.
            ("Vcs.GetVersion", Some(version)) => {
                self.get_versions(version.root, vec![WantedVersion::in_place(local, version.after)], None, |_, _, _| {}, window, cx)
            }
            ("Vcs.Log.SelectInLog", _) => {
                let table = history.table().read(cx);
                let Some(hash) = table.selection().min().and_then(|row| table.rows().hash(row)) else { return };
                self.show_in_log(&crate::annotate::ShowRevisionInLog { hash: hash.to_string(), path: None }, window, cx);
            }
            (id, _) => {
                let (table, id) = (history.table().clone(), id.to_owned());
                self.with_selected_commits(&table, window, cx, move |this, commits, window, cx| {
                    this.perform_on_commits(&id, commits, window, cx);
                });
            }
        }
    }
}
