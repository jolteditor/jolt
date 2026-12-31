// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/IdeVcsLogManager.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/IdeVcsProjectLog.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsLogNavigationUtil.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/VcsLogUiImpl.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/CollapseOrExpandGraphAction.java
// - plugins/git4idea/backend/src/ui/branch/dashboard/BranchesDashboardActions.kt

//! What a tab of the log asks of the workbench, and going to a commit in the log.

use jolt_protocol::ReadGitRefs;
use jolt_ui::popup_menu::MenuEntry;
use jolt_ui::tool_window_balloon::BalloonLink;

use super::*;
use crate::annotate::ShowRevisionInLog;
use crate::branches_popup::{RefsState, parse_ref_action, ref_menu, run_ref_action, toggle_favorite};
use crate::log_view::{CommitTarget, LogFilters, LogRequest};
use crate::main_menu::log_message;
use crate::workers;

impl Workbench {
    pub(super) fn log_request(&mut self, view: &Entity<GitLogView>, request: &LogRequest, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            LogRequest::ContextMenu(position) => self.show_log_menu(view, *position, cx),
            // `ContentMainUiHolder`: the tab takes the log's new name.
            LogRequest::DisplayNameChanged => cx.notify(),
            LogRequest::ChooseBranchToCompare => self.choose_branch_to_compare(view, window, cx),
            LogRequest::CompareBranches { branch, target, number } => {
                self.compare_branches(view.clone(), branch.clone(), target.clone(), *number, window, cx)
            }
            LogRequest::ComparisonEnded(branch) => view.update(cx, |view, cx| view.tell_comparison_ended(branch, window, cx)),
            LogRequest::CommitNotShown { target, filtered_out } => {
                let log = filtered_out.then(|| view.downgrade());
                self.tell_commit_not_shown(target.clone(), log, window, cx)
            }
            LogRequest::NotAHash(text) => self.tell_no_hash(text, cx),
            LogRequest::OpenInEditor => self.open_log_in_editor(view.read(cx).filters(), window, cx),
            LogRequest::CollapseBranches(collapses) => self.collapse_branches(view.clone(), *collapses, window, cx),
            LogRequest::BranchMenu { kind, name, position } => {
                let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
                let (view, kind, name, position) = (view.clone(), *kind, name.clone(), *position);
                let show = move |this: &mut Self, refs: RefsState, cx: &mut Context<Self>| {
                    let entries = ref_menu(kind, &name, &refs, cx);
                    let choose = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                        let Some((action, kind, name)) = parse_ref_action(&id) else { return };
                        let (repository, workbench, owner) = (repository.clone(), cx.weak_entity(), window.window_handle());
                        run_ref_action(repository, &refs, workbench, owner, action, kind, name, cx);
                    };
                    this.show_menu_in_log(&view, entries, position, choose, cx);
                };
                self.with_refs(show, cx);
            }
            LogRequest::ChangesMenu(position) => {
                let (entries, log) = (view.read(cx).changes_menu(cx), view.clone());
                let choose = move |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                    log.update(cx, |log, cx| log.perform_on_changes(&id, cx));
                };
                self.show_menu_in_log(view, entries, *position, choose, cx);
            }
            LogRequest::Files(request) => self.perform_on_files(request.clone(), window, cx),
            LogRequest::Perform(id) => {
                let (table, id) = (view.read(cx).table().clone(), id.clone());
                self.with_selected_commits(&table, window, cx, move |this, commits, window, cx| {
                    this.perform_on_commits(&id, commits, window, cx);
                });
            }
            LogRequest::CherryPick => {
                let table = view.read(cx).table().clone();
                self.with_selected_commits(&table, window, cx, |this, commits, _, cx| this.apply_commits(commits, true, cx));
            }
            LogRequest::BranchToolbar { action, refs, head } => self.perform_on_branches(action, refs, *head, window, cx),
        }
    }

    /// Has the branches and tags read, and does `then` with them. Not without a repository, or if the project isn't trusted.
    pub(super) fn with_refs(&mut self, then: impl FnOnce(&mut Self, RefsState, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let refs = workers::ask(&self.root, |folder| ReadGitRefs { folder }, cx);
        cx.spawn(async move |this, cx| {
            let Some(Some(refs)) = refs.await else { return };
            this.update(cx, |this, cx| {
                let refs = RefsState::of(&this.root.machine(), refs);
                then(this, refs, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Opens a menu in the window that shows the log.
    pub(super) fn show_menu_in_log(
        &self,
        view: &Entity<GitLogView>,
        entries: Vec<MenuEntry>,
        position: gpui::Point<Pixels>,
        on_choose: impl Fn(&mut Self, SharedString, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (workbench, view) = (cx.weak_entity(), view.clone());
        let choose = move |id: SharedString, window: &mut Window, cx: &mut App| {
            _ = workbench.update(cx, |this, cx| on_choose(this, id, window, cx));
        };
        let shown_in = self.window_of_log(&view, cx);
        cx.defer(move |cx| {
            _ = shown_in.update(cx, |_, window, cx| {
                view.update(cx, |log, cx| log.show_menu(entries, position, choose, window, cx));
            });
        });
    }

    /// `BranchesDashboardActions` from the branches toolbar: New Branch from HEAD or the selected branch, Delete of each selected
    /// ref, Toggle Favorite of each.
    fn perform_on_branches(
        &mut self,
        action: &str,
        refs: &[(jolt_git::RefKind, String)],
        head: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let owner = window.window_handle();
        let mut run = |action: &'static str, on: &[(jolt_git::RefKind, String)], cx: &mut Context<Self>| {
            let (repository, on) = (repository.clone(), on.to_vec());
            let run = move |_: &mut Self, state: RefsState, cx: &mut Context<Self>| {
                for (kind, name) in &on {
                    run_ref_action(repository.clone(), &state, cx.weak_entity(), owner, action, *kind, name, cx);
                }
            };
            self.with_refs(run, cx);
        };
        match action {
            "Git.New.Branch.In.Log" if head => self.create_new_branch(window, cx),
            "Git.New.Branch.In.Log" => run("GitCheckoutAsNewBranch", refs.first().map(std::slice::from_ref).unwrap_or_default(), cx),
            "Git.Delete.Branch" => run("GitDeleteRefAction", refs, cx),
            "Git.Toggle.Favorite" => {
                refs.iter().for_each(|(kind, name)| toggle_favorite(*kind, name, cx));
                self.log_view.update(cx, |log, cx| log.refresh(cx));
            }
            _ => {}
        }
    }

    /// Goes to a commit in the log: with a file in any of its tabs (`IdeVcsProjectLog.showCommit`), without taking the focus from
    /// the table's place until the file has it, else in the project's, whose row takes it (`showRevisionInMainLog`).
    pub(super) fn show_in_log(&mut self, revision: &ShowRevisionInLog, window: &mut Window, cx: &mut Context<Self>) {
        let target = CommitTarget { hash: revision.hash.clone(), path: revision.path.clone(), is_text: false };
        if target.path.is_none() {
            return self.show_in_tab(&self.log_view.clone(), target, window, cx);
        }
        let logs: Vec<_> = std::iter::once(self.shown_log()).chain(self.logs()).cloned().collect();
        cx.spawn_in(window, async move |this, cx| {
            let log = Self::log_with_commit(&logs, &target.hash, cx).await;
            this.update_in(cx, |this, window, cx| {
                let unfiltered = || logs.iter().find(|log| log.read(cx).filters().is_empty()).cloned();
                let log = match log.or_else(unfiltered) {
                    Some(log) => log,
                    None => this.open_log_tab(LogFilters::default(), window, cx),
                };
                this.show_in_tab(&log, target, window, cx);
                log.update(cx, |log, cx| log.focus_changes(window, cx));
            })
            .ok();
        })
        .detach();
    }

    fn show_in_tab(&mut self, log: &Entity<GitLogView>, target: CommitTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.select_log(log, cx);
        self.show_tool_window(VCS_TOOL_WINDOW, window, cx);
        log.update(cx, |log, cx| log.show_commit(target, cx));
    }

    /// `showCommitInLogTab`: the first tab that has the commit, the selected one before the project's. Else it is one without filters,
    /// or a new one. None that shows only the files that its filter affects.
    async fn log_with_commit(logs: &[Entity<GitLogView>], hash: &str, cx: &mut gpui::AsyncWindowContext) -> Option<Entity<GitLogView>> {
        for log in logs {
            let shows_commit = log.update(cx, |log, cx| {
                log.compared_paths().is_none().then(|| {
                    log.catch_up(cx);
                    log.shows_commit(hash, cx)
                })
            });
            if let Some(shows_commit) = shows_commit
                && shows_commit.await
            {
                return Some(log.clone());
            }
        }
        None
    }

    /// `CollapseOrExpandGraphAction.performLongAction`.
    fn collapse_branches(&mut self, view: Entity<GitLogView>, collapses: bool, window: &mut Window, cx: &mut Context<Self>) {
        let key = if collapses { "action.process.collapsing.linear.branches" } else { "action.process.expanding.linear.branches" };
        let shown = view.update(cx, |view, cx| view.collapse_all(collapses, cx));
        let work = async move |_: &mut gpui::AsyncWindowContext| _ = shown.await;
        self.run_modally_to_the_end(log_message(key, &[], cx), work, |_, (), _, _| {}, window, cx);
    }

    /// `VcsLogUiImpl.handleCommitNotFound`: a commit isn't there, or the filters of this `log` leave it out.
    pub(super) fn tell_commit_not_shown(
        &mut self,
        target: CommitTarget,
        log: Option<gpui::WeakEntity<GitLogView>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = |key: &str, args: &[&str]| log_message(key, args, cx);
        let commit = target.presentation(cx);
        let message = text(if log.is_some() { "vcs.log.commit.does.not.match" } else { "vcs.log.commit.not.found" }, &[&commit]);
        let links = log.map(|log| {
            let (again, main, this) = (target.clone(), window.window_handle(), cx.weak_entity());
            let reset = BalloonLink::action(text("vcs.log.commit.does.not.match.view.and.reset.link", &[]), move |_, cx| {
                log.update(cx, |log, cx| log.show_commit_without_filters(again.clone(), cx)).ok();
            });
            let in_tab = BalloonLink::action(text("vcs.log.commit.does.not.match.view.in.tab.link", &[]), move |_, cx| {
                let (target, this) = (target.clone(), this.clone());
                let show = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    let log = this.open_log_tab(LogFilters::default(), window, cx);
                    this.show_in_tab(&log, target, window, cx);
                };
                // The link's click is an update of the window itself.
                cx.defer(move |cx| _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| show(this, window, cx))));
            });
            [reset, in_tab]
        });
        let kind = jolt_ui::notification_balloon::NotificationType::Warning;
        let links = links.into_iter().flatten().collect();
        notify_in_tool_window(&cx.weak_entity(), kind, "vcs.log.commit.not.found", "", &message, links, cx);
    }

    /// `VcsLogNavigationUtil.jumpToHash`: a text to go to in the log or a history isn't a hash.
    pub(super) fn tell_no_hash(&mut self, text: &str, cx: &mut Context<Self>) {
        let message = log_message("vcs.log.string.is.not.a.hash", &[text], cx);
        let kind = jolt_ui::notification_balloon::NotificationType::Warning;
        notify_in_tool_window(&cx.weak_entity(), kind, "vcs.log.navigation.error", "", &message, Vec::new(), cx);
    }
}
