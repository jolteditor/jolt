// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/branch/GitBrancherImpl.java
// - plugins/git4idea/backend/src/branch/GitCheckoutOperation.java (getSuccessMessage)
// - plugins/git4idea/backend/src/branch/GitMergeOperation.java (notifySuccess)
// - plugins/git4idea/backend/src/branch/GitDeleteBranchOperation.java
// - plugins/git4idea/backend/src/branch/GitRenameBranchOperation.java
// - plugins/git4idea/backend/src/ui/branch/GitRemoteBranchCheckoutUtil.kt
// - plugins/git4idea/backend/src/rebase/GitRebaseProcess.java (notifySuccess)

//! The branch operations the Branches popup runs (`GitBrancher`): checking a branch out (a remote
//! one into a local branch tracking it), rebasing, merging, deleting (with a way back) and
//! renaming, each reported as IntelliJ reports it.

use gpui::{AnyWindowHandle, App, AppContext as _, WeakEntity};
use jolt_git::{DeleteFailure, RefKind, Repository};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};

use crate::workbench::{Workbench, notify, notify_error, notify_success, notify_success_with_links};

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

fn code(text: &str) -> String {
    format!("<code>{}</code>", escape_html(text))
}

/// Runs `action` in the background, then reports it in the window and refreshes the views.
pub(crate) fn run(repository: Repository, action: BranchAction, window: AnyWindowHandle, workbench: WeakEntity<Workbench>, cx: &mut App) {
    // The deleted branch's tip, for its restore (`myDeletedBranchTips`), and the branch it
    // tracked, offered for deletion too where no other branch tracks it and it isn't protected
    // (`notifySuccess`).
    let (tip, tracked) = match &action {
        BranchAction::Delete(name) => {
            let refs = repository.refs().unwrap_or_default();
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
            cx.update_window(window, |_, window, cx| report(&repository, &action, outcome, tip, tracked, workbench.clone(), window, cx))
                .ok();
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
    })
    .detach();
}

/// What an operation did: its message for success, or the error.
enum Outcome {
    Done {
        up_to_date: bool,
        unmerged: bool,
        new_branch: Option<String>,
    },
    /// The remote branch deleted, and the local ones deleted with it.
    DeletedRemote(Vec<String>),
    Failed(String),
}

fn execute(repository: &Repository, action: &BranchAction) -> Outcome {
    let done = Outcome::Done { up_to_date: false, unmerged: false, new_branch: None };
    let failed = |error: jolt_git::Error| Outcome::Failed(error.to_string());
    match action {
        BranchAction::Checkout(name) => repository.checkout(name).map_or_else(failed, |()| done),
        BranchAction::CheckoutDetached(reference) => repository.checkout_detached(reference).map_or_else(failed, |()| done),
        BranchAction::CheckoutAndUpdate(name) => repository.checkout(name).map_or_else(failed, |()| done),
        BranchAction::UpdateBranch { branch, remote, remote_branch } => {
            repository.fetch_refspec(remote, &format!("{remote_branch}:{branch}")).map_or_else(failed, |()| done)
        }
        BranchAction::CheckoutRemote(remote_branch) => {
            // `GitRemoteBranchCheckoutUtil`: the local branch is the remote one's name without its
            // remote, checked out if it exists already.
            let local = remote_branch.split_once('/').map_or(remote_branch.as_str(), |(_, name)| name).to_owned();
            let exists = repository.refs().ok().is_some_and(|refs| refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == local));
            let result = if exists { repository.checkout(&local) } else { repository.checkout_new_branch(&local, remote_branch, false) };
            result.map_or_else(failed, |()| Outcome::Done { up_to_date: false, unmerged: false, new_branch: (!exists).then_some(local) })
        }
        BranchAction::CheckoutAndRebase { branch, current } => repository.rebase(current, branch).map_or_else(failed, |()| done),
        BranchAction::RebaseOnto { current, onto } => repository.rebase(onto, current).map_or_else(failed, |()| done),
        BranchAction::Merge { branch, .. } => {
            // `GitMergeOperation`: "Already up to date" when git finds nothing to merge, which is
            // when the branch has no commit HEAD lacks.
            let up_to_date = repository.count_commits(&format!("HEAD..{branch}")) == Some(0);
            match repository.merge_branch(branch, &[]) {
                Ok(()) => Outcome::Done { up_to_date, unmerged: false, new_branch: None },
                Err(jolt_git::UpdateFailure::Conflicts) => Outcome::Failed("Merge conflicts".to_owned()),
                Err(jolt_git::UpdateFailure::Error(error)) => Outcome::Failed(error),
                Err(_) => Outcome::Failed("Local changes would be overwritten by merge".to_owned()),
            }
        }
        // `GitDeleteBranchOperation.execute`: deleted even when not fully merged, which the
        // notification says.
        BranchAction::Delete(name) => match repository.delete_branch(name, false) {
            Ok(()) => done,
            Err(DeleteFailure::NotFullyMerged) => match repository.delete_branch(name, true) {
                Ok(()) => Outcome::Done { up_to_date: false, unmerged: true, new_branch: None },
                Err(DeleteFailure::Error(error)) => Outcome::Failed(error),
                Err(DeleteFailure::NotFullyMerged) => Outcome::Failed(format!("The branch {name} is not fully merged")),
            },
            Err(DeleteFailure::Error(error)) => Outcome::Failed(error),
        },
        // `GitRenameBranchOperation.execute`: renamed, then the upstream unset if asked.
        // `GitDeleteRemoteBranchOperation.execute`: the push deleting it, then the local branches
        // tracking it, forced where unmerged (`GitDeleteBranchOperation`).
        BranchAction::DeleteRemote { branch, tracking } => {
            let Some((remote, name)) = branch.split_once('/') else {
                return Outcome::Failed(format!("Could not find remote by name: {branch}"));
            };
            if let Err(error) = repository.delete_remote_branch(remote, name) {
                return Outcome::Failed(error.to_string());
            }
            let deleted = tracking
                .iter()
                .filter(|local| match repository.delete_branch(local, false) {
                    Ok(()) => true,
                    Err(DeleteFailure::NotFullyMerged) => repository.delete_branch(local, true).is_ok(),
                    Err(DeleteFailure::Error(_)) => false,
                })
                .cloned()
                .collect();
            Outcome::DeletedRemote(deleted)
        }
        BranchAction::Rename { old, new, unset_upstream } => match repository.rename_branch(old, new) {
            Err(error) => failed(error),
            Ok(()) if *unset_upstream => match repository.unset_upstream(new) {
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
    window: &mut gpui::Window,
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
        notify_success(window, "git.remote.branch.deletion.success", &format!("Deleted remote branch {branch}"), &message, cx);
        return;
    }
    let Outcome::Done { up_to_date, unmerged, new_branch } = outcome else {
        let Outcome::Failed(error) = outcome else { return };
        let (id, title) = match action {
            BranchAction::Checkout(name)
            | BranchAction::CheckoutDetached(name)
            | BranchAction::CheckoutRemote(name)
            | BranchAction::CheckoutAndUpdate(name) => ("git.checkout.failed", format!("Could not checkout {name}")),
            // `showNotificationIfFailed`.
            BranchAction::UpdateBranch { .. } => ("git.branches.update.failed", "Update failed".to_owned()),
            BranchAction::CheckoutAndRebase { .. } | BranchAction::RebaseOnto { .. } => ("git.rebase.failed", "Rebase failed".to_owned()),
            BranchAction::Merge { branch, .. } => ("git.merge.failed", format!("Could not merge {branch}")),
            BranchAction::Delete(name) => ("git.delete.branch.failed", format!("Branch {name} wasn't deleted")),
            BranchAction::DeleteRemote { branch, .. } => {
                ("git.remote.branch.deletion.error", format!("Failed to delete remote branch {branch}"))
            }
            BranchAction::Rename { old, new, .. } => ("git.rename.branch.failed", format!("Could not rename {old} to {new}")),
        };
        notify_error(window, id, &title, &error, cx);
        return;
    };
    match action {
        // `GitCheckoutOperation.getSuccessMessage`.
        BranchAction::Checkout(name) | BranchAction::CheckoutDetached(name) => {
            notify_success(window, "git.checkout.success", "", &format!("Checked out {}", code(name)), cx)
        }
        BranchAction::CheckoutRemote(remote_branch) => {
            let message = match &new_branch {
                Some(local) => format!("Checked out new branch {} from {}", code(local), code(remote_branch)),
                None => format!("Checked out {}", code(remote_branch.split_once('/').map_or(remote_branch.as_str(), |(_, name)| name))),
            };
            notify_success(window, "git.checkout.success", "", &message, cx);
        }
        // `GitRebaseProcess.notifySuccess`: `notifyMinorInfo`.
        BranchAction::CheckoutAndRebase { branch, current } => {
            rebase_notification(window, format!("Checked out {branch} and rebased it on {current}"), cx)
        }
        BranchAction::RebaseOnto { current, onto } => rebase_notification(window, format!("Rebased {current} on {onto}"), cx),
        // `GitMergeOperation.notifySuccess`: for a local branch that isn't protected, a way to
        // delete it (`GitMergeRefAction.deleteOnMerge`: `PROPOSE`).
        BranchAction::Merge { branch, current } => {
            let message =
                if up_to_date { "Already up to date".to_owned() } else { format!("Merged {} to {}", code(branch), code(current)) };
            let local = repository.refs().ok().is_some_and(|refs| refs.iter().any(|r| r.kind == RefKind::LocalBranch && r.name == *branch));
            let protected = crate::push_dialog::is_branch_protected(branch, &crate::update_process::git_options(cx).protected_branches);
            if local && !protected {
                let (repository, branch, handle) = (repository.clone(), branch.clone(), window.window_handle());
                let link = jolt_ui::tool_window_balloon::BalloonLink {
                    prefix: Default::default(),
                    suffix: Default::default(),
                    text: format!("Delete {branch}").into(),
                    run: std::rc::Rc::new(move |_, cx| {
                        run(repository.clone(), BranchAction::Delete(branch.clone()), handle, workbench.clone(), cx)
                    }),
                };
                notify_success_with_links(window, "git.delete.branch.on.merge", "", &message, vec![link], cx);
            } else {
                notify_success(window, "git.merge.success", "", &message, cx);
            }
        }
        // `GitDeleteBranchOperation.notifySuccess`: in the standard group, with a way back.
        BranchAction::Delete(name) => {
            let mut content = format!("<b>Deleted Branch:</b> {}", escape_html(name));
            if unmerged {
                content.push_str("<br/>Unmerged commits were discarded");
            }
            let mut notification = Notification::new(crate::git_operations::VCS_NOTIFICATIONS, "", content, NotificationType::Information);
            notification.display_id = Some("git.branch.deleted".into());
            if let Some(tip) = tip {
                let (repository, name, handle, workbench) = (repository.clone(), name.clone(), window.window_handle(), workbench.clone());
                notification.actions.push(NotificationAction::expiring("Restore", move |_, cx| {
                    restore(repository.clone(), name.clone(), tip.clone(), handle, workbench.clone(), cx)
                }));
            }
            // `deleteTrackedBranchInBackground`: through the remote deletion's confirmation.
            if let Some(tracked) = tracked {
                let repository = repository.clone();
                notification.actions.push(NotificationAction::expiring("Delete Tracked Branch", move |window, cx| {
                    delete_remote(repository.clone(), tracked.clone(), window, workbench.clone(), cx)
                }));
            }
            notify(window, notification, cx);
        }
        // Reported above, as `DeletedRemote`.
        BranchAction::DeleteRemote { .. } => {}
        // The checkout reported, then the branch updated as the current one (`updateBranches`:
        // `GitUpdateExecutionProcess` with the settings' method).
        BranchAction::CheckoutAndUpdate(name) => {
            notify_success(window, "git.checkout.success", "", &format!("Checked out {}", code(name)), cx);
            let method = crate::update_process::UpdateMethod::saved(cx);
            crate::workbench::run_update(repository.clone(), method, window.window_handle(), workbench.clone(), cx);
        }
        // `BRANCHES_UPDATE_SUCCESSFUL`.
        BranchAction::UpdateBranch { .. } => notify_success(window, "git.branches.update.successful", "", "Fetched 1 targets", cx),
        // `GitRenameBranchOperation.getSuccessMessage`: the names bold.
        BranchAction::Rename { old, new, .. } => notify_success(
            window,
            "git.branch.rename.success",
            "",
            &format!("Branch <b>{}</b> was renamed to <b>{}</b>", code(old), code(new)),
            cx,
        ),
    }
}

fn rebase_notification(window: &gpui::Window, message: String, cx: &mut App) {
    let mut notification =
        Notification::new(crate::git_operations::VCS_NOTIFICATIONS, "Rebase successful", message, NotificationType::Information);
    notification.display_id = Some("git.rebase.successful".into());
    notify(window, notification, cx);
}

/// `GitDeleteBranchOperation.restoreInBackground`: the branch made again at its old tip.
fn restore(repository: Repository, name: String, tip: String, window: AnyWindowHandle, workbench: WeakEntity<Workbench>, cx: &mut App) {
    let task = {
        let (repository, name) = (repository.clone(), name.clone());
        cx.background_spawn(async move { repository.create_branch(&name, &tip, false) })
    };
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if let Err(error) = result {
                cx.update_window(window, |_, window, cx| {
                    notify_error(window, "git.restore.branch.failed", &format!("Could not Restore {name}"), &error.html(), cx)
                })
                .ok();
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
    let refs = repository.refs().unwrap_or_default();
    let current = repository.current_branch();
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
        help: false,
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
