// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/GitBrancherImpl.java
// - plugins/git4idea/backend/src/branch/GitCheckoutOperation.java
// - plugins/git4idea/backend/src/branch/GitCreateBranchOperation.kt
// - plugins/git4idea/backend/src/branch/GitMergeOperation.java
// - plugins/git4idea/backend/src/branch/GitDeleteBranchOperation.java
// - plugins/git4idea/backend/src/branch/GitRenameBranchOperation.java
// - plugins/git4idea/backend/src/ui/branch/GitBranchActionsUtil.kt (updateBranches)
// - plugins/git4idea/backend/src/ui/branch/GitRemoteBranchCheckoutUtil.kt
// - plugins/git4idea/backend/src/rebase/GitRebaseProcess.java (notifySuccess)

//! The branch operations the Branches popup runs (`GitBrancher`): checking a branch out (a remote
//! one into a local branch tracking it), rebasing, merging, deleting (with a way back) and
//! renaming, each reported as IntelliJ reports it.

use std::path::{Path, PathBuf};

use futures::channel::oneshot;
use gpui::{AnyWindowHandle, App, AppContext as _, AsyncApp, WeakEntity};
use jolt_git::{Checkout, DeleteFailure, Ref, RefKind, UpdateFailure};
use jolt_ui::alert_dialog::AlertDialog;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};

use crate::git::Repository;
use crate::main_menu::message;
use crate::smart_operation::{Operation, Refused};
use crate::workbench::{Workbench, notify, notify_error, notify_error_with_details, notify_success, notify_success_with_links};
use jolt_protocol::GitInfo;

/// A branch operation and the branch it acts on.
#[derive(Clone, Debug)]
pub(crate) enum BranchAction {
    Checkout(String),
    /// Any reference checked out with HEAD detached (`GitCheckoutFromInputAction`).
    CheckoutDetached(String),
    /// The branch checked out, then updated from the branch it tracks (`checkoutAndUpdate`).
    CheckoutAndUpdate(String),
    /// A branch that isn't checked out fast-forwarded to the branch it tracks (`updateBranches`):
    /// its remote and the remote branch's name there.
    UpdateBranch {
        branch: String,
        remote: String,
        remote_branch: String,
    },
    /// A remote branch checked out into a new local branch tracking it.
    CheckoutRemote(String),
    /// A new branch at a commit checked out, to which `reset` takes one of that name that is there already.
    CheckoutNew {
        name: String,
        start: String,
        reset: bool,
    },
    /// A new branch at a commit, over one of that name if `force` is set.
    Create {
        name: String,
        start: String,
        force: bool,
    },
    /// The branch checked out and rebased onto the current one (`rebaseOnCurrent`).
    CheckoutAndRebase {
        branch: String,
        current: String,
    },
    /// The current branch rebased onto the branch.
    RebaseOnto {
        current: String,
        onto: String,
    },
    /// The branch merged into the current one.
    Merge {
        branch: String,
        current: String,
    },
    Delete(String),
    /// A remote branch deleted from its remote, and the local branches tracking it if asked.
    DeleteRemote {
        branch: String,
        tracking: Vec<String>,
    },
    Rename {
        old: String,
        new: String,
        unset_upstream: bool,
    },
}

const GIT: &str = "messages.GitBundle";
/// `BRANCH_OPERATION_SUCCESS` and `BRANCH_OPERATION_ERROR`.
const SUCCESS: &str = "git.branch.operation.success";
const ERROR: &str = "git.branch.operation.error";
/// `BRANCHES_UPDATE_SUCCESSFUL`.
const UPDATED: &str = "git.branches.update.successful";

fn code(text: &str) -> String {
    format!("<code>{}</code>", escape_html(text))
}

/// What `action` checks out, if that is all it does at first.
fn checkout_of(refs: &[Ref], action: &BranchAction) -> Option<Checkout> {
    Some(match action {
        BranchAction::Checkout(name) | BranchAction::CheckoutAndUpdate(name) => Checkout::Reference(name.clone()),
        BranchAction::CheckoutDetached(reference) => Checkout::Detached(reference.clone()),
        BranchAction::CheckoutNew { name, start, reset } => Checkout::NewBranch { name: name.clone(), start: start.clone(), reset: *reset },
        // `GitRemoteBranchCheckoutUtil`: the local branch has the remote one's name without its remote, and may be there already.
        BranchAction::CheckoutRemote(remote_branch) => {
            let name = remote_branch.split_once('/').map_or(remote_branch.as_str(), |(_, name)| name).to_owned();
            if refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == name) {
                Checkout::Reference(name)
            } else {
                Checkout::NewBranch { name, start: remote_branch.clone(), reset: false }
            }
        }
        _ => return None,
    })
}

/// `GitCheckoutOperation`: checks `target` out and tells about it. Whether that went well.
async fn check_out(
    repository: Repository,
    target: Checkout,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut AsyncApp,
) -> bool {
    // `getRefPresentation`: a detached one isn't told from another.
    let (start, done, progress) = cx.update(|cx| {
        let text = |key: &str, args: &[&str]| message(GIT, key, args, cx);
        match &target {
            Checkout::Reference(name) | Checkout::Detached(name) => {
                (name.clone(), text("checkout.operation.checked.out", &[&code(name)]), text("branch.checking.out.process", &[name]))
            }
            Checkout::NewBranch { name, start, .. } => (
                start.clone(),
                text("checkout.operation.checked.out.new.branch.from", &[&code(name), &code(start)]),
                text("branch.checking.out.branch.from.process", &[name, start]),
            ),
        }
    });
    let name = cx.update(|cx| message(GIT, "checkout.operation.name", &[], cx));
    let operation = Operation { repository, name, force: Some("checkout.operation.force.checkout"), progress, window, workbench };
    let shared = target.clone();
    let mut done_well = operation.run(move |repository, force| repository.here().checkout(&target, force), cx).await;
    if let Err(Refused { failure: UpdateFailure::InUse { branch, folder, .. }, .. }) = &done_well {
        // `checkoutIgnoringOtherWorktreeOrNotify`.
        match ask_about_worktree(&operation, branch, folder, cx).await {
            Some(0) => done_well = operation.run(move |repository, force| repository.here().checkout_shared(&shared, force), cx).await,
            Some(1) => {
                let folder = folder.clone();
                cx.update(|cx| crate::open_or_activate(folder, cx));
                return false;
            }
            _ => return false,
        }
    }
    match done_well {
        Ok(()) => {
            operation.in_window(cx, |_, _, cx| notify_success(&cx.weak_entity(), SUCCESS, "", &done, cx));
            true
        }
        Err(refused) => {
            let title = cx.update(|cx| message(GIT, "checkout.operation.could.not.checkout.error.title", &[&start], cx));
            operation.tell(refused, &title, cx);
            false
        }
    }
}

/// `showCheckoutBranchInOtherWorktreeDialog`: whether to check `branch` out anyway, or to open the worktree in `folder` that has it.
async fn ask_about_worktree(operation: &Operation, branch: &str, folder: &Path, cx: &mut AsyncApp) -> Option<usize> {
    let options = crate::worktree_operations::conflict(branch, folder, &["Checkout Anyway", "Open Existing Worktree", "&Cancel"]);
    let (answer, answered) = oneshot::channel();
    operation.in_window(cx, |_, window, cx| {
        AlertDialog::show(options, window, move |choice: Option<usize>, _: &mut App| _ = answer.send(choice), cx);
    });
    answered.await.ok().flatten()
}

/// `GitMergeOperation`: merges `branch` into the current one, called `current`, and tells about it.
async fn merge(
    repository: Repository,
    branch: String,
    current: String,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut AsyncApp,
) {
    let up_to_date = {
        let (repository, branch) = (repository.clone(), branch.clone());
        // Git finds nothing to merge when the branch has no commit that HEAD lacks.
        cx.background_spawn(async move { repository.count_commits(&format!("HEAD..{branch}")).await == Some(0) }).await
    };
    let (name, progress) =
        cx.update(|cx| (message(GIT, "merge.operation.name", &[], cx), message(GIT, "branch.merging.process", &[&branch], cx)));
    let operation = Operation { repository, name, force: None, progress, window, workbench: workbench.clone() };
    let merged = branch.clone();
    match operation.run(move |repository, _| repository.here().merge_branch(&merged, &[]), cx).await {
        Ok(()) => {
            let refs = operation.repository.refs().await.unwrap_or_default();
            operation.in_window(cx, |_, window, cx| {
                report_merged(&operation.repository, &refs, &branch, &current, up_to_date, workbench, window, cx);
            });
        }
        // `MyMergeConflictResolver.notifyUnresolvedRemain`, without the conflicts dialog before it.
        Err(Refused { failure: UpdateFailure::Conflicts, .. }) => operation.in_window(cx, |_, _, cx| {
            let title = message(GIT, "merge.operation.branch.merged.with.conflicts", &[&branch], cx);
            let mut notification = Notification::new("Vcs Important Notifications", title, "", NotificationType::Warning);
            notification.display_id = Some("git.cannot.resolve.conflict".into());
            notification.sticky = true;
            let resolve = message(GIT, "action.NotificationAction.text.resolve", &[], cx);
            notification.actions.push(NotificationAction::unported(resolve));
            notify(&cx.weak_entity(), notification, cx);
        }),
        Err(refused) => {
            let title = cx.update(|cx| message(GIT, "merge.operation.could.not.merge.branch", &[&branch], cx));
            operation.tell(refused, &title, cx);
        }
    }
}

/// `GitMergeOperation.notifySuccess`: for a local branch that isn't protected, with a way to delete it
/// (`GitMergeRefAction.deleteOnMerge`: `PROPOSE`).
#[allow(clippy::too_many_arguments)]
fn report_merged(
    repository: &Repository,
    refs: &[Ref],
    branch: &str,
    current: &str,
    up_to_date: bool,
    workbench: WeakEntity<Workbench>,
    window: &gpui::Window,
    cx: &mut App,
) {
    let text = if up_to_date {
        message(GIT, "merge.operation.already.up.to.date", &[], cx)
    } else {
        format!("Merged {} to {}", code(branch), code(current))
    };
    let local = refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == branch);
    let protected = crate::push_dialog::is_branch_protected(branch, &crate::update_process::git_options(cx).protected_branches);
    if !local || protected {
        return notify_success(&workbench, SUCCESS, "", &text, cx);
    }
    let (repository, name, handle, project) = (repository.clone(), branch.to_owned(), window.window_handle(), workbench.clone());
    let link = jolt_ui::tool_window_balloon::BalloonLink::action(format!("Delete {branch}"), move |_, cx| {
        run(repository.clone(), BranchAction::Delete(name.clone()), handle, workbench.clone(), cx)
    });
    notify_success_with_links(&project, "git.delete.branch.on.merge", "", &text, vec![link], cx);
}

/// Runs `action` in the background, then reports it in the window and refreshes the views.
pub(crate) fn run(repository: Repository, action: BranchAction, window: AnyWindowHandle, workbench: WeakEntity<Workbench>, cx: &mut App) {
    cx.spawn(async move |cx| {
        let refs = repository.refs().await.unwrap_or_default();
        cx.update(|cx| start(repository, &refs, action, window, workbench, cx));
    })
    .detach();
}

fn start(
    repository: Repository,
    refs: &[Ref],
    action: BranchAction,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) {
    let refresh = {
        let workbench = workbench.clone();
        move |cx: &mut AsyncApp| _ = workbench.update(cx, |this, cx| this.refresh_branch(cx))
    };
    if let BranchAction::Merge { branch, current } = action {
        cx.spawn(async move |cx| {
            merge(repository, branch, current, window, workbench, cx).await;
            refresh(cx);
        })
        .detach();
        return;
    }
    if let Some(target) = checkout_of(refs, &action) {
        cx.spawn(async move |cx| {
            let is_done = check_out(repository.clone(), target, window, workbench.clone(), cx).await;
            refresh(cx);
            // `updateBranches`: `GitUpdateExecutionProcess` with the settings' method, for the branch that is the current one now.
            if is_done && matches!(action, BranchAction::CheckoutAndUpdate(_)) {
                cx.update(|cx| {
                    let method = crate::update_process::UpdateMethod::saved(cx);
                    crate::workbench::run_update(repository, method, workbench, cx);
                });
            }
        })
        .detach();
        return;
    }
    // The deleted branch's tip, for its restore (`myDeletedBranchTips`), and the branch it
    // tracked, offered for deletion too where no other branch tracks it and it isn't protected
    // (`notifySuccess`).
    let (tip, tracked) = match &action {
        BranchAction::Delete(name) => {
            let local = refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == *name);
            let tracked = local.and_then(|r| r.upstream.clone()).filter(|(remote, upstream)| {
                let others = refs.iter().any(|r| {
                    r.kind == RefKind::LocalBranch && r.name != *name && r.upstream.as_ref().is_some_and(|(_, other)| other == upstream)
                });
                let short = upstream.strip_prefix(&format!("{remote}/")).unwrap_or(upstream);
                !others && !crate::push_dialog::is_branch_protected(short, &crate::update_process::git_options(cx).protected_branches)
            });
            (local.map(|r| r.target.clone()), tracked.map(|(_, upstream)| upstream))
        }
        _ => (None, None),
    };
    let task = {
        let repository = repository.clone();
        let action = action.clone();
        cx.background_spawn(async move { execute(&repository, &action) })
    };
    cx.spawn(async move |cx| {
        let outcome = task.await;
        cx.update(|cx| {
            report(&repository, &action, outcome, tip, tracked, workbench, cx);
        });
        refresh(cx);
    })
    .detach();
}

/// What an operation did: its message for success, or the error.
enum Outcome {
    Done {
        unmerged: bool,
    },
    /// The remote branch deleted, and the local ones deleted with it.
    DeletedRemote(Vec<String>),
    /// The branch updated in this many other worktrees that have it checked out.
    UpdatedElsewhere(usize),
    /// The branch not updated in the worktree in this folder.
    NotUpdatedAt(PathBuf),
    Failed(String),
}

fn execute(repository: &Repository, action: &BranchAction) -> Outcome {
    let done = Outcome::Done { unmerged: false };
    let failed = |error: jolt_git::Error| Outcome::Failed(error.to_string());
    match action {
        // `check_out` and `merge` do these.
        BranchAction::Checkout(_)
        | BranchAction::CheckoutDetached(_)
        | BranchAction::CheckoutAndUpdate(_)
        | BranchAction::CheckoutRemote(_)
        | BranchAction::CheckoutNew { .. }
        | BranchAction::Merge { .. } => done,
        BranchAction::Create { name, start, force } => repository.here().create_branch(name, start, *force).map_or_else(failed, |()| done),
        BranchAction::UpdateBranch { branch, remote, remote_branch } => {
            // Git doesn't fetch into a branch that another worktree has checked out.
            let mut updated = 0;
            for folder in repository.here().other_worktrees_with(branch) {
                let is_trusted = jolt_settings::trusted_projects::is_trusted(&folder);
                if let Err(error) = repository.here().update_worktree(&folder, remote, remote_branch, is_trusted) {
                    log::warn!("cannot update {branch} in {}: {error}", folder.display());
                    return Outcome::NotUpdatedAt(folder);
                }
                updated += 1;
            }
            if updated > 0 {
                return Outcome::UpdatedElsewhere(updated);
            }
            repository.here().fetch_refspec(remote, &format!("{remote_branch}:{branch}")).map_or_else(failed, |()| done)
        }
        BranchAction::CheckoutAndRebase { branch, current } => repository.here().rebase(current, branch).map_or_else(failed, |()| done),
        BranchAction::RebaseOnto { current, onto } => repository.here().rebase(onto, current).map_or_else(failed, |()| done),
        // `GitDeleteBranchOperation.execute`: deleted even when not fully merged, which the
        // notification says.
        BranchAction::Delete(name) => match repository.here().delete_branch(name, false) {
            Ok(()) => done,
            Err(DeleteFailure::NotFullyMerged) => match repository.here().delete_branch(name, true) {
                Ok(()) => Outcome::Done { unmerged: true },
                Err(DeleteFailure::Error(error)) => Outcome::Failed(error),
                Err(DeleteFailure::NotFullyMerged) => Outcome::Failed(format!("The branch {name} is not fully merged")),
            },
            Err(DeleteFailure::Error(error)) => Outcome::Failed(error),
        },
        // `GitDeleteRemoteBranchOperation.execute`: the push deleting it, then the local branches
        // tracking it, forced where unmerged (`GitDeleteBranchOperation`).
        BranchAction::DeleteRemote { branch, tracking } => {
            let Some((remote, name)) = branch.split_once('/') else {
                return Outcome::Failed(format!("Could not find remote by name: {branch}"));
            };
            if let Err(error) = repository.here().delete_remote_branch(remote, name) {
                return Outcome::Failed(error.to_string());
            }
            let deleted = tracking
                .iter()
                .filter(|local| match repository.here().delete_branch(local, false) {
                    Ok(()) => true,
                    Err(DeleteFailure::NotFullyMerged) => repository.here().delete_branch(local, true).is_ok(),
                    Err(DeleteFailure::Error(_)) => false,
                })
                .cloned()
                .collect();
            Outcome::DeletedRemote(deleted)
        }
        // `GitRenameBranchOperation.execute`: renamed, then the upstream unset if asked.
        BranchAction::Rename { old, new, unset_upstream } => match repository.here().rename_branch(old, new) {
            Err(error) => failed(error),
            Ok(()) if *unset_upstream => match repository.here().unset_upstream(new) {
                Ok(()) => done,
                Err(error) => Outcome::Failed(format!("Could not unset upstream of branch {new}: {error}")),
            },
            Ok(()) => done,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn report(
    repository: &Repository,
    action: &BranchAction,
    outcome: Outcome,
    tip: Option<String>,
    tracked: Option<String>,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) {
    if let Outcome::DeletedRemote(locals) = &outcome {
        // `notifySuccessfulDeletion`.
        let BranchAction::DeleteRemote { branch, .. } = action else { return };
        let message = match locals.len() {
            0 => String::new(),
            1 => format!("Also deleted local branch: {}", escape_html(&locals[0])),
            _ => format!("Also deleted local branches: {}", escape_html(&locals.join(", "))),
        };
        notify_success(&workbench, "git.remote.branch.deletion.success", &format!("Deleted remote branch {branch}"), &message, cx);
        return;
    }
    if let Outcome::UpdatedElsewhere(count) = &outcome {
        // GitBundle `branches.update.other.worktree.finished`.
        let text = format!("Updated {count} {} checked out in other worktrees", if *count == 1 { "branch" } else { "branches" });
        return notify_success(&workbench, UPDATED, "", &text, cx);
    }
    if let (Outcome::NotUpdatedAt(folder), BranchAction::UpdateBranch { branch, .. }) = (&outcome, action) {
        // `notifyOtherWorktreeUpdateFailed`.
        let place = crate::project_widget::path_to_display(folder);
        let text = message(GIT, "branches.update.other.worktree.failed", &[&escape_html(branch), &escape_html(&place)], cx);
        let mut notification = Notification::new("Vcs Important Notifications", "Update failed", text, NotificationType::Error);
        notification.display_id = Some("git.worktree.branch.update.failed".into());
        notification.sticky = true;
        let (folder, open) = (folder.clone(), message(GIT, "action.open.worktree.for.a.branch.text", &[], cx));
        let opened = move |_: &mut gpui::Window, cx: &mut App| crate::open_or_activate(folder.clone(), cx);
        notification.actions.push(NotificationAction { expire: false, ..NotificationAction::expiring(open, opened) });
        return notify(&workbench, notification, cx);
    }
    let Outcome::Done { unmerged } = outcome else {
        let Outcome::Failed(error) = outcome else { return };
        let (id, title) = match action {
            // `showNotificationIfFailed`.
            BranchAction::UpdateBranch { .. } => ("git.branches.update.failed", "Update failed".to_owned()),
            BranchAction::CheckoutAndRebase { .. } | BranchAction::RebaseOnto { .. } => ("git.rebase.failed", "Rebase failed".to_owned()),
            BranchAction::Delete(name) => (ERROR, format!("Branch {name} wasn't deleted")),
            BranchAction::Create { name, .. } => (ERROR, message(GIT, "create.branch.operation.could.not.create.new.branch", &[name], cx)),
            BranchAction::DeleteRemote { branch, .. } => {
                ("git.remote.branch.deletion.error", format!("Failed to delete remote branch {branch}"))
            }
            BranchAction::Rename { old, new, .. } => (ERROR, format!("Could not rename {old} to {new}")),
            // Told of already.
            _ => return,
        };
        notify_error(&workbench, id, &title, &error, cx);
        return;
    };
    match action {
        BranchAction::Create { name, .. } => {
            notify_success(&workbench, SUCCESS, "", &message(GIT, "create.branch.operation.branch.created", &[&code(name)], cx), cx)
        }
        // `GitRebaseProcess.notifySuccess`: `notifyMinorInfo`.
        BranchAction::CheckoutAndRebase { branch, current } => {
            rebase_notification(&workbench, format!("Checked out {branch} and rebased it on {current}"), cx)
        }
        BranchAction::RebaseOnto { current, onto } => rebase_notification(&workbench, format!("Rebased {current} on {onto}"), cx),
        // `GitDeleteBranchOperation.notifySuccess`: in the standard group, with a way back.
        BranchAction::Delete(name) => {
            let mut content = format!("<b>Deleted Branch:</b> {}", escape_html(name));
            if unmerged {
                content.push_str("<br/>Unmerged commits were discarded");
            }
            let mut notification = Notification::new(crate::git_operations::VCS_NOTIFICATIONS, "", content, NotificationType::Information);
            notification.display_id = Some("git.branch.deleted".into());
            if let Some(tip) = tip {
                let (repository, name, workbench) = (repository.clone(), name.clone(), workbench.clone());
                notification.actions.push(NotificationAction::expiring("Restore", move |_, cx| {
                    restore(repository.clone(), name.clone(), tip.clone(), workbench.clone(), cx)
                }));
            }
            // `deleteTrackedBranchInBackground`: through the remote deletion's confirmation.
            if let Some(tracked) = tracked {
                let (repository, workbench) = (repository.clone(), workbench.clone());
                notification.actions.push(NotificationAction::expiring("Delete Tracked Branch", move |window, cx| {
                    delete_remote(repository.clone(), tracked.clone(), window, workbench.clone(), cx)
                }));
            }
            notify(&workbench, notification, cx);
        }
        BranchAction::UpdateBranch { .. } => notify_success(&workbench, UPDATED, "", "Fetched 1 targets", cx),
        // `GitRenameBranchOperation.getSuccessMessage`: the names bold.
        BranchAction::Rename { old, new, .. } => {
            notify_success(&workbench, SUCCESS, "", &format!("Branch <b>{}</b> was renamed to <b>{}</b>", code(old), code(new)), cx)
        }
        // Told of already.
        _ => {}
    }
}

fn rebase_notification(workbench: &WeakEntity<Workbench>, message: String, cx: &mut App) {
    let mut notification =
        Notification::new(crate::git_operations::VCS_NOTIFICATIONS, "Rebase successful", message, NotificationType::Information);
    notification.display_id = Some("git.rebase.successful".into());
    notify(workbench, notification, cx);
}

/// `GitDeleteBranchOperation.restoreInBackground`: the branch made again at its old tip.
fn restore(repository: Repository, name: String, tip: String, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let task = {
        let (repository, name) = (repository.clone(), name.clone());
        cx.background_spawn(async move { repository.here().create_branch(&name, &tip, false) })
    };
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if let Err(error) = result {
                let title = format!("Could not Restore {name}");
                notify_error(&workbench, "git.restore.branch.failed", &title, &error.presentable(), cx);
            }
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
    })
    .detach();
}

/// `GitDeleteTagOperation`: deletes a tag, with ways to get it back and to delete it on the remotes as well.
pub(crate) fn delete_tag(repository: Repository, name: String, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let task = {
        let (repository, name) = (repository.clone(), name.clone());
        cx.background_spawn(async move {
            let target = repository.here().tag_target(&name);
            let deleted = target.is_some().then(|| repository.here().delete_tag(&name));
            (target.zip(deleted), repository.remotes().await.unwrap_or_default().len())
        })
    };
    cx.spawn(async move |cx| {
        let (deletion, remotes) = task.await;
        cx.update(|cx| {
            let tell = |cx: &mut App| {
                let text = |key: &str, args: &[&str]| message(GIT, key, args, cx);
                let target = match deletion {
                    Some((target, Ok(()))) => target,
                    Some((_, Err(error))) => {
                        let title = text("delete.tag.operation.tag.was.not.deleted", &[&name]);
                        return notify_error(&workbench, ERROR, &title, &error.presentable(), cx);
                    }
                    None => return notify_error(&workbench, ERROR, &text("delete.tag.operation.could.not.find.tag", &[&name]), "", cx),
                };
                let deleted = text("delete.tag.operation.deleted.tag", &[&escape_html(&name)]);
                let restore = text("action.NotificationAction.GitDeleteTagOperation.text.restore", &[]);
                let on_remote = text("delete.tag.operation.delete.on.remote", &[&remotes.to_string()]);
                let mut notification =
                    Notification::new(crate::git_operations::VCS_NOTIFICATIONS, "", deleted, NotificationType::Information);
                notification.display_id = Some("git.tag.deleted".into());
                let act = |text: String, run: fn(Repository, String, String, WeakEntity<Workbench>, &mut App)| {
                    let (repository, name, target) = (repository.clone(), name.clone(), target.clone());
                    let workbench = workbench.clone();
                    NotificationAction::expiring(text, move |_, cx| {
                        run(repository.clone(), name.clone(), target.clone(), workbench.clone(), cx)
                    })
                };
                notification.actions.push(act(restore, restore_tag));
                if remotes > 0 {
                    notification.actions.push(act(on_remote, delete_remote_tag));
                }
                notify(&workbench, notification, cx);
            };
            tell(cx);
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
    })
    .detach();
}

/// `GitDeleteTagOperation.rollbackTagDeletion`.
fn restore_tag(repository: Repository, name: String, target: String, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let task = {
        let name = name.clone();
        cx.background_spawn(async move { repository.here().restore_tag(&name, &target) })
    };
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if let Err(error) = result {
                // The title is no HTML: IntelliJ shows the tags of its `code(..)`.
                let title = message(GIT, "delete.tag.operation.could.not.restore.tag", &[&name], cx);
                notify_error(&workbench, "git.tag.deletion.rollback.error", &title, &error.presentable(), cx);
            }
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
    })
    .detach();
}

/// `GitDeleteRemoteTagOperation`.
fn delete_remote_tag(repository: Repository, name: String, target: String, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let task = {
        let name = name.clone();
        cx.background_spawn(async move {
            let deletion = repository.here().delete_remote_tag(&name, &target);
            (deletion, repository.remotes().await.unwrap_or_default().len())
        })
    };
    cx.spawn(async move |cx| {
        let (deletion, remotes) = task.await;
        let deletion = deletion.unwrap_or_else(|error| jolt_git::RemoteTagDeletion { deleted: 0, errors: vec![error] });
        cx.update(|cx| {
            // Which form of "Remote" the texts take; IntelliJ mixes them up.
            let form = if remotes > 1 { "2" } else { "1" };
            let told = match deletion.deleted {
                0 if deletion.errors.is_empty() => Some("delete.remote.tag.operation.tag.does.not.exist.on.remotes"),
                0 => None,
                _ => Some("delete.remote.tag.operation.deleted.tag.on.remotes"),
            };
            if let Some(key) = told {
                let text = message(GIT, key, &[form, &escape_html(&name)], cx);
                let group = crate::git_operations::VCS_NOTIFICATIONS;
                let mut notification = Notification::new(group, "", text, NotificationType::Information);
                notification.display_id = Some("git.tag.remote.deletion.success".into());
                notify(&workbench, notification, cx);
            }
            if !deletion.errors.is_empty() {
                let title = message(GIT, "delete.remote.tag.operation.failed.to.delete.tag.on.remotes", &[&name, form], cx);
                let errors: Vec<String> = deletion.errors.iter().map(jolt_git::Error::presentable).collect();
                notify_error_with_details(&workbench, "git.tag.remote.deletion.error", &title, &errors.join("\n"), cx);
            }
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
    })
    .detach();
}

/// `GitBrancher.deleteRemoteBranch`: asked first (`confirmRemoteBranchDeletion`), with the
/// choice to delete the local branches tracking it as well, then deleted.
pub(crate) fn delete_remote(
    repository: Repository,
    branch: String,
    window: &mut gpui::Window,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) {
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let info = repository.info().await;
        cx.update_window(handle, |_, window, cx| ask_to_delete_remote(repository, info, branch, window, workbench, cx)).ok();
    })
    .detach();
}

fn ask_to_delete_remote(
    repository: Repository,
    info: GitInfo,
    branch: String,
    window: &mut gpui::Window,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) {
    let (refs, current) = (info.refs, info.head.branch);
    // `getCommonTrackingBranches`, less the current branch.
    let tracking: Vec<String> = refs
        .iter()
        .filter(|r| r.kind == RefKind::LocalBranch && r.upstream.as_ref().is_some_and(|(_, upstream)| *upstream == branch))
        .filter(|r| current.as_deref() != Some(r.name.as_str()))
        .map(|r| r.name.clone())
        .collect();
    let do_not_ask = match tracking.as_slice() {
        [] => None,
        [one] => Some(format!("Delete tracking local branch {one} as well")),
        many => Some(format!("Delete tracking local branches:\n{}", many.join(",\n"))),
    };
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: "Delete Remote Branch".into(),
        message: format!("Delete remote branch {branch}?").into(),
        options: vec!["Delete".into(), "Cancel".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Question,
        do_not_ask: do_not_ask.map(Into::into),
        help: None,
    };
    let handle = window.window_handle();
    jolt_ui::alert_dialog::AlertDialog::show_checked(
        options,
        window,
        move |choice, delete_tracking, cx| {
            if choice == Some(0) {
                let tracking = if delete_tracking { tracking } else { Vec::new() };
                run(repository, BranchAction::DeleteRemote { branch, tracking }, handle, workbench, cx);
            }
        },
        cx,
    );
}
