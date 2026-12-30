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

use gpui::{AnyWindowHandle, App, AppContext as _, Task, WeakEntity, Window};
use jolt_git::Rewritten;
use jolt_protocol::{GitRebase, GitRebaseOutcome, GitRebaseStart, GitRebaseStep};
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType, escape_html};

use crate::git::Repository;
use crate::main_menu::git_message;
use crate::workbench::{Workbench, hide_notifications, notify};

/// `GitNotificationIdsHolder.REBASE_STOPPED_ON_EDITING`.
const STOPPED_FOR_EDITING: &str = "git.rebase.stopped.for.editing";

/// Has `step` done and tells how it went. One that edits commits says nothing about a success: its caller does, with what became of
/// them.
pub(crate) fn run(
    repository: Repository,
    step: GitRebaseStep,
    window: AnyWindowHandle,
    workbench: WeakEntity<Workbench>,
    cx: &mut App,
) -> Task<Option<Rewritten>> {
    let task = {
        let (repository, step) = (repository.clone(), step.clone());
        cx.background_spawn(async move { repository.run_rebase(step).await })
    };
    cx.spawn(async move |cx| {
        let rebase = task.await;
        let rewritten = rebase.rewritten.clone();
        cx.update(|cx| {
            cx.update_window(window, |_, window, cx| report(&repository, &step, rebase, workbench.clone(), window, cx)).ok();
            workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
        });
        rewritten
    })
}

/// `GitRebaseUtils.mentionLocalChangesRemainingInStash`.
fn stash_mention(saved: bool) -> &'static str {
    if saved { "Local changes were stashed before rebase." } else { "" }
}

fn report(
    repository: &Repository,
    step: &GitRebaseStep,
    GitRebase { outcome, has_stashed, is_under_way, branch: current, .. }: GitRebase,
    workbench: WeakEntity<Workbench>,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let continue_action = {
        let (repository, workbench) = (repository.clone(), workbench.clone());
        NotificationAction::expiring("Continue", move |_, cx| {
            run(repository.clone(), GitRebaseStep::Continue, handle, workbench.clone(), cx).detach()
        })
    };
    // The action runs inside the window's update: it gets the window, which it can't update again.
    let abort_action = {
        let workbench = workbench.clone();
        NotificationAction::expiring("Abort", move |window, cx| {
            workbench.update(cx, |this, cx| this.perform_vcs_action("Git.Rebase.Abort", window, cx)).ok();
        })
    };
    if matches!(outcome, GitRebaseOutcome::Done | GitRebaseOutcome::StoppedToEdit) {
        hide_notifications(&workbench, STOPPED_FOR_EDITING, cx);
    }
    match &outcome {
        // `showStoppedForEditingMessage`.
        GitRebaseOutcome::StoppedToEdit => {
            let title = git_message("rebase.notification.editing.title", cx);
            let mut notification = Notification::new(crate::update_process::IMPORTANT, title, "", NotificationType::Information);
            notification.display_id = Some(STOPPED_FOR_EDITING.into());
            notification.sticky = true;
            notification.actions = vec![continue_action, abort_action];
            notify(&workbench, notification, cx);
        }
        GitRebaseOutcome::Done if matches!(step, GitRebaseStep::Edit { .. }) => {}
        // `notifySuccess`: `GitSuccessfulRebase.formatMessage`, a minor notification.
        GitRebaseOutcome::Done => {
            let (base, with_checkout) = match step {
                GitRebaseStep::Start(GitRebaseStart { upstream, onto, branch, .. }) => {
                    (onto.clone().or_else(|| upstream.clone()), branch.is_some())
                }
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
        GitRebaseOutcome::Conflicts => {
            let mut notification = Notification::new(
                crate::update_process::IMPORTANT,
                "Rebase stopped due to conflicts",
                stash_mention(has_stashed),
                NotificationType::Warning,
            );
            notification.display_id = Some("git.rebase.stopped.due.to.conflicts".into());
            notification.sticky = true;
            notification.actions = vec![continue_action, abort_action];
            notify(&workbench, notification, cx);
        }
        // `showFatalError`.
        GitRebaseOutcome::Failed(_) | GitRebaseOutcome::ChangesNotRestored => {
            let error = match &outcome {
                GitRebaseOutcome::Failed(error) => error,
                _ => "Local changes couldn't be restored after the rebase: they remain in the stash.",
            };
            let title = if matches!(step, GitRebaseStep::Start(_) | GitRebaseStep::Edit { .. }) {
                "Rebase failed"
            } else {
                "Continue rebase failed"
            };
            let content = format!("{}<br/>{}", escape_html(error), stash_mention(has_stashed));
            let mut notification = Notification::new(crate::update_process::IMPORTANT, title, content, NotificationType::Error);
            notification.display_id = Some("git.rebase.failed".into());
            notification.sticky = true;
            if is_under_way {
                notification.actions = vec![abort_action];
            }
            notify(&workbench, notification, cx);
        }
    }
}
