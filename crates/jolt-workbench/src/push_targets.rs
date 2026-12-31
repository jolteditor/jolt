// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/push/GitPushTargetCompletionProvider.kt
// - plugins/git4idea/backend/src/push/GitPushOperation.java (recordRecentPushTargets)
// - plugins/git4idea/shared/src/git4idea/config/GitVcsSettings.java (getRecentPushTargets, addRecentPushTarget)
// - platform/dvcs-api/src/com/intellij/dvcs/push/PushSettings.java (FORCE_PUSH_TARGETS)

//! What each project keeps of where it pushed to: the branches suggested for a push, those pushed to before and those of the
//! remotes, and the ones that a force push doesn't ask about.

use gpui::App;
use jolt_editor::FieldValue;
use jolt_git::{Ref, RefKind};
use jolt_settings::ProjectProperties;
use jolt_util::machine_path::MachinePath;
use serde::{Deserialize, Serialize};

use crate::git::Repository;
use crate::push_dialog::{PushRequest, PushTarget};

/// Where they are kept.
const RECENT_KEY: &str = "git.recent.push.targets";
const FORCE_KEY: &str = "git.force.push.targets";
/// `GitVcsSettings.RECENT_PUSH_TARGETS_LIMIT`, for each repository.
const RECENT_LIMIT: usize = 10;
/// `GitRemote.ORIGIN`.
const ORIGIN: &str = "origin";

/// `GitPushTargetHistoryEntry`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RecentTarget {
    /// The repository's root.
    repository: String,
    source: String,
    remote: String,
    branch: String,
}

/// `ForcePushTargetInfo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ForceTarget {
    remote: String,
    branch: String,
}

fn force_targets(project: &MachinePath) -> Vec<ForceTarget> {
    ProjectProperties::get(project, FORCE_KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
}

/// `containsForcePushTarget`: whether a force push to it goes without a question.
pub(crate) fn is_forced_silently(project: &MachinePath, target: &PushTarget) -> bool {
    force_targets(project).iter().any(|known| known.remote == target.remote && known.branch == target.branch)
}

/// `addForcePushTarget`.
pub(crate) fn force_silently(project: &MachinePath, target: &PushTarget) {
    if !is_forced_silently(project, target) {
        let mut targets = force_targets(project);
        targets.push(ForceTarget { remote: target.remote.clone(), branch: target.branch.clone() });
        ProjectProperties::set(project, FORCE_KEY, serde_json::to_value(targets).unwrap_or_default());
    }
}

fn stored(project: &MachinePath) -> Vec<RecentTarget> {
    ProjectProperties::get(project, RECENT_KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
}

/// The branches of `remote` that `source` was pushed to, the last one first.
fn recent(project: &MachinePath, repository: &Repository, source: &str, remote: &str) -> Vec<String> {
    let root = repository.root().to_string_lossy();
    let is_of_source = |entry: &RecentTarget| entry.repository == root && entry.source == source && entry.remote == remote;
    stored(project).into_iter().filter(is_of_source).map(|entry| entry.branch).collect()
}

/// `addRecentPushTarget`: this one is the last one now.
fn add(entries: &mut Vec<RecentTarget>, new: RecentTarget) {
    entries.retain(|entry| *entry != new);
    let repository = new.repository.clone();
    entries.insert(0, new);
    let mut kept = 0;
    entries.retain(|entry| {
        kept += usize::from(entry.repository == repository);
        entry.repository != repository || kept <= RECENT_LIMIT
    });
}

/// `recordRecentPushTargets`: keeps where a push went, unless the dialog would propose that anyway.
pub(crate) async fn remember(project: &MachinePath, repository: &Repository, request: &PushRequest) {
    let Some(source) = request.source.branch() else { return };
    let (refs, remotes) = (repository.refs().await.unwrap_or_default(), repository.remotes().await.unwrap_or_default());
    let proposed = PushTarget::default_for(&request.source, None, &refs, &remotes);
    if proposed.is_some_and(|proposed| proposed.remote == request.target.remote && proposed.branch == request.target.branch) {
        return;
    }
    let mut entries = stored(project);
    let new = RecentTarget {
        repository: repository.root().to_string_lossy().into_owned(),
        source: source.to_owned(),
        remote: request.target.remote.clone(),
        branch: request.target.branch.clone(),
    };
    add(&mut entries, new);
    ProjectProperties::set(project, RECENT_KEY, serde_json::to_value(entries).unwrap_or_default());
}

/// A remote's branch: the remote, the branch's name there, and both as the log shows them.
fn split<'a>(name: &'a str, remotes: &'a [String]) -> Option<(&'a str, &'a str)> {
    let of_remote = |remote: &'a String| Some((remote.as_str(), name.strip_prefix(remote.as_str())?.strip_prefix('/')?));
    // A remote's name can have slashes.
    remotes.iter().filter_map(of_remote).max_by_key(|(remote, _)| remote.len())
}

/// The branches of all remotes by their names there, `origin`'s first (`REMOTE_BRANCH_COMPARATOR`).
fn remote_branches(refs: &[Ref], remotes: &[String]) -> Vec<String> {
    let branches = refs.iter().filter(|r| r.kind == RefKind::RemoteBranch);
    let mut branches: Vec<_> = branches.filter_map(|r| split(&r.name, remotes)).collect();
    let utf16 = |text: &str| text.encode_utf16().collect::<Vec<_>>();
    branches.sort_by_cached_key(|(remote, branch)| (*remote != ORIGIN, utf16(remote), utf16(branch)));
    branches.into_iter().map(|(_, branch)| branch.to_owned()).collect()
}

/// `getVariants`: the recent ones, then the others in their order. A branch that several remotes have is there for each.
fn arrange(recent: Vec<String>, branches: Vec<String>) -> Vec<(String, bool)> {
    let mut names: Vec<(String, bool)> = Vec::new();
    for name in recent {
        if !names.iter().any(|(known, _)| *known == name) {
            names.push((name, true));
        }
    }
    let known = names.clone();
    names.extend(branches.into_iter().filter(|name| !known.iter().any(|(known, _)| known == name)).map(|name| (name, false)));
    names
}

/// What to suggest where `source` is pushed to a branch of `remote`.
pub(crate) fn suggested(
    project: &MachinePath,
    repository: &Repository,
    source: Option<&str>,
    remote: &str,
    refs: &[Ref],
    remotes: &[String],
    cx: &App,
) -> Vec<FieldValue> {
    let recent = source.map(|source| recent(project, repository, source, remote)).unwrap_or_default();
    let note = crate::main_menu::git_message("push.dialog.target.completion.recently.pushed", cx);
    let value = |(name, is_recent): (String, bool)| FieldValue {
        text: name.into(),
        // `AllIcons.Vcs.History`.
        icon: is_recent.then(|| "expui/general/history.svg".into()),
        note: if is_recent { note.clone().into() } else { Default::default() },
    };
    arrange(recent, remote_branches(refs, remotes)).into_iter().map(value).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn origins_branches_come_first() {
        let branch = |name: &str| Ref { name: name.into(), kind: RefKind::RemoteBranch, target: String::new(), upstream: None };
        let refs = ["a/x", "a/b/y", "origin/z", "origin/B", "origin/a", "gone/w"].map(branch);
        assert_eq!(remote_branches(&refs, &texts(&["a", "a/b", "origin"])), ["B", "a", "z", "x", "y"]);
    }

    /// `GitPushTargetCompletionProviderTest`.
    #[test]
    fn recent_ones_come_first() {
        let shown = |recent: &[&str], branches: &[&str]| {
            let arranged = arrange(texts(recent), texts(branches)).into_iter();
            arranged.map(|(name, is_recent)| if is_recent { format!("{name}*") } else { name }).collect::<Vec<_>>()
        };
        assert_eq!(shown(&["b", "new", "b"], &["a", "b", "c", "a"]), ["b*", "new*", "a", "c", "a"]);
        assert_eq!(shown(&[], &["a", "b"]), ["a", "b"]);
    }

    #[test]
    fn keeps_the_last_ones_of_each_repository() {
        let target = |repository: &str, branch: &str| RecentTarget {
            repository: repository.into(),
            source: "main".into(),
            remote: "origin".into(),
            branch: branch.into(),
        };
        let mut entries = vec![target("other", "x")];
        (0..12).for_each(|number| add(&mut entries, target("here", &number.to_string())));
        add(&mut entries, target("here", "5"));
        let of = |repository: &str| {
            entries.iter().filter(|entry| entry.repository == repository).map(|entry| entry.branch.as_str()).collect::<Vec<_>>().join(" ")
        };
        assert_eq!((of("here").as_str(), of("other").as_str()), ("5 11 10 9 8 7 6 4 3 2", "x"));
    }
}
