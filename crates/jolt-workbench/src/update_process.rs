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

use jolt_git::{FetchTagsMode, RefKind, RepositoryState, StashPopFailure, UpdateFailure};
use jolt_ui::notification_balloon::{Notification, NotificationType, escape_html};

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

/// `GitUpdateProcess.update` for the repository's current branch, run off the main thread.
/// `check_tracked` reports a branch without an upstream (`checkForTrackedBranchExistence`), as
/// Update Project does and a push's update doesn't.
/// `tags` are the settings' fetch tags mode (`GitFetchSpec`).
pub(crate) fn update(repository: &Repository, method: UpdateMethod, tags: FetchTagsMode, check_tracked: bool) -> UpdateOutcome {
    update_from(repository, method, tags, check_tracked, None)
}

/// The update from `upstream` (its remote and its name as the log shows it) rather than the
/// branch's own (`GitUpdateExecutionProcess.launchUpdate` with a branch pair, as a pull with
/// `--rebase` gives it).
pub(crate) fn update_from(
    repository: &Repository,
    method: UpdateMethod,
    tags: FetchTagsMode,
    check_tracked: bool,
    upstream: Option<(String, String)>,
) -> UpdateOutcome {
    // `isUpdateNotReady`: a rebase in progress, or files with conflicts.
    if repository.here().state() == RepositoryState::Rebasing {
        return UpdateOutcome::new(UpdateResult::NotReady).with(unresolved(
            "Cannot update",
            "Then you may <b>continue rebase</b>. <br/> You also may <b>abort rebase</b> to restore the original branch and stop rebasing.",
        ));
    }
    if repository.here().has_conflicts() {
        return UpdateOutcome::new(UpdateResult::NotReady).with(unresolved("Cannot update", ""));
    }
    // `checkTrackedBranchesConfiguration`: the current branch and its upstream, which must exist.
    let Some(branch) = repository.here().current_branch() else {
        return UpdateOutcome::new(UpdateResult::NotReady).with(notification(
            IMPORTANT,
            "git.update.detached.head.error",
            "Cannot Update: No Current Branch",
            "You are in the 'detached HEAD' state, which means that you're not on any branch<br/>Checkout a branch to be able to update the project."
                .to_owned(),
            NotificationType::Error,
        ));
    };
    let refs = repository.here().refs().unwrap_or_default();
    let upstream = upstream
        .or_else(|| refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == branch).and_then(|r| r.upstream.clone()))
        .filter(|(_, name)| refs.iter().any(|r| r.kind == RefKind::RemoteBranch && r.name == *name));
    let Some((remote, upstream)) = upstream else {
        let outcome = UpdateOutcome::new(UpdateResult::NotReady);
        return if check_tracked {
            outcome.with(notification(
                IMPORTANT,
                "git.update.no.tracked.branch.error",
                "Cannot update",
                format!("<code>{}</code> has no tracked branch", escape_html(&branch)),
                NotificationType::Error,
            ))
        } else {
            outcome
        };
    };
    // `fetchAndNotify`: the upstream's remote only.
    let fetched = repository.here().fetch(&remote, tags);
    if let Some(error) = fetched.error {
        return UpdateOutcome::new(UpdateResult::NotReady).with(notification(
            VCS_NOTIFICATIONS,
            "git.fetch.result.error",
            "Update failed",
            escape_html(&error),
            NotificationType::Error,
        ));
    }
    let upstream_ref = format!("refs/remotes/{upstream}");
    let branch_ref = format!("refs/heads/{branch}");
    // `GitUpdater.isUpdateNeeded`: the upstream has commits the branch lacks; a reset drops the
    // local ones too, so it runs unless the branch is at the upstream already.
    let needed = match method {
        // The upstream as the fetch left it (`updateImpl` reads it again).
        UpdateMethod::Reset => {
            let fetched = repository.here().refs().unwrap_or_default();
            repository.here().head()
                != fetched.iter().find(|r| r.kind == RefKind::RemoteBranch && r.name == upstream).map(|r| r.target.clone())
        }
        _ => repository.here().has_commits_beyond("HEAD", &upstream_ref),
    };
    if !needed {
        return UpdateOutcome::new(UpdateResult::NothingToUpdate);
    }
    let start = repository.here().merge_base(&branch_ref, &upstream_ref);
    // The updaters name the upstream as git shows it (`GitRemoteBranch.getName`), which the merge
    // commit's message takes.
    let mut outcome = if method == UpdateMethod::Reset {
        // `GitResetUpdater`: the branch checked out again at the upstream, nothing saved.
        match repository.here().reset_branch_to(&branch, &upstream) {
            Ok(()) => UpdateOutcome::new(UpdateResult::Success),
            Err(error) => UpdateOutcome::new(UpdateResult::Error).with(notification(
                IMPORTANT,
                "git.update.error",
                "Update failed",
                escape_html(&error.to_string()),
                NotificationType::Error,
            )),
        }
    } else {
        update_branch(repository, method, &upstream)
    };
    // `GitUpdatedRanges`: the merge base again, once updated.
    let end = repository.here().merge_base(&branch_ref, &upstream_ref);
    outcome.range = start.zip(end);
    outcome
}

/// `updateImpl`'s updater inside `GitPreservingProcess`: the local changes stashed when the
/// update needs it, the merge or rebase, and the changes restored after a success.
fn update_branch(repository: &Repository, method: UpdateMethod, upstream: &str) -> UpdateOutcome {
    let changes = repository.here().has_tracked_changes();
    // `tryFastForwardMergeForRebaseUpdaters`: a rebase over local changes fast-forwards if it can,
    // which leaves them as they are.
    if method == UpdateMethod::Rebase && changes && repository.here().merge_fast_forward(upstream) {
        return UpdateOutcome::new(UpdateResult::Success);
    }
    // `isSaveNeeded`: a rebase saves any local change, a merge those it would touch.
    let save = match method {
        UpdateMethod::Merge => repository.here().merge_needs_save(&format!("HEAD..{upstream}")),
        UpdateMethod::Rebase => changes,
        UpdateMethod::Reset => false,
    };
    let saved = if save {
        match save_changes(repository, "Update") {
            Ok(saved) => saved,
            Err(notice) => return UpdateOutcome::new(UpdateResult::Error).with(notice),
        }
    } else {
        false
    };
    let mut outcome = match method {
        UpdateMethod::Rebase => rebased(repository.here().rebase_update(upstream)),
        _ => merged(repository.here().merge_update(upstream)),
    };
    if !saved {
        return outcome;
    }
    // `GitPreservingProcess`: the changes come back after a success, else stay saved.
    if outcome.result.is_success() && outcome.result != UpdateResult::Incomplete {
        if let Some(problem) = restore(repository, false) {
            outcome.notifications.push(problem);
        }
    } else {
        outcome.notifications.push(not_restored("Update"));
    }
    outcome
}

/// `GitMergeUpdater.doUpdate`'s result.
fn merged(result: Result<(), UpdateFailure>) -> UpdateOutcome {
    match result {
        Ok(()) => UpdateOutcome::new(UpdateResult::Success),
        Err(UpdateFailure::Conflicts) => UpdateOutcome::new(UpdateResult::Incomplete).with(unresolved("Cannot complete update", "")),
        Err(failure) => {
            UpdateOutcome::new(UpdateResult::Error).with(failure_notification(failure, "Merge", "Merge Error", "git.merge.error"))
        }
    }
}

/// `GitRebaseUpdater.doUpdate`'s result (`GitRebaser.handleRebaseFailure`).
fn rebased(result: Result<(), UpdateFailure>) -> UpdateOutcome {
    match result {
        Ok(()) => UpdateOutcome::new(UpdateResult::Success),
        Err(UpdateFailure::Conflicts) => UpdateOutcome::new(UpdateResult::Incomplete).with(unresolved(
            "Cannot continue rebase",
            "Then you may <b>continue rebase</b>. <br/> You also may <b>abort rebase</b> to restore the original branch and stop rebasing.",
        )),
        Err(failure) => UpdateOutcome::new(UpdateResult::Error).with(failure_notification(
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

/// `GitPreservingProcess.save`: stashes the local changes before the operation called `title`, and tells whether there were any; or
/// what to report when that fails.
pub(crate) fn save_changes(repository: &Repository, title: &str) -> Result<bool, Notice> {
    let mut words = title.chars();
    let capitalized: String = words.next().into_iter().flat_map(char::to_uppercase).chain(words).collect();
    let now = chrono::Utc::now().timestamp();
    let message = format!("Uncommitted changes before {capitalized} at {}", jolt_ui::date_format::date_time(now));
    repository.here().stash_save(&message).map_err(|error| {
        notification(
            IMPORTANT,
            "git.could.not.save.uncommitted.changes",
            &format!("Could not save uncommitted changes on {title}"),
            format!(
                "Could not stash local uncommitted changes:<br/>Cannot stash {}: {}",
                escape_html(&repository.root().display().to_string()),
                escape_html(&error.presentable())
            ),
            NotificationType::Error,
        )
    })
}

/// `GitChangesSaver.notifyLocalChangesAreNotRestored`: the changes stay in the stash after the operation called `title`.
pub(crate) fn not_restored(title: &str) -> Notice {
    notification(
        IMPORTANT,
        "git.local.changes.not.restored",
        "Local changes were not restored",
        format!("Before {title} your uncommitted changes were saved to stash."),
        NotificationType::Warning,
    )
}

/// `GitStashChangesSaver.load`: `git stash pop`, `with_index` if the staging area is in use, and what to report when it stops.
pub(crate) fn restore(repository: &Repository, with_index: bool) -> Option<Notice> {
    let failure = repository.here().unstash(None, true, with_index).err()?;
    Some(match failure {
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
    })
}
