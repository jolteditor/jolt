// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/actions/GitFetch.java
// - plugins/git4idea/backend/src/fetch/GitFetchSupportImpl.kt
// - plugins/git4idea/backend/src/fetch/GitAutoFetchNotificationsService.kt
// - platform/dvcs-impl/src/com/intellij/dvcs/MultiMessage.kt
// - platform/vcs-api/src/com/intellij/vcsUtil/VcsUtil.java (joinWithAnd)
// - plugins/git4idea/backend/src/push/GitPushOperation.java
// - plugins/git4idea/backend/src/push/GitPushRepoResult.java
// - plugins/git4idea/backend/src/push/GitPushResultNotification.java

//! The Git operations behind the Git menu and the Git tool window's toolbars, with the
//! notifications they report through (`VcsNotifier`).

use std::path::Path;

use gpui::App;
use jolt_git::FetchResult;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType};

use crate::main_menu::message;

/// `VcsNotifier.standardNotification`'s group.
pub(crate) const VCS_NOTIFICATIONS: &str = "Vcs Notifications";
/// `GitNotificationIdsHolder`.
const FETCH_RESULT: &str = "git.fetch.result";
const FETCH_RESULT_ERROR: &str = "git.fetch.result.error";
const AUTOFETCH_ENABLED: &str = "git.autofetch.enabled";
/// `GitAutoFetchNotificationsService`: the project property counting the suggestions shown, and
/// how many it shows.
const SUGGESTION_SHOWN_COUNTER: &str = "git.auto.fetch.suggestion.counter";
const MAX_SUGGESTION_SHOW_COUNT: i64 = 3;

/// `VcsUtil.joinWithAnd`: "a", "a and b", "a, b and c", or the first `limit - 1` and "and N
/// others".
pub(crate) fn join_with_and(strings: &[String], limit: usize) -> String {
    let size = strings.len();
    match size {
        0 => return String::new(),
        1 => return strings[0].clone(),
        2 => return format!("{} and {}", strings[0], strings[1]),
        _ => {}
    }
    let limited = limit >= 2 && limit < size;
    let count = if limited { limit } else { size } - 1;
    let mut text = strings[..count].join(", ");
    if limited {
        text.push_str(&format!(" and {} others", size - limit + 1));
    } else {
        text.push_str(&format!(" and {}", strings[size - 1]));
    }
    text
}

/// `MultiMessage.asString` over remotes: the message alone when there is one remote or every
/// remote has the same; else a line for each distinct message naming its remotes, before it
/// (`remote_in_prefix`: "origin: …") or after it ("… in origin").
fn multi_message(remotes: &[String], messages: &[(String, String)], remote_in_prefix: bool) -> String {
    if messages.is_empty() {
        return String::new();
    }
    if remotes.len() == 1 {
        return messages[0].1.clone();
    }
    // Grouped by the trimmed message, in order of first appearance.
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    for (remote, message) in messages {
        let key = message.trim().to_owned();
        match grouped.iter_mut().find(|(text, _)| *text == key) {
            Some((_, names)) => names.push(remote.clone()),
            None => grouped.push((key, vec![remote.clone()])),
        }
    }
    if grouped.len() == 1 && remotes.len() == messages.len() {
        return messages[0].1.clone();
    }
    grouped
        .iter()
        .map(|(message, names)| {
            let names = join_with_and(names, 5);
            if remote_in_prefix { format!("{names}: {message}") } else { format!("{message} in {names}") }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The fetch result's message (`FetchResultImpl.buildMessage`), for the one repository: its
/// errors by remote, then the branches it pruned. HTML's `<br/>` are line breaks here, and the
/// newlines between one remote's pruned branches are spaces, as the HTML shows them.
fn fetch_message(remotes: &[String], results: &[FetchResult]) -> String {
    use jolt_ui::notification_balloon::escape_html;
    let errors: Vec<(String, String)> =
        results.iter().filter_map(|result| result.error.as_deref().map(|error| (result.remote.clone(), escape_html(error)))).collect();
    let pruned: Vec<(String, String)> = results
        .iter()
        .filter(|result| !result.pruned.is_empty())
        .map(|result| (result.remote.clone(), escape_html(&result.pruned.join(" "))))
        .collect();
    [multi_message(remotes, &errors, true), multi_message(remotes, &pruned, false)]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// `GitAutoFetchNotificationsService.shouldShow`: while fetching isn't automatic, the first three
/// fetches suggest it.
fn should_suggest_auto_fetch(root: &Path, auto_fetch: bool) -> bool {
    !auto_fetch && jolt_settings::ProjectProperties::get_int(root, SUGGESTION_SHOWN_COUNTER, 0) < MAX_SUGGESTION_SHOW_COUNT
}

/// The notification a fetch shows (`FetchResultImpl.doShowNotification`): "Fetch failed" with the
/// errors, or "Fetch successful" with the pruned branches, or with the suggestion to fetch
/// automatically and its actions (`GitAutoFetchNotificationsService.createActions`, which count
/// it as shown).
pub(crate) fn fetch_notification(root: &Path, remotes: &[String], results: &[FetchResult], auto_fetch: bool) -> Notification {
    let failed = results.iter().any(|result| result.error.is_some());
    if failed {
        let mut notification =
            Notification::new(VCS_NOTIFICATIONS, "Fetch failed", fetch_message(remotes, results), NotificationType::Error);
        notification.display_id = Some(FETCH_RESULT_ERROR.into());
        return notification;
    }
    let suggest = should_suggest_auto_fetch(root, auto_fetch);
    let message = if suggest {
        "Tip: Enable automatic fetch to stay up to date with remote changes".to_owned()
    } else {
        fetch_message(remotes, results)
    };
    let mut notification = Notification::new(VCS_NOTIFICATIONS, "Fetch successful", message, NotificationType::Information);
    notification.display_id = Some(FETCH_RESULT.into());
    if suggest {
        let counter = jolt_settings::ProjectProperties::get_int(root, SUGGESTION_SHOWN_COUNTER, 0);
        jolt_settings::ProjectProperties::set(root, SUGGESTION_SHOWN_COUNTER, (counter + 1).into());
        let enable = NotificationAction::expiring("Enable automatic fetch", move |window, cx| {
            // `GitVcsSettings.setAutoFetch(true)`: the FETCH strategy.
            let mut options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default();
            options.auto_fetch = true;
            cx.set_global(options);
            jolt_settings::save(cx);
            let mut enabled = Notification::new(
                VCS_NOTIFICATIONS,
                "Automatic fetch enabled",
                "Configure it in Settings | Version control | Git",
                NotificationType::Information,
            );
            enabled.display_id = Some(AUTOFETCH_ENABLED.into());
            crate::workbench::notify(window, enabled, cx);
        });
        let ask_root = root.to_path_buf();
        let do_not_ask = NotificationAction::expiring("Don't ask again", move |_, _| {
            jolt_settings::ProjectProperties::set(&ask_root, SUGGESTION_SHOWN_COUNTER, MAX_SUGGESTION_SHOW_COUNT.into());
        });
        notification.actions = vec![enable, do_not_ask];
        notification.suggestion = true;
    }
    notification
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(remote: &str, error: Option<&str>, pruned: &[&str]) -> FetchResult {
        FetchResult { remote: remote.into(), error: error.map(Into::into), pruned: pruned.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn joins_with_and() {
        let names = |n: usize| (1..=n).map(|i| format!("r{i}")).collect::<Vec<_>>();
        assert_eq!(join_with_and(&names(2), 5), "r1 and r2");
        assert_eq!(join_with_and(&names(3), 5), "r1, r2 and r3");
        assert_eq!(join_with_and(&names(7), 5), "r1, r2, r3, r4 and 3 others");
    }

    #[test]
    fn messages_name_their_remotes_when_they_differ() {
        let remotes = vec!["origin".to_owned(), "fork".to_owned()];
        let same = [result("origin", Some("denied"), &[]), result("fork", Some("denied"), &[])];
        assert_eq!(fetch_message(&remotes, &same), "denied");
        let differ = [result("origin", Some("denied"), &[]), result("fork", None, &["fork/old", "fork/gone"])];
        assert_eq!(fetch_message(&remotes, &differ), "origin: denied\nfork/old fork/gone in fork");
    }
}

/// `GitPushRepoResult.Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PushResultType {
    Success,
    NewBranch,
    UpToDate,
    Forced,
    RejectedNoFf,
    RejectedStaleInfo,
    RejectedOther,
    Error,
}

/// A repository's push (`GitPushRepoResult`): what happened, how many commits went, the source
/// and target branches without their refs prefixes, and the error or the reason given.
#[derive(Clone, Debug)]
pub(crate) struct PushRepoResult {
    pub kind: PushResultType,
    pub commits: Option<usize>,
    pub source: String,
    pub target: String,
    pub fetch_first: bool,
    pub error: Option<String>,
}

/// `GitBranchUtil.stripRefsPrefix`.
fn strip_refs_prefix(name: &str) -> &str {
    ["refs/heads/", "refs/remotes/", "refs/tags/", "refs/"].iter().find_map(|prefix| name.strip_prefix(prefix)).unwrap_or(name)
}

/// `GitPushOperation.push` for one repository: the source's result among the refs git reports
/// (`convertFromNative`), its commits counted when it pushed some, or the error.
pub(crate) fn push_repo_result(
    repository: &jolt_git::Repository,
    output: &jolt_git::PushOutput,
    source: &str,
    target: &str,
) -> PushRepoResult {
    let (source_name, target_name) = (strip_refs_prefix(source).to_owned(), strip_refs_prefix(target).to_owned());
    let Some(result) = output.results.iter().find(|result| result.from == source).or_else(|| output.results.first()) else {
        return PushRepoResult {
            kind: PushResultType::Error,
            commits: None,
            source: source_name,
            target: target_name,
            fetch_first: false,
            error: output.error.clone(),
        };
    };
    use jolt_git::PushRefType;
    let kind = match result.kind {
        PushRefType::Success => PushResultType::Success,
        PushRefType::ForcedUpdate => PushResultType::Forced,
        PushRefType::NewRef => PushResultType::NewBranch,
        PushRefType::UpToDate => PushResultType::UpToDate,
        PushRefType::Rejected if result.is_non_ff() => PushResultType::RejectedNoFf,
        PushRefType::Rejected if result.is_stale_info() => PushResultType::RejectedStaleInfo,
        PushRefType::Rejected | PushRefType::Deleted => PushResultType::RejectedOther,
    };
    // `collectNumberOfPushedCommits`: only for a plain success, from its range.
    let commits =
        (kind == PushResultType::Success).then(|| result.range.as_deref().and_then(|range| repository.count_commits(range))).flatten();
    PushRepoResult { kind, commits, source: source_name, target: target_name, fetch_first: result.is_fetch_first(), error: None }
}

/// `GitPushResultNotification.formRepoDescription`, without tags: a rejection after an update says how the update went,
/// and one without how many commits of the remote's are in the way, if that is known.
fn push_description(
    result: &PushRepoResult,
    update: Option<crate::update_process::UpdateResult>,
    remote_commits: Option<usize>,
    cx: &App,
) -> String {
    use crate::update_process::UpdateResult;
    use jolt_ui::notification_balloon::escape_html;
    let (source, target) = (&*escape_html(&result.source), &*escape_html(&result.target));
    let text = |key: &str, args: &[&str]| message("messages.GitBundle", &format!("push.notification.description.{key}"), args, cx);
    match (result.kind, update) {
        (PushResultType::Success, _) => text("pushed", &[&result.commits.unwrap_or(0).to_string(), target]),
        (PushResultType::NewBranch, _) => text("new.branch", &[source, target]),
        (PushResultType::UpToDate, _) => text("up.to.date", &[]),
        (PushResultType::Forced, _) => text("force.pushed", &[source, target]),
        (PushResultType::RejectedNoFf, Some(update)) => match update {
            UpdateResult::Success | UpdateResult::NothingToUpdate => text("rejected", &[target]),
            UpdateResult::SuccessWithResolvedConflicts => text("rejected.and.conflicts", &[]),
            UpdateResult::Incomplete => text("rejected.and.incomplete", &[]),
            UpdateResult::Cancel => text("rejected.and.cancelled", &[]),
            UpdateResult::Error | UpdateResult::NotReady => text("rejected.and.failed", &[]),
        },
        (PushResultType::RejectedNoFf, None) if result.fetch_first => text("rejected.fetch.first", &[target]),
        (PushResultType::RejectedNoFf, None) => match remote_commits {
            Some(count) => text("rejected.remote.commits", &[target, &count.to_string(), source]),
            None => text("rejected", &[target]),
        },
        (PushResultType::RejectedStaleInfo, _) => text("push.with.lease.rejected", &[source, target]),
        (PushResultType::RejectedOther, _) => text("rejected.by.remote", &[source, target]),
        (PushResultType::Error, _) => escape_html(result.error.as_deref().unwrap_or_default()).to_string(),
    }
}

/// The id of a push's notification (`GitNotificationIdsHolder.PUSH_RESULT`).
pub(crate) const PUSH_RESULT: &str = "git.push.result";

/// `GitPushResultNotification.create` for a project's only repository: a success, in the
/// standard group, says what it pushed; a rejection is a warning and an error an error, in the
/// important group, sticky. The notification has no title of its own: its content starts with the
/// title in bold on a line of its own (`emulateTitle`).
/// A success after updates the branch took commits in says how many (`single.repo.success.description`).
pub(crate) fn push_notification(
    result: &PushRepoResult,
    update: Option<crate::update_process::UpdateResult>,
    received: Option<usize>,
    remote_commits: Option<usize>,
    cx: &App,
) -> Notification {
    use PushResultType::*;
    let text = |key: &str, args: &[&str]| message("messages.GitBundle", &format!("push.notification.{key}"), args, cx);
    let description = push_description(result, update, remote_commits, cx);
    let (title, description, kind, group) = match result.kind {
        Error => (text("push.failed.title", &[]), description, NotificationType::Error, crate::update_process::IMPORTANT),
        RejectedNoFf | RejectedStaleInfo | RejectedOther => {
            (text("rejected.title", &[]), description, NotificationType::Warning, crate::update_process::IMPORTANT)
        }
        _ => {
            let received = received.filter(|count| *count > 0);
            let received = received.map(|count| text("single.repo.success.description", &[&count.to_string()])).unwrap_or_default();
            (description, received, NotificationType::Information, VCS_NOTIFICATIONS)
        }
    };
    let content = format!("<b>{}</b><br/>{description}", jolt_ui::notification_balloon::escape_html(&title));
    let mut notification = Notification::new(group, "", content, kind);
    notification.display_id = Some(PUSH_RESULT.into());
    notification.sticky = group != VCS_NOTIFICATIONS;
    notification
}
