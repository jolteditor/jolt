// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/push/GitPushOperation.java
// - plugins/git4idea/backend/src/push/GitRejectedPushUpdateDialog.kt
// - plugins/git4idea/backend/src/push/GitPusher.kt

//! A push (`GitPushOperation.execute`): pushes, and when the remote rejects the current branch's
//! push to the branch it tracks because it has other commits, asks how to update
//! (`GitRejectedPushUpdateDialog`), or updates as it was told to remember, then pushes again,
//! at most ten times; then reports the result.

use gpui::{AnyWindowHandle, App, AppContext as _, WeakEntity};
use jolt_git::Repository;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};

use crate::git_operations::{PushRepoResult, PushResultType, push_notification, push_repo_result};
use crate::push_dialog::PushRequest;
use crate::update_process::{self, UpdateMethod, UpdateResult};
use crate::workbench::{Workbench, notify};

/// `GitPushOperation.MAX_PUSH_ATTEMPTS`.
const MAX_PUSH_ATTEMPTS: usize = 10;

/// A push in progress.
#[derive(Clone)]
pub(crate) struct Push {
    pub repository: Repository,
    pub request: std::sync::Arc<PushRequest>,
    pub force: bool,
    pub window: AnyWindowHandle,
    pub workbench: WeakEntity<Workbench>,
}

/// What the updates between pushes did: the worst result, and the commits they brought.
#[derive(Clone, Default)]
struct Updates {
    result: Option<UpdateResult>,
    /// The merge base before the first update and after the last.
    range: Option<(String, String)>,
}

impl Push {
    pub(crate) fn start(self, cx: &mut App) {
        self.attempt(0, None, Updates::default(), cx);
    }

    /// One push (`GitPushOperation.push`), then its result handled.
    fn attempt(self, attempt: usize, method: Option<UpdateMethod>, updates: Updates, cx: &mut App) {
        let request = self.request.clone();
        let repository = self.repository.clone();
        let force = self.force;
        let task = cx.background_spawn(async move {
            let result = push_once(&repository, &request, force);
            use PushResultType::{Forced, NewBranch, Success, UpToDate};
            if matches!(result.kind, Success | NewBranch | Forced | UpToDate) {
                crate::push_targets::remember(&request.project, &repository, &request);
            }
            result
        });
        cx.spawn(async move |cx| {
            let result = task.await;
            cx.update(|cx| self.pushed(result, attempt, method, updates, cx));
        })
        .detach();
    }

    /// `GitPushOperation.execute`'s loop: a rejection of the current branch's push to its upstream
    /// asks how to update, the first time unless told to update silently, then updates and pushes
    /// again; anything else ends it.
    fn pushed(self, result: PushRepoResult, attempt: usize, method: Option<UpdateMethod>, updates: Updates, cx: &mut App) {
        let rejected = result.kind == PushResultType::RejectedNoFf;
        if !rejected || self.force || !self.request.tracked_target || !self.request.current_source || attempt + 1 >= MAX_PUSH_ATTEMPTS {
            self.finish(result, updates, cx);
            return;
        }
        if let Some(method) = method {
            self.update(method, attempt, updates, cx);
            return;
        }
        // `GitVcsSettings.autoUpdateIfPushRejected`: "Auto-update if push of the current branch was
        // rejected".
        let auto = update_process::git_options(cx).auto_update_on_push;
        let saved = UpdateMethod::saved(cx);
        if auto {
            self.update(saved, attempt, updates, cx);
            return;
        }
        // `findRootsWithMergeCommits`: rebasing the branch's merge commits would bring their
        // conflicts back.
        let problem = self
            .repository
            .has_merges_with_conflicts(&format!("refs/remotes/{}", self.request.target.remote_branch()), &self.request.source.revision());
        let this = self.clone();
        let shown = cx.update_window(self.window, |_, window, cx| {
            let dialog = rejected_dialog(&self.request.source.presentation(), saved, problem);
            AlertDialog::show_checked(
                dialog,
                window,
                move |choice, remember, cx| {
                    let method = match choice {
                        Some(0) => UpdateMethod::Merge,
                        Some(1) => UpdateMethod::Rebase,
                        _ => {
                            this.finish(result, updates, cx);
                            return;
                        }
                    };
                    // `showDialogAndGetExitCode` and `savePushUpdateSettings`.
                    update_process::update_git_options(cx, |options| options.auto_update_on_push = remember);
                    if !problem && method != saved {
                        method.save(cx);
                    }
                    this.update(method, attempt, updates, cx);
                },
                cx,
            );
        });
        if shown.is_err() {
            log::warn!("the push's window is gone");
        }
    }

    /// `GitPushOperation.update`: the update, then another push unless it failed or left
    /// conflicts to check.
    fn update(self, method: UpdateMethod, attempt: usize, mut updates: Updates, cx: &mut App) {
        let repository = self.repository.clone();
        let tags = jolt_git::FetchTagsMode::from_index(update_process::git_options(cx).fetch_tags);
        let task = cx.background_spawn(async move { update_process::update(&repository, method, tags, false) });
        cx.spawn(async move |cx| {
            let outcome = task.await;
            cx.update(|cx| {
                for notice in outcome.notifications {
                    notify(&self.workbench, notice.notification(), cx);
                }
                updates.result = Some(updates.result.map_or(outcome.result, |result| result.max(outcome.result)));
                if let Some((start, end)) = outcome.range {
                    updates.range = Some(updates.range.take().map_or((start.clone(), end.clone()), |(first, _)| (first, end)));
                }
                let result = outcome.result;
                if !result.is_success() || matches!(result, UpdateResult::SuccessWithResolvedConflicts | UpdateResult::Incomplete) {
                    // The rejection stands, reported with the update's result.
                    let rejected = PushRepoResult {
                        kind: PushResultType::RejectedNoFf,
                        commits: None,
                        source: self.request.source.presentation(),
                        target: self.request.target.remote_branch(),
                        fetch_first: false,
                        error: None,
                    };
                    self.finish(rejected, updates, cx);
                } else {
                    self.attempt(attempt + 1, Some(method), updates, cx);
                }
            });
        })
        .detach();
    }

    /// `GitPusher.push`'s end: the result notification, with the commits the updates brought, and
    /// the views refreshed.
    fn finish(self, result: PushRepoResult, updates: Updates, cx: &mut App) {
        let received = updates.range.as_ref().and_then(|(start, end)| self.repository.count_commits(&format!("{start}..{end}")));
        notify(&self.workbench, push_notification(&result, updates.result, received), cx);
        self.workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
    }
}

/// `GitPushOperation.doPush` for the request, read into the source's result.
fn push_once(repository: &Repository, request: &PushRequest, force: bool) -> PushRepoResult {
    let source = request.source.revision();
    let target = format!("refs/remotes/{}", request.target.remote_branch());
    // `createPushSpec`: the target's full name to set an upstream, and for a commit, which doesn't tell git what to make.
    let target_ref = if request.set_upstream || !request.source.is_branch() {
        format!("refs/heads/{}", request.target.branch)
    } else {
        request.target.branch.clone()
    };
    // `ForceMode.FORCE_WITH_LEASE`, as `git.use.push.force.with.lease` is on by default.
    let force = if force {
        jolt_git::Force::WithLease { branch: request.target.branch.clone(), hash: request.expected_hash.clone() }
    } else {
        jolt_git::Force::None
    };
    let options = jolt_git::PushOptions {
        remote: request.target.remote.clone(),
        spec: format!("{source}:{target_ref}"),
        set_upstream: request.set_upstream,
        force,
        tag_mode: request.tag_mode.clone(),
        skip_hooks: false,
    };
    let output = repository.push(&options);
    push_repo_result(repository, &output, &source, &target)
}

/// `GitRejectedPushUpdateDialog` for the project's one repository: Merge, Rebase (or Rebase
/// Anyway over merge commits) and Cancel, Merge the default unless rebasing is the saved method,
/// and whether to update silently from now on.
fn rejected_dialog(branch: &str, saved: UpdateMethod, problem: bool) -> AlertOptions {
    // `makeDescription`, its HTML's no-break space after the first sentence kept.
    let ending = if problem {
        "Remote changes need to be merged before pushing.\n\nIn this case merge is highly recommended, because there are non-pushed merge commits. \nRebasing them can lead to problems."
    } else {
        "Remote changes need to be merged before pushing."
    };
    // `setDefaultAndFocusedActions`.
    let default = if !problem && saved == UpdateMethod::Rebase { 1 } else { 0 };
    AlertOptions {
        title: "Push Rejected".into(),
        message: format!("Push of the current branch \"{branch}\" was rejected.\u{00A0}{ending}").into(),
        // `push.rejected.merge`, `push.rejected.rebase` (or `.rebase.anyway`) and CommonBundle's Cancel.
        options: vec!["&Merge".into(), if problem { "Rebase Anyway".into() } else { "&Rebase".into() }, "Cancel".into()],
        default,
        icon: AlertIcon::Warning,
        // `CommonBundle.settingsTitle`: "Settings" on current macOS.
        do_not_ask: Some(
            "Remember the update method and update silently in the future. Change this later in Settings | Version Control.".into(),
        ),
        help: Some("reference.VersionControl.Git.UpdateOnRejectedPushDialog"),
    }
}
