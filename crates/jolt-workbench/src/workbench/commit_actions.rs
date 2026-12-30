// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/VcsLogSingleCommitAction.java
// - platform/dvcs-impl/src/com/intellij/dvcs/ui/VcsLogOneCommitPerRepoAction.java
// - plugins/git4idea/backend/src/actions/GitCheckoutActionGroup.kt
// - plugins/git4idea/backend/src/actions/GitCreateTagAction.java
// - plugins/git4idea/backend/src/actions/GitPushUpToCommitAction.kt
// - plugins/git4idea/backend/src/log/action/GitCreateNewBranchFromCommitAction.kt
// - plugins/git4idea/backend/src/reset/GitResetAction.java
// - plugins/git4idea/backend/src/reset/GitResetOperation.java
// - plugins/git4idea/backend/src/reset/GitUncommitAction.java
// - plugins/git4idea/backend/src/ui/branch/GitLogBranchOperationsActionGroup.java
// - plugins/git4idea/backend/src/ui/branch/GitRebaseOntoCommitAction.kt

//! The log's menu for the selected commits, and what its entries do with them, the branch and the tags.

use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, Pixels, SharedString, WeakEntity, Window};
use jolt_git::{Commit, RefKind, ResetMode, UpdateFailure};
use jolt_protocol::ReadGitRefs;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::input_dialog::InputDialogOptions;
use jolt_ui::notification_balloon::{Notification, NotificationType, escape_html};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuItem, present};
use jolt_vcs_log::LogRefs;

use super::commit_editing::{Editing, InLog};
use super::{Workbench, notify, notify_error_with_details, notify_success};
use crate::branch_actions::{self, BranchAction};
use crate::branches_popup::{RefsState, parse_ref_action, quoted, ref_action_id, ref_menu, run_ref_action, truncate_branch_name};
use crate::change_diff::{ChangeRequest, short_hash};
use crate::change_patches::WantedVersion;
use crate::commit_files::FilesRequest;
use crate::commit_table::{GO_TO_CHILD, GO_TO_PARENT};
use crate::context_menus;
use crate::editor_area::DiffSource;
use crate::git::Repository;
use crate::log_refs;
use crate::log_view::GitLogView;
use crate::main_menu::message;
use crate::push_dialog::PushSource;
use crate::repository_browser::BROWSE_REPOSITORY;
use crate::reset_to_commit_dialog::ResetToCommitDialog;
use crate::smart_operation::Operation;
use crate::workers;
use jolt_protocol::GitHead;

const GIT: &str = "messages.GitBundle";
const LOG_MENU: &str = "Vcs.Log.ContextMenu";
const CHECKOUT_REVISION: &str = "Git.CheckoutRevision";
const REBASE_ONTO: &str = "GitRebaseOntoCommitAction";
const NEW_BRANCH: &str = "Git.CreateNewBranch.FromCommit";
/// Above so many branches or tags they go into a submenu together.
const MAX_BRANCH_GROUPS: usize = 2;
const MAX_TAG_GROUPS: usize = 1;
/// `GitVcsSettings.getResetMode`.
const RESET_MODE_KEY: &str = "Git.Settings.Reset.Mode";

/// What a reset is called where it asks and tells about itself (`GitResetOperation.OperationPresentation`).
struct ResetTexts {
    operation: &'static str,
    progress: &'static str,
    success: &'static str,
    failure: &'static str,
}

const RESET: ResetTexts = ResetTexts {
    operation: "git.reset.operation",
    progress: "git.reset.process",
    success: "git.reset.successful.notification.message",
    failure: "git.reset.failed.notification.title",
};
const UNDO_COMMIT: ResetTexts = ResetTexts {
    operation: "git.undo.action.operation",
    progress: "git.undo.action.undoing.last.commit.process",
    success: "git.undo.action.successful.notification.message",
    failure: "git.undo.action.failed.notification.title",
};

fn submenu(text: impl Into<SharedString>, entries: Vec<MenuEntry>) -> MenuEntry {
    MenuEntry::Item(MenuItem { submenu: Some(entries), ..MenuItem::new("DefaultActionGroup", text) })
}

fn entry(id: impl Into<SharedString>, text: impl Into<SharedString>) -> MenuEntry {
    MenuEntry::Item(MenuItem::new(id, text))
}

/// `GitLogBranchOperationsActionGroup` without its rebase: the actions of the commit's other branches and of its tags.
fn branch_operations(refs: &LogRefs, commit: &str, state: &RefsState, cx: &App) -> Vec<MenuEntry> {
    let is_current = |name: &str| refs.current_branch.as_deref() == Some(name);
    let all = refs.refs_of(commit);
    let (tags, branches): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| r.kind == RefKind::Tag);
    let branches: Vec<_> = branches.into_iter().filter(|r| r.kind != RefKind::LocalBranch || !is_current(&r.name)).collect();
    let groups = |refs: Vec<&jolt_git::Ref>, max: usize, one: &str, many: &str, actions: &dyn Fn(&jolt_git::Ref) -> Vec<MenuEntry>| {
        let together = refs.len() > max;
        let entries: Vec<MenuEntry> = refs
            .into_iter()
            .map(|r| {
                let name = truncate_branch_name(&r.name);
                submenu(if together { name } else { message(GIT, one, &[&name], cx) }, actions(r))
            })
            .collect();
        if together { vec![submenu(message(GIT, many, &[], cx), entries)] } else { entries }
    };
    let mut entries =
        groups(branches, MAX_BRANCH_GROUPS, "branches.branch.0", "branches.branches", &|r| ref_menu(r.kind, &r.name, state, cx));
    // `getCurrentBranchTruncatedPresentation`: HEAD's commit while no branch is checked out.
    let current = state.current.clone().or_else(|| state.head.clone()).unwrap_or_default();
    entries.extend(groups(tags, MAX_TAG_GROUPS, "branches.tag.0", "branches.tags", &|r| {
        let merge = message(GIT, "branches.merge.into", &[&quoted(&r.name), &quoted(&current)], cx);
        vec![
            entry(ref_action_id("GitMergeRefAction", RefKind::Tag, &r.name), merge),
            // IdeBundle `button.delete`.
            entry(ref_action_id("GitDeleteRefAction", RefKind::Tag, &r.name), "Delete"),
        ]
    }));
    entries
}

/// `GitCheckoutActionGroup`: the revision alone, or in a submenu after the commit's other local branches. IntelliJ would name
/// the revision, but its menu shows the action's own text.
fn checkout(branches: &[String]) -> MenuItem {
    let revision = MenuItem::new(CHECKOUT_REVISION, "Checkout Revision");
    if branches.is_empty() {
        return revision;
    }
    let branch = |name: &String| entry(ref_action_id("GitCheckoutAction", RefKind::LocalBranch, name), name.clone());
    let mut entries: Vec<MenuEntry> = branches.iter().map(branch).collect();
    entries.push(MenuEntry::Item(revision));
    MenuItem { submenu: Some(entries), ..MenuItem::new("Git.CheckoutGroup", "Checkout") }
}

/// `GitCreateNewBranchFromCommitAction.suggestBranchName`: what the commit's branches are called, if they agree.
fn suggested_name(refs: &LogRefs, commit: &str) -> String {
    let mut names = refs.refs_of(commit).into_iter().filter_map(|r| match r.kind {
        RefKind::LocalBranch => Some(r.name.as_str()),
        RefKind::RemoteBranch => r.name.split_once('/').map(|(_, name)| name),
        RefKind::Tag => None,
    });
    let first = names.next().unwrap_or_default();
    if names.all(|name| name == first) { first.to_owned() } else { String::new() }
}

/// What "Push All up to Here" pushes: the current branch if it has the commit, else the first local one that has.
fn push_source(refs: &LogRefs, containing: &[String], hash: String) -> PushSource {
    let is_local = |name: &String| refs.refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == *name);
    let current = refs.current_branch.as_ref().filter(|_| containing.iter().any(|name| name == "HEAD"));
    match current.or_else(|| containing.iter().find(|name| is_local(name))) {
        Some(branch) => PushSource::Revision { branch: branch.clone(), hash },
        None => PushSource::Detached(hash),
    }
}

const COMPARE_REVISIONS: &str = "Vcs.Log.CompareRevisions";
const COMPARE_WITH_LOCAL: &str = "Vcs.ShowDiffWithLocal";

/// How the log's and a history's menus show an action that takes the selected `commits`.
pub(super) fn present_commit_action(item: &mut MenuItem, commits: &[Commit]) {
    // `GitRevertAction` doesn't take merge commits.
    let merge = commits.iter().any(|commit| commit.parents.len() > 1);
    match item.id.as_ref() {
        "Vcs.CopyRevisionNumberAction" | context_menus::CREATE_PATCH => item.set_enabled(true),
        // `VcsCherryPickAction.update`: the Git cherry-picker's title (DvcsBundle `cherry.pick.action.text`).
        "Vcs.CherryPick" => {
            item.text = "Cherry-Pick".into();
            item.set_enabled(true);
        }
        // GitBundle `action.Git.Revert.In.Log.template.text`.
        "Git.Revert.In.Log" => {
            item.text = if commits.len() == 1 { "Revert Commit" } else { "Revert Commits" }.into();
            item.set_enabled(!merge);
        }
        "Git.Reset.In.Log" | "Git.PushUpToCommit" | "Git.CreateNewTag" | NEW_BRANCH => item.set_enabled(commits.len() == 1),
        _ => {}
    }
}

impl Workbench {
    /// The commits table's popup menu (`Vcs.Log.ContextMenu`). It has what can be done with the commit's branches.
    pub(super) fn show_log_menu(&mut self, view: &Entity<GitLogView>, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let (table, shown) = (view.read(cx).table().clone(), view.read(cx).refs().clone());
        let commits = table.update(cx, |table, cx| table.action_commits(cx));
        let (of, worker) = (self.in_log(commits, cx), workers::of_project(&self.root, cx));
        let known = Box::pin(async move {
            let of = of.await;
            let has_refs = matches!(&of.commits[..], [commit] if !shown.refs_of(&commit.hash).is_empty());
            let refs = if has_refs { worker.ask(ReadGitRefs { folder: worker.folder() }).await.flatten() } else { None };
            (of, refs.map(RefsState::of))
        });
        let view = view.clone();
        let show = move |this: &mut Self, (of, refs), cx: &mut Context<Self>| this.show_log_menu_with(&view, of, refs, position, cx);
        workers::then(known, self, cx, show).into_iter().for_each(gpui::Task::detach);
    }

    fn show_log_menu_with(
        &mut self,
        view: &Entity<GitLogView>,
        of: InLog,
        refs: Option<RefsState>,
        position: gpui::Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let log = view.read(cx);
        let commits = &of.commits;
        let Some(commit) = commits.first() else { return };
        let single = commits.len() == 1;
        let can_edit = self.can_edit(&of, cx);
        let is_head = log.refs().head.as_ref() == Some(&commit.hash);
        let count = commits.len();
        let entries = present(ActionGroups::entries_at(LOG_MENU, LOG_MENU, cx), &|item| {
            match item.id.as_ref() {
                "Git.CheckoutGroup" if !single => return false,
                "Git.CheckoutGroup" => *item = checkout(&log_refs::checkout_branches(log.refs(), &commit.hash)),
                // Its children, which the group had already.
                id if id == CHECKOUT_REVISION || id == "DefaultActionGroup" || parse_ref_action(id).is_some() => {}
                // `GitSingleCommitEditingAction`s (`Prohibited` unless one commit is selected) and Compare with Local
                // (`ShowDiffAfterWithLocalAction`'s log provider) hide for several commits.
                COMPARE_WITH_LOCAL
                | "Git.Uncommit"
                | "Git.Reword.Commit"
                | "Git.Fixup.To.Commit"
                | "Git.Squash.Into.Commit"
                | "Git.Interactive.Rebase"
                    if !single =>
                {
                    return false;
                }
                // The first commit has nothing to go back to: IntelliJ fails there.
                "Git.Uncommit" => {
                    let can_edit = commit.parents.len() == 1 && of.why_not_rewritable(cx).is_none();
                    item.set_enabled(can_edit && is_head);
                }
                "Git.Reword.Commit" => item.set_enabled(can_edit(Editing::Reword)),
                "Git.Interactive.Rebase" => item.set_enabled(can_edit(Editing::Rebase)),
                "Git.Fixup.To.Commit" => item.set_enabled(can_edit(Editing::Fixup)),
                "Git.Squash.Into.Commit" => item.set_enabled(can_edit(Editing::SquashInto)),
                // `CompareRevisionsFromLogAction`: two commits.
                COMPARE_REVISIONS if count != 2 => return false,
                COMPARE_REVISIONS | COMPARE_WITH_LOCAL => item.set_enabled(true),
                BROWSE_REPOSITORY => item.set_enabled(single),
                // `GitSquashLogAction`: hidden for one commit once the commits can be edited.
                "Git.Squash.Commits" => {
                    let can_edit = can_edit(Editing::Squash);
                    item.set_enabled(can_edit);
                    return !(can_edit && single);
                }
                // `GitDropLogAction`, once the commits can be edited, else the action's own text.
                "Git.Drop.Commits" => {
                    let can_edit = can_edit(Editing::Drop);
                    item.set_enabled(can_edit);
                    if can_edit {
                        item.text = message(GIT, "rebase.log.drop.action.custom.text", &[&count.to_string()], cx).into();
                    }
                }
                GO_TO_PARENT | GO_TO_CHILD => item.set_enabled(!log.table().read(cx).relatives(item.id == GO_TO_PARENT).is_empty()),
                _ => present_commit_action(item, commits),
            }
            true
        });
        drop(can_edit);
        // `Git.BranchOperationGroup`, before New Branch.
        let mut entries = entries;
        if single {
            let mut operations = Vec::new();
            if let Some(text) = log.rebase_onto_text(cx) {
                let mut item = MenuItem::new(REBASE_ONTO, text);
                item.set_enabled(log.refs().current_branch.is_some());
                operations.push(MenuEntry::Item(item));
            }
            if let Some(refs) = &refs {
                operations.extend(branch_operations(log.refs(), &commit.hash, refs, cx));
            }
            let is_new_branch = |entry: &MenuEntry| matches!(entry, MenuEntry::Item(item) if item.id == NEW_BRANCH);
            let at = entries.iter().position(is_new_branch).unwrap_or(entries.len());
            entries.splice(at..at, operations);
        }
        let (table, commits) = (log.table().clone(), of.commits);
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            GO_TO_PARENT | GO_TO_CHILD => {
                table.update(cx, |table, cx| table.go_to_relative(id == GO_TO_PARENT, window, cx));
            }
            id => this.perform_on_commits(id, commits.clone(), window, cx),
        };
        self.show_menu_in_log(view, entries, position, choose, cx);
    }

    /// Does something with a commit's files.
    pub(super) fn perform_on_files(&mut self, request: FilesRequest, window: &mut Window, cx: &mut Context<Self>) {
        match request {
            FilesRequest::StandaloneDiff(chain, index) => {
                self.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, DiffSource::Chain, window, cx));
            }
            FilesRequest::OpenVersions(changes) => {
                self.editors.update(cx, |editors, cx| editors.open_repository_versions(changes, window, cx));
            }
            FilesRequest::ShowHistory(path, revision) => self.show_file_history(&path, Some(revision), None, window, cx),
            FilesRequest::Edit(files) => self.edit_files(&files, window, cx),
            FilesRequest::CreatePatch { changes, copies: true } => self.copy_as_patch(changes, None, window, cx),
            FilesRequest::CreatePatch { changes, copies: false } => self.create_patch(changes, None, window, cx),
            FilesRequest::Apply { changes, reverse } => self.apply_changes(changes, reverse, window, cx),
            FilesRequest::GetVersions(changes) => {
                let Some(root) = changes.first().map(|change| change.root.clone()) else { return };
                let wanted = |change: ChangeRequest| {
                    let path = change.after.as_ref().or(change.before.as_ref()).map(|(_, path)| path.clone()).unwrap_or_default();
                    WantedVersion::in_place(path, change.after)
                };
                self.get_versions(root, changes.into_iter().map(wanted).collect(), None, |_, _, _| {}, window, cx);
            }
        }
    }

    /// An action of the log's or a history's menu on its selected commits.
    pub(super) fn perform_on_commits(&mut self, id: &str, commits: Vec<Commit>, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            // `CopyRevisionNumberAction`: the full hashes from the oldest, a space between them.
            "Vcs.CopyRevisionNumberAction" => {
                let hashes: Vec<&str> = commits.iter().rev().map(|commit| commit.hash.as_str()).collect();
                return jolt_ui::clipboard::write(hashes.join(" "), cx);
            }
            BROWSE_REPOSITORY => {
                if let [commit] = &commits[..] {
                    self.browse_repository(commit.hash.clone(), cx);
                }
                return;
            }
            "Vcs.CherryPick" => return self.apply_commits(commits, true, cx),
            "Git.Revert.In.Log" => return self.apply_commits(commits, false, cx),
            context_menus::CREATE_PATCH => return self.create_patch_of_commits(commits, window, cx),
            COMPARE_REVISIONS | COMPARE_WITH_LOCAL => return self.compare_commits(&commits, cx),
            _ => {}
        }
        if let Some(editing) = Editing::of_action(id) {
            let edit = move |this: &mut Self, of: InLog, window: &mut Window, cx: &mut Context<Self>| {
                // By its key it comes for any commits.
                if this.can_edit(&of, cx)(editing) {
                    this.edit_commits(editing, of, window, cx);
                }
            };
            return self.with_log(commits, window, cx, edit);
        }
        let ([commit], Some(repository)) = (&commits[..], Repository::discover(&self.root, cx)) else { return };
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        if parse_ref_action(id).is_some() {
            let id = id.to_owned();
            let run = move |_: &mut Self, refs: RefsState, cx: &mut Context<Self>| {
                let Some((action, kind, name)) = parse_ref_action(&id) else { return };
                run_ref_action(repository, &refs, workbench, handle, action, kind, name, cx);
            };
            return self.with_refs(run, cx);
        }
        match id {
            CHECKOUT_REVISION => branch_actions::run(repository, BranchAction::Checkout(commit.hash.clone()), handle, workbench, cx),
            REBASE_ONTO => {
                let onto = commit.hash.clone();
                self.with_info(repository, window, cx, move |_, repository, info, _, cx| {
                    let Some(current) = info.head.branch else { return };
                    branch_actions::run(repository, BranchAction::RebaseOnto { current, onto }, handle, workbench, cx);
                })
            }
            NEW_BRANCH => {
                let title = message(GIT, "action.Git.New.Branch.dialog.title", &[short_hash(&commit.hash)], cx);
                let name = suggested_name(self.log_view.read(cx).refs(), &commit.hash);
                self.new_branch_from(repository, commit.hash.clone(), title.into(), name, window, cx)
            }
            "Git.CreateNewTag" => self.new_tag_on(repository, commit.hash.clone(), window, cx),
            "Git.PushUpToCommit" => {
                let hash = commit.hash.clone();
                let push = move |this: &mut Self, of: InLog, window: &mut Window, cx: &mut Context<Self>| {
                    this.push_branch(Some(push_source(&of.refs, &of.with_first, hash)), window, cx);
                };
                self.with_log(commits, window, cx, push);
            }
            "Git.Reset.In.Log" => self.reset_to(repository, commit, window, cx),
            "Git.Uncommit" => {
                let undo = move |this: &mut Self, of: InLog, window: &mut Window, cx: &mut Context<Self>| {
                    this.undo_commit(repository, of, window, cx);
                };
                self.with_log(commits, window, cx, undo);
            }
            _ => log::info!("action {id} is not ported yet"),
        }
    }

    /// Goes on with the commits and what the project's log knows of them.
    fn with_log(
        &mut self,
        commits: Vec<Commit>,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, InLog, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let known = self.in_log(std::future::ready(commits), cx);
        workers::then_in(known, self, window, cx, go_on).into_iter().for_each(gpui::Task::detach);
    }

    /// `GitCreateTagAction.createNewTag`: asks for a tag's name, and makes it.
    fn new_tag_on(&mut self, repository: Repository, commit: String, window: &mut Window, cx: &mut Context<Self>) {
        let title = message(GIT, "git.new.tag.dialog.title", &[&commit], cx);
        let workbench = cx.weak_entity();
        let make = move |name: String, cx: &mut App| {
            let task = workbench.update(cx, |this, cx| {
                // `GitCreateNewTagOperation` in `GitBrancherImpl.createNewTag`'s task.
                let progress = message(GIT, "branch.checking.out.new.branch.process", &[&name], cx);
                let (repository, name) = (repository.clone(), name.clone());
                this.run_in_background(progress, String::new(), async move { repository.here().create_tag_on(&name, &commit) }, cx)
            });
            let Ok(task) = task else { return };
            let (workbench, root) = (workbench.clone(), repository.root().display().to_string());
            cx.spawn(async move |cx| {
                let result = task.await;
                cx.update(|cx| {
                    if let Err(error) = result {
                        let title = message(GIT, "branch.worker.could.not.create.tag", &[&name, "1", &root], cx);
                        notify_error_with_details(&workbench, "git.tag.not.created", &title, &error.presentable(), cx);
                    }
                    workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
                });
            })
            .detach();
        };
        InputDialogOptions::new(title, message(GIT, "git.new.tag.dialog.tag.name.label", &[], cx))
            .question()
            .accepts(|name| !name.is_empty() && !name.contains(char::is_whitespace))
            .show(window, make, cx);
    }

    /// `GitResetAction`: asks how to reset the current branch to `commit`, and does it.
    fn reset_to(&mut self, repository: Repository, commit: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        let commit = commit.clone();
        self.with_info(repository, window, cx, move |this, repository, info, window, cx| {
            this.reset_to_dialog(repository, info.head, &commit, window, cx);
        });
    }

    fn reset_to_dialog(&mut self, repository: Repository, head: GitHead, commit: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        let saved = jolt_settings::ProjectProperties::get(&self.root, RESET_MODE_KEY);
        let mode = saved.as_ref().and_then(|mode| ResetMode::of_name(mode.as_str()?)).unwrap_or_default();
        let content = cx.new(|cx| ResetToCommitDialog::new(head, commit, mode, cx));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let options = DialogOptions {
            buttons: vec![
                DialogButton::new("Cancel"),
                DialogButton::default(crate::main_menu::control_text(GIT, "git.reset.button", &[], cx)),
            ],
            help: Some("git.new.reset.dialog"),
            ..DialogOptions::new(message(GIT, "git.reset.dialog.title", &[], cx), content.clone(), content_size)
        };
        let (root, hash) = (self.root.clone(), commit.hash.clone());
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let done = move |closed, cx: &mut App| {
            if closed != DialogResult::Button(1) {
                return;
            }
            let mode = content.read(cx).mode();
            jolt_settings::ProjectProperties::set(&root, RESET_MODE_KEY, mode.name().into());
            cx.spawn(async move |cx| _ = reset(repository, mode, hash, RESET, handle, workbench, cx).await).detach();
        };
        DialogWrapper::open(options, window, done, cx);
    }

    /// `GitUncommitAction`: takes the last commit back, leaving its changes staged and its message for the next one.
    fn undo_commit(&mut self, repository: Repository, of: InLog, window: &mut Window, cx: &mut Context<Self>) {
        self.with_info(repository, window, cx, move |this, repository, info, window, cx| {
            this.undo_commit_at(repository, info.head, of, window, cx);
        });
    }

    fn undo_commit_at(&mut self, repository: Repository, head: GitHead, of: InLog, window: &mut Window, cx: &mut Context<Self>) {
        // `actionPerformedAfterChecks`: it may have been pushed since, or another be the last one now.
        let problem = of.why_not_rewritable(cx);
        let Some(commit) = of.commits.into_iter().next() else { return };
        let problem = problem.or_else(|| {
            let is_last = head.commit.as_ref() == Some(&commit.hash);
            (!is_last).then(|| message(GIT, "git.undo.action.description", &[], cx))
        });
        if let Some(problem) = problem {
            let options = AlertOptions {
                title: message(GIT, "git.undo.action.cant.undo.commit.failure", &[], cx).into(),
                message: problem.into(),
                options: vec!["OK".into()],
                default: 0,
                icon: AlertIcon::Error,
                do_not_ask: None,
                help: None,
            };
            return AlertDialog::show(options, window, |_, _| {}, cx);
        }
        let Some(parent) = commit.parents.first().cloned() else { return };
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        cx.spawn(async move |_, cx| {
            if reset(repository, ResetMode::Soft, parent, UNDO_COMMIT, handle, workbench.clone(), cx).await {
                let give_back = |this: &mut Self, cx: &mut Context<Self>| {
                    this.commit_view.update(cx, |view, cx| view.set_commit_message(&commit.message, cx));
                };
                workbench.update(cx, give_back).ok();
            }
        })
        .detach();
    }
}

/// `GitResetOperation.execute`: whether the branch is at `commit` now.
async fn reset(
    repository: Repository,
    mode: ResetMode,
    commit: String,
    texts: ResetTexts,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut AsyncApp,
) -> bool {
    let (name, progress) = cx.update(|cx| (message(GIT, texts.operation, &[], cx), message(GIT, texts.progress, &[], cx)));
    let force = Some("git.reset.hard.button");
    let operation = Operation { repository, name, force, progress, window, workbench: workbench.clone() };
    let attempt =
        move |repository: &Repository, force: bool| repository.here().reset_head(if force { ResetMode::Hard } else { mode }, &commit);
    let result = operation.run(attempt, cx).await;
    let is_done = result.is_ok();
    operation.in_window(cx, |_, _, cx| match result {
        Ok(()) => notify_success(&cx.weak_entity(), "git.reset.successful", "", &message(GIT, texts.success, &[], cx), cx),
        // Also when the user gave it up.
        Err(refused) => notify(&cx.weak_entity(), failure_notification(&refused.failure, &message(GIT, texts.failure, &[], cx)), cx),
    });
    workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
    is_done
}

/// `GitResetOperation.formErrorReport`, for one repository.
fn failure_notification(failure: &UpdateFailure, title: &str) -> Notification {
    let errors = escape_html(&failure.presentable()).replace('\n', "<br/>");
    let content = format!("<code>{errors}</code>");
    let mut notification = Notification::new("Vcs Important Notifications", title.to_owned(), content, NotificationType::Error);
    notification.display_id = Some("git.reset.failed".into());
    notification.sticky = true;
    notification
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_a(name: &str, kind: RefKind) -> jolt_git::Ref {
        jolt_git::Ref { name: name.into(), kind, target: "a".into(), upstream: None }
    }

    fn log_refs(refs: Vec<jolt_git::Ref>) -> LogRefs {
        LogRefs { refs, remotes: vec!["origin".into()], current_branch: Some("main".into()), ..Default::default() }
    }

    fn texts(entries: &[MenuEntry]) -> Vec<String> {
        let text = |entry: &MenuEntry| match entry {
            MenuEntry::Item(item) => item.text.to_string(),
            _ => "-".to_owned(),
        };
        entries.iter().map(text).collect()
    }

    fn children(entry: &MenuEntry) -> &[MenuEntry] {
        match entry {
            MenuEntry::Item(MenuItem { submenu: Some(entries), .. }) => entries,
            _ => &[],
        }
    }

    #[test]
    fn a_new_branch_is_called_as_those_of_its_commit() {
        use RefKind::{LocalBranch, RemoteBranch, Tag};
        let name = |refs| suggested_name(&log_refs(refs), "a");
        assert_eq!(name(vec![at_a("origin/x/y", RemoteBranch), at_a("v1", Tag)]), "x/y");
        assert_eq!(name(vec![at_a("x", LocalBranch), at_a("origin/x", RemoteBranch)]), "x");
        assert_eq!(name(vec![at_a("x", LocalBranch), at_a("origin/y", RemoteBranch)]), "");
        assert_eq!(name(vec![at_a("v1", Tag)]), "");
    }

    #[test]
    fn a_branch_with_the_commit_is_pushed() {
        use RefKind::{LocalBranch, RemoteBranch};
        let refs = log_refs(vec![at_a("fix", LocalBranch), at_a("main", LocalBranch), at_a("origin/new", RemoteBranch)]);
        let source = |containing: &[&str]| {
            let containing: Vec<String> = containing.iter().map(|name| name.to_string()).collect();
            push_source(&refs, &containing, "a".to_owned())
        };
        let up_to = |branch: &str| PushSource::Revision { branch: branch.to_owned(), hash: "a".to_owned() };
        assert_eq!(source(&["HEAD", "fix", "main"]), up_to("main"));
        assert_eq!(source(&["origin/new", "fix"]), up_to("fix"));
        assert_eq!(source(&["origin/new"]), PushSource::Detached("a".to_owned()));
    }

    #[test]
    fn branches_to_check_out_come_before_the_revision() {
        assert_eq!((checkout(&[]).text.as_ref(), checkout(&[]).submenu.is_none()), ("Checkout Revision", true));
        let group = MenuEntry::Item(checkout(&["fix".to_owned()]));
        assert_eq!(texts(children(&group)), ["fix", "Checkout Revision"]);
        let MenuEntry::Item(branch) = &children(&group)[0] else { panic!("an entry") };
        assert_eq!(parse_ref_action(&branch.id), Some(("GitCheckoutAction", RefKind::LocalBranch, "fix")));
    }

    #[gpui::test]
    fn many_branches_and_tags_go_into_a_submenu(cx: &mut gpui::TestAppContext) {
        use RefKind::{LocalBranch, RemoteBranch, Tag};
        cx.update(crate::test_support::load_texts);
        let state = RefsState { current: Some("main".into()), ..Default::default() };
        cx.update(|cx| {
            let few =
                log_refs(vec![at_a("main", LocalBranch), at_a("fix", LocalBranch), at_a("origin/fix", RemoteBranch), at_a("v1", Tag)]);
            let entries = branch_operations(&few, "a", &state, cx);
            assert_eq!(texts(&entries), ["Branch 'fix'", "Branch 'origin/fix'", "Tag 'v1'"]);
            assert_eq!(texts(children(&entries[2])), ["Merge 'v1' into 'main'", "Delete"]);
            let many = [at_a("a", LocalBranch), at_a("b", LocalBranch), at_a("c", LocalBranch), at_a("v1", Tag), at_a("v2", Tag)];
            let entries = branch_operations(&log_refs(many.to_vec()), "a", &state, cx);
            assert_eq!(texts(&entries), ["Branches", "Tags"]);
            assert_eq!((texts(children(&entries[0])), texts(children(&entries[1])).len()), (vec!["a".into(), "b".into(), "c".into()], 2));
        });
    }
}
