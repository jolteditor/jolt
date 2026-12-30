// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/GitRebaseProcess.java
// - plugins/git4idea/backend/src/rebase/GitRebaseUtils.java (continueRebase, skipCommit, mentionLocalChangesRemainingInStash)
// - plugins/git4idea/backend/src/rebase/GitRebaseSpec.java (newSaver)
// - plugins/git4idea/backend/src/rebase/GitSuccessfulRebase.java (formatMessage)
// - plugins/git4idea/backend/src/branch/GitRebaseParams.kt (asCommandLineArguments)

//! A rebase the user started, continued or skipped a commit of (`GitRebaseProcess`): local
//! changes stashed first and brought back once it completes, then reported as IntelliJ reports
//! it, a stop for conflicts with ways to continue or abort.

use std::collections::HashSet;
use std::path::PathBuf;

use gpui::{AnyWindowHandle, App, AppContext as _, Global, Task, WeakEntity, Window};
use jolt_git::{RebaseEntry, Rewritten, UpdateFailure};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};

use crate::git::Repository;
use crate::main_menu::git_message;
use crate::workbench::{Workbench, hide_notifications, notify};

/// `GitNotificationIdsHolder.REBASE_STOPPED_ON_EDITING`.
const STOPPED_FOR_EDITING: &str = "git.rebase.stopped.for.editing";

/// What to do: start a rebase with its arguments, or go on with the one in progress.
#[derive(Clone, Debug)]
pub(crate) enum RebaseStep {
    Start {
        /// `GitRebaseParams.asCommandLineArguments`.
        args: Vec<String>,
        /// The new base or the upstream, and the branch checked out first, for the message.
        base: Option<String>,
        branch: Option<String>,
    },
    /// Makes the commits after `base` anew, or all without one (`GitCommitEditingOperation`), whose caller tells of it once it is
    /// done.
    Edit {
        base: Option<String>,
        entries: Vec<RebaseEntry>,
    },
    Continue,
    Skip,
}

/// The repositories whose local changes a rebase in progress stashed (`GitRebaseSpec.getSaver`),
/// to bring back when it completes.
#[derive(Default)]
struct SavedChanges(HashSet<PathBuf>);

impl Global for SavedChanges {}

/// What a step came to.
enum Outcome {
    Done,
    /// At a commit that is to be edited; the local changes stay stashed.
    StoppedToEdit,
    Conflicts,
    Failed(String),
}

/// Runs the step in the background, then reports it in the window and refreshes the views. What became of the branch, if the rebase
/// is done.
pub(crate) fn run(
    repository: Repository,
    step: RebaseStep,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) -> Task<Option<Rewritten>> {
    let root = repository.root().to_path_buf();
    let already_saved = cx.try_global::<SavedChanges>().is_some_and(|saved| saved.0.contains(&root));
    let task = {
        let (repository, step) = (repository.clone(), step.clone());
        cx.background_spawn(async move {
            let old_head = repository.here().head();
            let (outcome, saved) = execute(&repository, &step, already_saved);
            let base = if let RebaseStep::Edit { base, .. } = &step { base.as_deref() } else { None };
            let rewritten = matches!(outcome, Outcome::Done).then(|| {
                let first_new = repository.here().commits_after(base).ok().and_then(|commits| commits.into_iter().next());
                let (commits, branches) = Default::default();
                Some(Rewritten { old_head: old_head?, new_head: repository.here().head()?, first_new, commits, branches })
            });
            (outcome, saved, rewritten.flatten())
        })
    };
    cx.spawn(async move |cx| {
        let (outcome, saved, rewritten) = task.await;
        cx.update(|cx| {
            let changes = cx.default_global::<SavedChanges>();
            match (&outcome, saved) {
                (Outcome::Done, _) => {
                    changes.0.remove(&root);
                }
                (_, true) => {
                    changes.0.insert(root.clone());
                }
                _ => {}
            }
            cx.update_window(window, |_, window, cx| report(&repository, &step, outcome, saved, workbench.clone(), window, cx)).ok();
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
        rewritten
    })
}

/// The step, with the local changes saved before a new rebase (`newSaver`: "Uncommitted
/// changes before rebase") and brought back after one that completes; whether changes are
/// saved now.
fn execute(repository: &Repository, step: &RebaseStep, already_saved: bool) -> (Outcome, bool) {
    let mut saved = already_saved;
    let result = match step {
        RebaseStep::Start { .. } | RebaseStep::Edit { .. } => {
            if repository.here().has_tracked_changes() {
                match repository.here().stash_save("Uncommitted changes before rebase") {
                    Ok(stashed) => saved = stashed,
                    Err(error) => return (Outcome::Failed(error.to_string()), false),
                }
            }
            match step {
                RebaseStep::Edit { base, entries } => repository.here().rebase_by(base.as_deref(), entries),
                RebaseStep::Start { args, .. } => repository.here().rebase_with(args),
                RebaseStep::Continue | RebaseStep::Skip => Ok(()),
            }
        }
        RebaseStep::Continue => repository.here().rebase_continue(),
        RebaseStep::Skip => repository.here().rebase_skip(),
    };
    match result {
        // `GitRebaseProblemDetector.hasStoppedForEditing`: git is done without the rebase being so.
        Ok(()) if repository.here().state() == jolt_git::RepositoryState::Rebasing => (Outcome::StoppedToEdit, saved),
        Ok(()) => {
            if saved && repository.here().stash_pop().is_err() {
                return (Outcome::Failed("Local changes couldn't be restored after the rebase: they remain in the stash.".into()), false);
            }
            (Outcome::Done, false)
        }
        Err(UpdateFailure::Conflicts | UpdateFailure::Unmerged) => (Outcome::Conflicts, saved),
        Err(UpdateFailure::Error(error) | UpdateFailure::InUse { message: error, .. }) => (Outcome::Failed(error), saved),
        Err(UpdateFailure::LocalChangesOverwritten(_)) => {
            (Outcome::Failed("Your local changes would be overwritten by the rebase.".into()), saved)
        }
        Err(UpdateFailure::UntrackedOverwritten(_)) => {
            (Outcome::Failed("Untracked working tree files would be overwritten by the rebase.".into()), saved)
        }
    }
}

/// `mentionLocalChangesRemainingInStash`.
fn stash_mention(saved: bool) -> &'static str {
    if saved { "Local changes were stashed before rebase." } else { "" }
}

#[allow(clippy::too_many_arguments)]
fn report(
    repository: &Repository,
    step: &RebaseStep,
    outcome: Outcome,
    saved: bool,
    workbench: WeakEntity<Workbench>,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let continue_action = {
        let (repository, workbench) = (repository.clone(), workbench.clone());
        NotificationAction::expiring("Continue", move |_, cx| {
            run(repository.clone(), RebaseStep::Continue, handle, workbench.clone(), cx).detach()
        })
    };
    // The action runs inside the window's update: it gets the window, which it can't update again.
    let abort_action = {
        let workbench = workbench.clone();
        NotificationAction::expiring("Abort", move |window, cx| {
            workbench.update(cx, |this, cx| this.perform_vcs_action("Git.Rebase.Abort", window, cx)).ok();
        })
    };
    if matches!(outcome, Outcome::Done | Outcome::StoppedToEdit) {
        hide_notifications(&workbench, STOPPED_FOR_EDITING, cx);
    }
    match outcome {
        // `showStoppedForEditingMessage`.
        Outcome::StoppedToEdit => {
            let title = git_message("rebase.notification.editing.title", cx);
            let mut notification = Notification::new(crate::update_process::IMPORTANT, title, "", NotificationType::Information);
            notification.display_id = Some(STOPPED_FOR_EDITING.into());
            notification.sticky = true;
            notification.actions = vec![continue_action, abort_action];
            notify(&workbench, notification, cx);
        }
        Outcome::Done if matches!(step, RebaseStep::Edit { .. }) => {}
        // `notifySuccess`: `GitSuccessfulRebase.formatMessage`, a minor notification.
        Outcome::Done => {
            let current = repository.here().current_branch();
            let (base, with_checkout) = match step {
                RebaseStep::Start { base, branch, .. } => (base.clone(), branch.is_some()),
                _ => (None, false),
            };
            let part = |prefix: &str, value: &Option<String>| value.as_ref().map(|value| format!("{prefix}{value}")).unwrap_or_default();
            let message = if with_checkout {
                format!("Checked out{} and rebased it{}", part(" ", &current), part(" on ", &base))
            } else {
                format!("Rebased{}{}", part(" ", &current), part(" on ", &base))
            };
            let mut notification = Notification::new(
                crate::git_operations::VCS_NOTIFICATIONS,
                "Rebase successful",
                escape_html(&message),
                NotificationType::Information,
            );
            notification.display_id = Some("git.rebase.successful".into());
            notify(&workbench, notification, cx);
        }
        // `notifyNotAllConflictsResolved`: the conflicts left to resolve, then continue or abort.
        Outcome::Conflicts => {
            let mut notification = Notification::new(
                crate::update_process::IMPORTANT,
                "Rebase stopped due to conflicts",
                stash_mention(saved),
                NotificationType::Warning,
            );
            notification.display_id = Some("git.rebase.stopped.due.to.conflicts".into());
            notification.sticky = true;
            notification.actions = vec![continue_action, abort_action];
            notify(&workbench, notification, cx);
        }
        // `showFatalError`.
        Outcome::Failed(error) => {
            let title =
                if matches!(step, RebaseStep::Start { .. } | RebaseStep::Edit { .. }) { "Rebase failed" } else { "Continue rebase failed" };
            let content = format!("{}<br/>{}", escape_html(&error), stash_mention(saved));
            let mut notification = Notification::new(crate::update_process::IMPORTANT, title, content, NotificationType::Error);
            notification.display_id = Some("git.rebase.failed".into());
            notification.sticky = true;
            if repository.here().state() == jolt_git::RepositoryState::Rebasing {
                notification.actions = vec![abort_action];
            }
            notify(&workbench, notification, cx);
        }
    }
}
