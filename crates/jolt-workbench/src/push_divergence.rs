// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/dvcs-api/src/com/intellij/dvcs/push/PushDivergence.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushDivergenceBanner.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/push/ui/PushDivergenceRules.kt
// - plugins/git4idea/backend/src/push/GitPushDivergenceDetector.kt

//! The commits at a push's target that the pushed source lacks, for which a remote rejects the push.

use gpui::App;
use jolt_git::Progress;
use jolt_ui::notification_balloon::escape_html;

use crate::git::Repository;
use crate::push_dialog::{PushSource, PushTarget};

/// `PushDivergence`. A force push with lease expects the target at `remote_tip`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PushDivergence {
    /// The remote has commits that aren't fetched, which only a fetch can count.
    FetchRequired {
        remote_tip: String,
    },
    Diverged {
        remote_commits: usize,
        remote_tip: String,
        log_branches: Vec<String>,
    },
}

impl PushDivergence {
    pub(crate) fn remote_tip(&self) -> &str {
        match self {
            Self::FetchRequired { remote_tip } | Self::Diverged { remote_tip, .. } => remote_tip,
        }
    }

    /// How many commits a force push replaces, as far as is known (`getRemoteCommitCount`).
    pub(crate) fn remote_commits(&self) -> usize {
        match self {
            Self::FetchRequired { .. } => 0,
            Self::Diverged { remote_commits, .. } => *remote_commits,
        }
    }
}

/// `GitPushDivergenceDetector.detectBlocking`: none where the target has nothing that the source lacks, or the source has
/// nothing to push. With `asking` the remote tells where the target is by now, which uses the network.
pub(crate) async fn detect(
    repository: &Repository,
    source: &PushSource,
    target: &PushTarget,
    asking: Option<&Progress>,
) -> Option<PushDivergence> {
    if target.new_branch {
        return None;
    }
    let tracked = repository.resolve(&format!("refs/remotes/{}", target.remote_branch())).await?;
    let told = match asking {
        Some(progress) => repository.remote_branch_commit(&target.remote, &target.branch, progress).await,
        None => None,
    };
    let remote_tip = match told {
        Some(Ok(Some(hash))) => hash,
        // The branch is gone.
        Some(Ok(None)) => return None,
        Some(Err(error)) => {
            log::info!("cannot ask {} for {}: {error}", target.remote, target.branch);
            tracked.clone()
        }
        None => tracked.clone(),
    };
    if remote_tip != tracked && !repository.resolves(&remote_tip).await {
        return Some(PushDivergence::FetchRequired { remote_tip: tracked });
    }
    let (outgoing, remote_commits) = repository.left_right_count(&source.revision(), &remote_tip).await?;
    if outgoing == 0 || remote_commits == 0 {
        return None;
    }
    let log_branches = match source {
        PushSource::Branch(branch) => vec![branch.clone(), target.remote_branch()],
        PushSource::Revision { .. } | PushSource::Detached(_) => Vec::new(),
    };
    Some(PushDivergence::Diverged { remote_commits, remote_tip, log_branches })
}

/// `BannerText` for one repository, as HTML: `branch` is the pushed one, if it is one.
pub(crate) fn banner_text(
    divergence: &PushDivergence,
    branch: Option<&str>,
    can_force_push: bool,
    is_fetch_failed: bool,
    cx: &App,
) -> String {
    let key = match divergence {
        PushDivergence::Diverged { .. } if can_force_push => "push.divergence.banner.diverged",
        PushDivergence::Diverged { .. } => "push.divergence.banner.diverged.no.force",
        PushDivergence::FetchRequired { .. } if is_fetch_failed => "push.divergence.banner.fetch.failed",
        PushDivergence::FetchRequired { .. } => "push.divergence.banner.fetch.required",
    };
    let count = divergence.remote_commits().to_string();
    match branch {
        Some(branch) => dvcs_message(key, &[&escape_html(branch), &count], cx),
        None => dvcs_message(&format!("{key}.unnamed"), &[&count], cx),
    }
}

/// What is asked before a force push to `target` (`ForcePushAction.confirmForcePush`), which replaces `commits` of the
/// remote's as far as is known. As HTML.
pub(crate) fn force_push_question(target: &str, commits: usize, cx: &App) -> String {
    let name = format!("'{}'", escape_html(target));
    match commits {
        0 => dvcs_message("action.force.push.to.confirmation.text", &[&name], cx),
        commits => dvcs_message("action.force.push.to.confirmation.text.with.commits", &[&name, &commits.to_string()], cx),
    }
}

/// The message dialog that asks it, whose first option is the push.
pub(crate) fn force_push_alert(question: &str, do_not_ask: Option<String>, cx: &App) -> jolt_ui::alert_dialog::AlertOptions {
    jolt_ui::alert_dialog::AlertOptions {
        title: dvcs_message("force.push.dialog.title", &[], cx).into(),
        message: format!("<html>{question}</html>").into(),
        options: vec![crate::main_menu::control_text("messages.DvcsBundle", "action.force.push", &[], cx), "Cancel".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Warning,
        do_not_ask: do_not_ask.map(Into::into),
        help: None,
    }
}

/// `DvcsBundle.message`.
pub(crate) fn dvcs_message(key: &str, args: &[&str], cx: &App) -> String {
    crate::main_menu::message("messages.DvcsBundle", key, args, cx)
}
