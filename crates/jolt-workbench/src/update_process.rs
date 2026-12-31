// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/update/GitUpdateProcess.java
// - plugins/git4idea/backend/src/update/GitUpdater.java
// - plugins/git4idea/backend/src/update/GitMergeUpdater.java
// - plugins/git4idea/backend/src/update/GitRebaseUpdater.java
// - plugins/git4idea/backend/src/update/GitUpdateResult.java
// - plugins/git4idea/backend/src/update/GitUpdatedRanges.kt
// - plugins/git4idea/backend/src/util/GitPreservingProcess.kt
// - plugins/git4idea/backend/src/stash/GitChangesSaver.java
// - plugins/git4idea/backend/src/stash/GitStashChangesSaver.java
// - plugins/git4idea/backend/src/merge/GitConflictResolver.java (notifyUnresolvedRemain)

//! Updating a repository's current branch from its upstream (`GitUpdateProcess.update`): checks
//! that it can, fetches the upstream's remote, then merges or rebases onto the upstream with the
//! local changes stashed around it, and reports what stopped it.
//!
//! IntelliJ shelves local changes by default (`GitSaveChangesPolicy.SHELVE`), in its own patch
//! store; Jolt has none, so it stashes them (`STASH`, the other policy). Conflicts end the update
//! as IntelliJ's Conflicts dialog does when closed with conflicts left, as Jolt has no such dialog.

use jolt_git::{FetchTagsMode, StashPopFailure, UpdateFailure};
use jolt_protocol::{GitRange, GitRemoteBranch, GitStashedChanges, GitUpdate, GitUpdateMethod, GitUpdateOutcome};
use jolt_ui::notification_balloon::{Notification, NotificationType, escape_html};
use jolt_util::machine_path::MachinePath;

use crate::git::Repository;
use crate::workbench::{NotificationTarget, notify, offer_details};

use crate::git_operations::VCS_NOTIFICATIONS;

pub(crate) const IMPORTANT: &str = "Vcs Important Notifications";

/// `UpdateMethod`: how the branch takes the upstream's commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateMethod {
    Merge,
    Rebase,
    /// The local branch reset to the remote one (`GitResetUpdater`), from Update Project's
    /// "Reset to the Remote Branch".
    Reset,
}

impl From<UpdateMethod> for GitUpdateMethod {
    fn from(method: UpdateMethod) -> Self {
        match method {
            UpdateMethod::Merge => Self::Merge,
            UpdateMethod::Rebase => Self::Rebase,
            UpdateMethod::Reset => Self::Reset,
        }
    }
}

impl UpdateMethod {
    /// `GitVcsSettings.getUpdateMethod`: the Git settings' "Update method", merge by default.
    pub(crate) fn saved(cx: &gpui::App) -> Self {
        if git_options(cx).update_rebase { Self::Rebase } else { Self::Merge }
    }

    pub(crate) fn save(self, cx: &mut gpui::App) {
        update_git_options(cx, |options| options.update_rebase = self == Self::Rebase);
    }
}

/// The Git settings.
pub(crate) fn git_options(cx: &gpui::App) -> jolt_settings::GitOptions {
    cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default()
}

/// Changes the Git settings and saves them.
pub(crate) fn update_git_options(cx: &mut gpui::App, change: impl FnOnce(&mut jolt_settings::GitOptions)) {
    let mut options = git_options(cx);
    change(&mut options);
    cx.set_global(options);
    jolt_settings::save(cx);
}

/// `GitUpdateResult`, from the least to the most severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum UpdateResult {
    NothingToUpdate,
    Success,
    #[allow(dead_code)]
    SuccessWithResolvedConflicts,
    Incomplete,
    // With `SuccessWithResolvedConflicts`, what the Conflicts dialog and cancelling give, which
    // Jolt doesn't have yet.
    #[allow(dead_code)]
    Cancel,
    Error,
    NotReady,
}

impl UpdateResult {
    /// `isSuccess`: the update went through, perhaps with conflicts left.
    pub(crate) fn is_success(self) -> bool {
        matches!(self, Self::Success | Self::SuccessWithResolvedConflicts | Self::Incomplete | Self::NothingToUpdate)
    }
}

/// What an update did: its result, the commits it brought (`GitUpdatedRanges`: the merge base
/// with the upstream before and after), and the notifications it raised.
pub(crate) struct UpdateOutcome {
    pub result: UpdateResult,
    pub range: Option<(String, String)>,
    pub notifications: Vec<Notice>,
}

/// A notification an update raises, made on the main thread.
pub(crate) struct Notice {
    group: &'static str,
    display_id: &'static str,
    title: String,
    content: String,
    kind: NotificationType,
    /// It offers what git said (`showDetailsAction`).
    has_details: bool,
}

impl Notice {
    pub(crate) fn show(self, target: &(impl NotificationTarget + ?Sized), cx: &mut gpui::App) {
        let has_details = self.has_details;
        let mut notification = self.notification();
        if has_details {
            offer_details(target, &mut notification, cx);
        }
        notify(target, notification, cx);
    }

    fn with_details(self) -> Self {
        Self { has_details: true, ..self }
    }

    fn notification(self) -> Notification {
        let mut notification = Notification::new(self.group, self.title, self.content, self.kind);
        notification.display_id = Some(self.display_id.into());
        notification.sticky = self.group == IMPORTANT;
        notification
    }
}

impl UpdateOutcome {
    fn new(result: UpdateResult) -> Self {
        Self { result, range: None, notifications: Vec::new() }
    }

    fn with(mut self, notification: Notice) -> Self {
        self.notifications.push(notification);
        self
    }
}

fn notification(group: &'static str, display_id: &'static str, title: &str, content: String, kind: NotificationType) -> Notice {
    Notice { group, display_id, title: title.to_owned(), content, kind, has_details: false }
}

/// `GitConflictResolver.notifyUnresolvedRemain`: conflicts left after an operation.
fn unresolved(title: &str, additional: &str) -> Notice {
    notification(
        IMPORTANT,
        "git.cannot.resolve.conflict",
        title,
        format!("There are pending unresolved conflicts.{additional}"),
        NotificationType::Warning,
    )
}

/// `GitUpdateProcess.update` for one repository, and what to tell about it. Without a tracked branch nothing is said unless that is
/// to be checked. Local changes that are in the way are stashed as `saved_as`.
pub(crate) async fn update_from(
    repository: &Repository,
    method: UpdateMethod,
    tags: FetchTagsMode,
    check_tracked: bool,
    upstream: Option<GitRemoteBranch>,
    saved_as: String,
) -> UpdateOutcome {
    let GitUpdate { outcome, stashed, range } = repository.update(method.into(), tags, upstream, &saved_as).await;
    let mut told = match outcome {
        GitUpdateOutcome::NotNeeded => UpdateOutcome::new(UpdateResult::NothingToUpdate),
        GitUpdateOutcome::Updated => UpdateOutcome::new(UpdateResult::Success),
        GitUpdateOutcome::Rebasing => {
            UpdateOutcome::new(UpdateResult::NotReady).with(unresolved("Cannot update", CONTINUE_OR_ABORT_REBASE))
        }
        GitUpdateOutcome::HasConflicts => UpdateOutcome::new(UpdateResult::NotReady).with(unresolved("Cannot update", "")),
        GitUpdateOutcome::NoCurrentBranch => UpdateOutcome::new(UpdateResult::NotReady).with(notification(
            IMPORTANT,
            "git.update.detached.head.error",
            "Cannot Update: No Current Branch",
            "You are in the 'detached HEAD' state, which means that you're not on any branch<br/>Checkout a branch to be able to update the project."
                .to_owned(),
            NotificationType::Error,
        )),
        GitUpdateOutcome::NoTrackedBranch(_) if !check_tracked => UpdateOutcome::new(UpdateResult::NotReady),
        GitUpdateOutcome::NoTrackedBranch(branch) => UpdateOutcome::new(UpdateResult::NotReady).with(notification(
            IMPORTANT,
            "git.update.no.tracked.branch.error",
            "Cannot update",
            format!("<code>{}</code> has no tracked branch", escape_html(&branch)),
            NotificationType::Error,
        )),
        GitUpdateOutcome::NotFetched(error) => UpdateOutcome::new(UpdateResult::NotReady).with(notification(
            VCS_NOTIFICATIONS,
            "git.fetch.result.error",
            "Update failed",
            escape_html(&error),
            NotificationType::Error,
        )),
        // What is told about that is told below.
        GitUpdateOutcome::Failed(_) if matches!(stashed, GitStashedChanges::NotStashed(_)) => UpdateOutcome::new(UpdateResult::Error),
        GitUpdateOutcome::Failed(failure) => failed(method, failure),
    };
    told.range = range.map(|GitRange { start, end }| (start, end));
    told.notifications.extend(stashed_notice(stashed, "Update", repository.root()));
    told
}

/// `GitRebaseUpdater` and `GitMergeUpdater` with a result other than success.
const CONTINUE_OR_ABORT_REBASE: &str =
    "Then you may <b>continue rebase</b>. <br/> You also may <b>abort rebase</b> to restore the original branch and stop rebasing.";

fn failed(method: UpdateMethod, failure: UpdateFailure) -> UpdateOutcome {
    match (method, failure) {
        (UpdateMethod::Reset, failure) => UpdateOutcome::new(UpdateResult::Error).with(notification(
            IMPORTANT,
            "git.update.error",
            "Update failed",
            escape_html(&failure.presentable()),
            NotificationType::Error,
        )),
        (UpdateMethod::Merge, UpdateFailure::Conflicts) => {
            UpdateOutcome::new(UpdateResult::Incomplete).with(unresolved("Cannot complete update", ""))
        }
        (UpdateMethod::Rebase, UpdateFailure::Conflicts) => {
            UpdateOutcome::new(UpdateResult::Incomplete).with(unresolved("Cannot continue rebase", CONTINUE_OR_ABORT_REBASE))
        }
        (UpdateMethod::Merge, failure) => {
            UpdateOutcome::new(UpdateResult::Error).with(failure_notification(failure, "Merge", "Merge Error", "git.merge.error"))
        }
        (UpdateMethod::Rebase, failure) => UpdateOutcome::new(UpdateResult::Error).with(failure_notification(
            failure,
            "Rebase",
            "Rebase Error",
            "git.rebase.update.project.error",
        )),
    }
}

/// The notification for a merge or rebase stopped by files in its way or an error.
fn failure_notification(failure: UpdateFailure, operation: &str, error_title: &str, display_id: &'static str) -> Notice {
    match failure {
        UpdateFailure::UntrackedOverwritten(_) => notification(
            IMPORTANT,
            "untracked.files.overwritten",
            &format!("Untracked Files Prevent {operation}"),
            format!("Move or commit them before {}", operation.to_lowercase()),
            NotificationType::Error,
        ),
        UpdateFailure::LocalChangesOverwritten(blocked) => notification(
            IMPORTANT,
            "git.merge.local.changes.detected",
            error_title,
            format!(
                "Your local changes will be overwritten by {}.<br/>Commit, stash, or revert them to proceed.<br/>{}",
                operation.to_lowercase(),
                blocked.files.iter().map(|file| escape_html(file)).collect::<Vec<_>>().join("<br/>")
            ),
            NotificationType::Error,
        ),
        UpdateFailure::Error(error) | UpdateFailure::InUse { message: error, .. } => {
            let content =
                if operation == "Rebase" { format!("Could not proceed with rebase. {}", escape_html(&error)) } else { escape_html(&error) };
            notification(IMPORTANT, display_id, error_title, content, NotificationType::Error)
        }
        UpdateFailure::Conflicts | UpdateFailure::Unmerged => unresolved("Cannot complete update", ""),
    }
}

/// The message of the stash that has the local changes while `title` runs (`GitChangesSaver.saveLocalChanges`).
pub(crate) fn saved_as(title: &str) -> String {
    let mut words = title.chars();
    let capitalized: String = words.next().into_iter().flat_map(char::to_uppercase).chain(words).collect();
    let now = chrono::Utc::now().timestamp();
    format!("Uncommitted changes before {capitalized} at {}", jolt_ui::date_format::date_time(now))
}

/// What there is to tell about local changes that `title` had stashed.
pub(crate) fn stashed_notice(stashed: GitStashedChanges, title: &str, root: &MachinePath) -> Option<Notice> {
    match stashed {
        GitStashedChanges::None | GitStashedChanges::Restored => None,
        GitStashedChanges::NotRestored(failure) => Some(not_unstashed(failure)),
        // `GitStashChangesSaver.notifyLocalChangesAreNotRestored`.
        GitStashedChanges::Kept => Some(notification(
            IMPORTANT,
            "git.local.changes.not.restored",
            "Local changes were not restored",
            format!("Before {title} your uncommitted changes were saved to stash."),
            NotificationType::Warning,
        )),
        GitStashedChanges::NotStashed(error) => Some(notification(
            IMPORTANT,
            "git.could.not.save.uncommitted.changes",
            &format!("Could not save uncommitted changes on {title}"),
            format!(
                "Could not stash local uncommitted changes:<br/>Cannot stash {}: {}",
                escape_html(&root.display().to_string()),
                escape_html(&error)
            ),
            NotificationType::Error,
        )),
    }
}

/// `GitStashChangesSaver.load`: why the changes didn't come back, or not as they were.
fn not_unstashed(failure: StashPopFailure) -> Notice {
    match failure {
        StashPopFailure::IndexConflict(error) => {
            notification(IMPORTANT, "git.unstash.failed", "Unstash failed due to an index conflict", escape_html(&error), NotificationType::Error)
                .with_details()
        }
        StashPopFailure::Conflicts => notification(
            IMPORTANT,
            "git.unstash.with.conflicts",
            "Local changes were restored with conflicts",
            "Your uncommitted changes were saved to stash.<br/>Unstash is not complete, you have unresolved merges in your working tree<br/>Resolve conflicts and drop the stash."
                .to_owned(),
            NotificationType::Warning,
        ),
        StashPopFailure::UntrackedOverwritten => notification(
            IMPORTANT,
            "untracked.files.overwritten",
            "Untracked Files Prevent Unstash",
            "Move or commit them before unstash".to_owned(),
            NotificationType::Error,
        ),
        StashPopFailure::LocalChangesOverwritten => notification(
            IMPORTANT,
            "git.unstash.failed",
            "Unstash failed",
            "Your local changes would be overwritten by unstash.".to_owned(),
            NotificationType::Error,
        ),
        StashPopFailure::Error(error) => {
            notification(IMPORTANT, "git.unstash.failed", "Unstash failed", escape_html(&error), NotificationType::Error).with_details()
        }
    }
}
