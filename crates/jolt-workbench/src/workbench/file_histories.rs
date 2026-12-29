// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/history/VcsLogFileHistoryProviderImpl.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/TabbedShowHistoryAction.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/TabbedContentTabLabel.java

//! The tabs of the Git tool window: the log, and the histories of files, which share one.

use jolt_ui::list_popup::PopupWindow;
use jolt_ui::popup_menu::{ActionGroups, ContextMenu, present};
use jolt_ui::tool_window_balloon::BalloonLink;

use super::commit_actions::present_commit_action;
use super::commit_editing::Editing;
use super::content_tabs::HeaderTab;
use super::*;
use crate::contents::ContentManager;
use crate::editor_area::DiffSource;
use crate::file_history_view::{FileHistories, FileHistoryView, HistoryOf, HistoryRequest, SHOW_ALL_AFFECTED, show_in_log_text};
use crate::log_view::CommitTarget;

const CONTEXT_MENU: &str = "Vcs.FileHistory.ContextMenu";
/// The number of the histories' tab, after the log's.
pub(super) const VCS_HISTORIES: usize = 1;

impl Workbench {
    /// `VcsLogFileHistoryProvider.showFileHistory`: the history of a file, from the current branch or from a commit, at the commit
    /// `target` if there is one.
    pub(crate) fn show_file_history(
        &mut self,
        path: &Path,
        revision: Option<String>,
        target: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The folder of a file that a commit deleted may be gone.
        let Some(repository) = path.ancestors().skip(1).find_map(jolt_git::Repository::discover) else { return };
        let Ok(relative) = path.strip_prefix(repository.root()) else { return };
        let of = HistoryOf {
            repository_root: repository.root().to_owned(),
            // `VcsUtil.getLastCommitPath`: a file renamed since is known by its former name.
            path: if revision.is_none() { repository.last_commit_path(relative) } else { relative.to_owned() },
            revision,
        };
        let log = self.log_view.read(cx).data().clone();
        let view = self.file_histories.update(cx, |histories, cx| histories.show(of, &log, window, cx));
        if let Some(target) = target {
            view.update(cx, |view, cx| view.go_to(target, cx));
        }
        self.history_shown = true;
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        view.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Shows the log's tab rather than the histories'.
    pub(super) fn select_log_tab(&mut self, cx: &mut Context<Self>) {
        self.history_shown = false;
        cx.notify();
    }

    /// The history in the Git tool window's place, if it is selected there.
    pub(super) fn shown_history(&self, cx: &App) -> Option<Entity<FileHistoryView>> {
        let selected = || self.file_histories.read(cx).contents().selected().map(|tab| tab.view.clone());
        self.history_shown.then(selected).flatten()
    }

    /// What the Git tool window has selected for actions on files: a history's file; in the log's table the repository's folder,
    /// and among a commit's changes the selected files.
    pub(super) fn files_of_vcs_tab(&self, window: &Window, cx: &App) -> Vec<PathBuf> {
        if let Some(history) = self.shown_history(cx) {
            let of = history.read(cx).of();
            return Some(of.repository_root.join(&of.path)).filter(|path| path.exists()).into_iter().collect();
        }
        self.log_view.read(cx).selected_files(window, cx)
    }

    /// The commits of the history or the log, whichever is in front.
    pub(crate) fn shown_commit_table(&self, cx: &App) -> Entity<crate::commit_table::CommitTable> {
        match self.shown_history(cx) {
            Some(history) => history.read(cx).table().clone(),
            None => self.log_view.read(cx).table().clone(),
        }
    }

    /// The log's tab, and the histories' if there are any.
    pub(super) fn vcs_header_tabs(&self, cx: &App) -> (Vec<HeaderTab>, usize) {
        let histories = self.file_histories.read(cx);
        let group = |title| HeaderTab {
            is_closeable: true,
            pinned: Some(histories.is_pinned()),
            group: (histories.contents().tabs.len() > 1).then(|| FileHistories::group_name(cx)),
            ..HeaderTab::new(title)
        };
        let log = HeaderTab::new(self.log_view.read(cx).display_name().into());
        let tabs = std::iter::once(log).chain(histories.title(cx).map(group)).collect();
        (tabs, if self.shown_history(cx).is_some() { VCS_HISTORIES } else { 0 })
    }

    /// The header's tabs of the Git tool window (`ContentTabLabel`s): the log's, and the histories'.
    pub(super) fn vcs_tabs(&self, active: bool, cx: &Context<Self>) -> gpui::Div {
        let (tabs, selected) = self.vcs_header_tabs(cx);
        let several = tabs.len() > 1;
        let tab = |index: usize, tab: ContentTab| {
            // A content tab's `PopupHandler`: its own menu.
            div()
                .flex_none()
                .h_full()
                .flex()
                .items_center()
                .child(tab)
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.tool_options(VCS_TOOL_WINDOW, ToolMenu::Tab(index), event.position, window, cx)
                    }),
                )
                .into_any_element()
        };
        let history = self.shown_history(cx).is_some();
        let log = ContentTab::new("vcs-tab-log", self.log_view.read(cx).display_name())
            .selected(!history)
            .active(active)
            .multiple(several)
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                this.select_header_tab(VCS_TOOL_WINDOW, 0, window, cx);
                // `ContentTabLabel`: Alt closes the others.
                if event.modifiers().alt {
                    this.perform_on_header_tab(VCS_TOOL_WINDOW, 0, "close-others", window, cx);
                }
            }))
            // It can't be closed: the tool window goes, unless there is another tab.
            .on_close_click(cx.listener(move |this, event, window, cx| {
                if this.vcs_header_tabs(cx).0.len() == 1 {
                    this.header_close_click(VCS_TOOL_WINDOW, window_actions::HeaderPart::Tabs, event, window, cx)
                }
            }));
        let histories = self.file_histories.read(cx);
        let histories = histories.title(cx).map(|title| {
            let close = |this: &mut Self, cx: &mut Context<Self>| this.file_histories.update(cx, |histories, cx| histories.close_all(cx));
            let shown = ContentTab::new("vcs-tab-history", title)
                .selected(history)
                .active(active)
                .multiple(several)
                .closeable(
                    histories.is_pinned(),
                    cx.listener(move |this, _, _, cx| match this.file_histories.read(cx).is_pinned() {
                        true => this.file_histories.update(cx, |histories, cx| histories.toggle_pinned_tab(cx)),
                        false => close(this, cx),
                    }),
                )
                .on_close_click(cx.listener(move |this, _, _, cx| close(this, cx)))
                .on_click_bounds(
                    cx.processor(|this, bounds: gpui::Bounds<Pixels>, window, cx| this.select_history_tab(bounds, window, cx)),
                );
            let has_several = histories.contents().tabs.len() > 1;
            tab(VCS_HISTORIES, shown.choices(has_several))
        });
        let tabs = std::iter::once(tab(0, log)).chain(histories).collect();
        self.vcs_tab_strip.render(tabs, Some(selected), cx)
    }

    /// Runs an action of the menu of the log's tab or the histories'.
    pub(super) fn perform_on_vcs_tab(&mut self, index: usize, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.file_histories
            .update(cx, |histories, cx| if action == "pin" { histories.toggle_pinned_tab(cx) } else { histories.close_all(cx) });
        if action == "close-others" {
            self.select_header_tab(VCS_TOOL_WINDOW, index, window, cx);
        }
    }

    /// `TabbedContentTabLabel.selectContent`: the histories' tab, and with several of them their list under it.
    fn select_history_tab(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.select_header_tab(VCS_TOOL_WINDOW, VCS_HISTORIES, window, cx);
        // `PopupState.isRecentlyHidden`: the press of this click closed it.
        let just_closed = self.history_list_closed.get().is_some_and(|at| at.elapsed() < jolt_ui::popup_menu::RECENTLY);
        if self.file_histories.read(cx).contents().tabs.len() < 2 || just_closed {
            return;
        }
        let popup = self.file_histories.update(cx, |histories, cx| histories.list(cx));
        let origin = window.bounds().origin + content_tabs::under_tab(bounds, cx);
        let (this, main, closed_at) = (cx.weak_entity(), window.window_handle(), self.history_list_closed.clone());
        let chosen = move |id: Option<SharedString>, cx: &mut App| {
            closed_at.set(Some(std::time::Instant::now()));
            let Some(index) = id.and_then(|id| id.parse().ok()) else { return };
            let _ = main.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.file_histories.update(cx, |histories, cx| histories.select(index, cx));
                    this.select_header_tab(VCS_TOOL_WINDOW, VCS_HISTORIES, window, cx);
                })
            });
        };
        self.toolbar_popup = Some(PopupWindow::open_popup(popup, origin, window, chosen, cx));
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
            HistoryRequest::CommitNotShown(target, None) => self.tell_commit_not_shown(target.clone(), false, cx),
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
        let commits = view.read(cx).table().read(cx).action_commits();
        if commits.is_empty() {
            return;
        }
        let history = view.read(cx);
        let can_edit = self.can_edit(&commits, cx);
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
                _ => present_commit_action(item, &commits),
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
        let (commits, local) = (history.table().read(cx).action_commits(), history.local_path());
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
                if let Some((of, log)) = history.affected_files(cx) {
                    self.show_affected_files(of, log, cx);
                }
            }
            // `GetVersionFromHistoryAction`: into the file that the history is of, wherever it was then.
            ("Vcs.GetVersion", Some(version)) => {
                self.get_versions(version.root, vec![WantedVersion::in_place(local, version.after)], None, |_, _, _| {}, window, cx)
            }
            ("Vcs.Log.SelectInLog", _) => {
                let Some(commit) = commits.first() else { return };
                self.show_in_log(&crate::annotate::ShowRevisionInLog { hash: commit.hash.clone(), path: None }, window, cx);
            }
            (id, _) => self.perform_on_commits(id, commits, window, cx),
        }
    }
}
