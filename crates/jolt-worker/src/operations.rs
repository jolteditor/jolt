// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/update/GitUpdateProcess.java
// - plugins/git4idea/backend/src/update/GitUpdater.java
// - plugins/git4idea/backend/src/update/GitMergeUpdater.java
// - plugins/git4idea/backend/src/update/GitRebaseUpdater.java
// - plugins/git4idea/backend/src/update/GitUpdatedRanges.kt
// - plugins/git4idea/backend/src/util/GitPreservingProcess.kt
// - plugins/git4idea/backend/src/stash/GitChangesSaver.java
// - plugins/git4idea/backend/src/rebase/GitRebaseProcess.java
// - plugins/git4idea/backend/src/rebase/GitRebaseSpec.java (newSaver)
// - plugins/git4idea/backend/src/branch/GitRebaseParams.kt (asCommandLineArguments)

//! What takes git several steps. Each is done here from its first step to its last, whether or not somebody still waits for the
//! answer, so that a lost connection never leaves one half done.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use jolt_git::{
    DeleteFailure, Error, LogQuery, Progress, PushOptions, PushRefType, RefKind, Repository, RepositoryState, ResetMode, Result, Rewritten,
    UpdateFailure,
};
use jolt_protocol::{
    CherryPickGitCommits, CommitToGit, DefineGitRemote, DeleteGitRemoteBranch, GitAppliedCommits, GitBranchUpdate, GitCommitsToRebase,
    GitCommitted, GitLocalChanges, GitMerge, GitMergeOption, GitMerged, GitOperation, GitOperationDone, GitPushed, GitRange, GitRebase,
    GitRebaseOption, GitRebaseOutcome, GitRebaseStart, GitRebaseStep, GitReceivedCommits, GitRemoteBranch, GitStashedChanges, GitUpdate,
    GitUpdateMethod, GitUpdateOutcome, MergeInGit, ReadGitReceivedCommits, RebaseGit, RenameGitBranch, RevertGitCommits, RunGitOperation,
    UpdateFromGit, UpdateGitBranch,
};

use crate::git;

type Attempt = std::result::Result<(), UpdateFailure>;

pub(crate) fn commit(repository: &Repository, request: &CommitToGit) -> Result<Option<String>> {
    match &request.content {
        GitCommitted::Index { add } => {
            repository.add(add)?;
            repository.commit_staged(&request.message, request.amend)?;
        }
        GitCommitted::Files { unversioned, content } => {
            repository.add(unversioned)?;
            repository.commit(&request.message, content, request.amend)?;
        }
    }
    Ok(repository.head())
}

/// `GitPreservingProcess.execute`: `attempt` with the local changes stashed, which come back after it unless it failed in
/// a way that has `keep` hold them back.
fn preserving(
    repository: &Repository,
    message: &str,
    with_index: bool,
    keep: fn(&UpdateFailure) -> bool,
    attempt: impl FnOnce() -> Attempt,
) -> GitOperationDone {
    let has_stashed = match repository.stash_save(message) {
        Ok(has_stashed) => has_stashed,
        Err(error) => {
            let stashed = GitStashedChanges::NotStashed(error.presentable());
            return GitOperationDone { failure: Err(UpdateFailure::Error(error.0)), stashed };
        }
    };
    let failure = attempt();
    let stashed = match &failure {
        _ if !has_stashed => GitStashedChanges::None,
        Err(failure) if keep(failure) => GitStashedChanges::Kept,
        _ => restore(repository, with_index),
    };
    GitOperationDone { failure, stashed }
}

/// `GitStashChangesSaver.load`.
fn restore(repository: &Repository, with_index: bool) -> GitStashedChanges {
    repository.unstash(None, true, with_index).map_or_else(GitStashedChanges::NotRestored, |()| GitStashedChanges::Restored)
}

pub(crate) fn run(request: &RunGitOperation) -> GitOperationDone {
    let repository = match git::changeable(&request.folder) {
        Ok(repository) => repository,
        Err(error) => return GitOperationDone::failed(error),
    };
    let attempt = |force: bool| match &request.operation {
        GitOperation::CheckOut { target, is_shared: false } => repository.checkout(target, force),
        GitOperation::CheckOut { target, is_shared: true } => repository.checkout_shared(target, force),
        GitOperation::Merge(branch) => repository.merge_branch(branch, &[]),
        GitOperation::Reset { mode, commit } => repository.reset_head(if force { ResetMode::Hard } else { *mode }, commit),
    };
    match &request.local_changes {
        GitLocalChanges::Keep => GitOperationDone { failure: attempt(false), stashed: GitStashedChanges::None },
        GitLocalChanges::Overwrite => GitOperationDone { failure: attempt(true), stashed: GitStashedChanges::None },
        GitLocalChanges::Stash { message, with_index } => {
            preserving(&repository, message, *with_index, |failure| *failure == UpdateFailure::Conflicts, || attempt(false))
        }
    }
}

/// `GitUpdateProcess.update` for one repository.
pub(crate) fn update(request: &UpdateFromGit) -> GitUpdate {
    let repository = match git::changeable(&request.folder) {
        Ok(repository) => repository,
        Err(error) => return GitUpdate::failed(error),
    };
    // `isUpdateNotReady`: a rebase in progress, or files with conflicts.
    if repository.state() == RepositoryState::Rebasing {
        return GitUpdate::ended(GitUpdateOutcome::Rebasing);
    }
    if repository.has_conflicts() {
        return GitUpdate::ended(GitUpdateOutcome::HasConflicts);
    }
    // `checkTrackedBranchesConfiguration`: the current branch and its upstream, which must exist.
    let Some(branch) = repository.current_branch() else { return GitUpdate::ended(GitUpdateOutcome::NoCurrentBranch) };
    let refs = repository.refs().unwrap_or_default();
    let tracked = || {
        let current = refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == branch)?;
        current.upstream.clone().map(|(remote, branch)| GitRemoteBranch { remote, branch })
    };
    let upstream = request
        .upstream
        .clone()
        .or_else(tracked)
        .filter(|upstream| refs.iter().any(|r| r.kind == RefKind::RemoteBranch && r.name == upstream.branch));
    let Some(GitRemoteBranch { remote, branch: upstream }) = upstream else {
        return GitUpdate::ended(GitUpdateOutcome::NoTrackedBranch(branch));
    };
    // `fetchAndNotify`: the upstream's remote only.
    if let Some(error) = repository.fetch(&remote, request.tags).error {
        return GitUpdate::ended(GitUpdateOutcome::NotFetched(error));
    }
    let upstream_ref = format!("refs/remotes/{upstream}");
    let branch_ref = format!("refs/heads/{branch}");
    // `GitUpdater.isUpdateNeeded`: the upstream has commits the branch lacks; a reset drops the local ones too, so it runs unless the
    // branch is at the upstream already.
    let is_needed = match request.method {
        // The upstream as the fetch left it (`updateImpl` reads it again).
        GitUpdateMethod::Reset => {
            let fetched = repository.refs().unwrap_or_default();
            let upstream = fetched.iter().find(|r| r.kind == RefKind::RemoteBranch && r.name == upstream);
            repository.head() != upstream.map(|r| r.target.clone())
        }
        GitUpdateMethod::Merge | GitUpdateMethod::Rebase => repository.has_commits_beyond("HEAD", &upstream_ref),
    };
    if !is_needed {
        return GitUpdate::ended(GitUpdateOutcome::NotNeeded);
    }
    let start = repository.merge_base(&branch_ref, &upstream_ref);
    // The updaters name the upstream as git shows it (`GitRemoteBranch.getName`), which the merge commit's message takes.
    let GitOperationDone { failure, stashed } = match request.method {
        // `GitResetUpdater`: the branch checked out again at the upstream, nothing saved.
        GitUpdateMethod::Reset => {
            let failure = repository.reset_branch_to(&branch, &upstream).map_err(|error| UpdateFailure::Error(error.0));
            GitOperationDone { failure, stashed: GitStashedChanges::None }
        }
        GitUpdateMethod::Merge => merge_update(&repository, &upstream, &request.saved_as),
        GitUpdateMethod::Rebase => rebase_update(&repository, &upstream, &request.saved_as),
    };
    // `GitUpdatedRanges`: the merge base again, once updated.
    let end = repository.merge_base(&branch_ref, &upstream_ref);
    let range = start.zip(end).map(|(start, end)| GitRange { start, end });
    GitUpdate { outcome: failure.map_or_else(GitUpdateOutcome::Failed, |()| GitUpdateOutcome::Updated), stashed, range }
}

/// `GitMergeUpdater`, which saves the local changes that it would touch.
fn merge_update(repository: &Repository, upstream: &str, saved_as: &str) -> GitOperationDone {
    let merge = || repository.merge_update(upstream);
    if repository.merge_needs_save(&format!("HEAD..{upstream}")) {
        return preserving(repository, saved_as, false, |_| true, merge);
    }
    GitOperationDone { failure: merge(), stashed: GitStashedChanges::None }
}

/// `GitRebaseUpdater`, which saves any local change.
fn rebase_update(repository: &Repository, upstream: &str, saved_as: &str) -> GitOperationDone {
    let rebase = || repository.rebase_update(upstream);
    if !repository.has_tracked_changes() {
        return GitOperationDone { failure: rebase(), stashed: GitStashedChanges::None };
    }
    // `tryFastForwardMergeForRebaseUpdaters`: it fast-forwards if it can, which leaves the changes as they are.
    if repository.merge_fast_forward(upstream) {
        return GitOperationDone { failure: Ok(()), stashed: GitStashedChanges::None };
    }
    // The changes come back after a success, else stay saved.
    preserving(repository, saved_as, false, |_| true, rebase)
}

/// Where the current branch and `other` parted, before and after `merge`.
fn with_range(repository: &Repository, other: &str, merge: impl FnOnce() -> Attempt) -> GitMerge {
    let start = repository.merge_base("HEAD", other);
    let failure = merge();
    let end = repository.merge_base("HEAD", other);
    GitMerge { failure, range: start.zip(end).map(|(start, end)| GitRange { start, end }) }
}

pub(crate) fn merge(request: &MergeInGit) -> GitMerge {
    let repository = match git::changeable(&request.folder) {
        Ok(repository) => repository,
        Err(error) => return GitMerge::failed(error),
    };
    let options: Vec<String> = request.options.iter().flat_map(merge_arguments).collect();
    match &request.merged {
        GitMerged::Pull(GitRemoteBranch { remote, branch }) => {
            let short = branch.strip_prefix(&format!("{remote}/")).unwrap_or(branch);
            let options: Vec<&str> = options.iter().map(String::as_str).collect();
            with_range(&repository, &format!("refs/remotes/{branch}"), || repository.pull(remote, short, &options))
        }
        GitMerged::Revision(revision) => {
            let refs = repository.refs().unwrap_or_default();
            let full = match refs.iter().find(|r| r.name == *revision) {
                Some(r) if r.kind == RefKind::RemoteBranch => format!("refs/remotes/{revision}"),
                Some(_) => format!("refs/heads/{revision}"),
                None => revision.clone(),
            };
            with_range(&repository, &full, || repository.merge_branch(revision, &options))
        }
    }
}

fn merge_arguments(option: &GitMergeOption) -> Vec<String> {
    let flag = match option {
        GitMergeOption::NoFastForward => "--no-ff",
        GitMergeOption::FastForwardOnly => "--ff-only",
        GitMergeOption::Squash => "--squash",
        GitMergeOption::NoCommit => "--no-commit",
        GitMergeOption::NoVerify => "--no-verify",
        GitMergeOption::AllowUnrelatedHistories => "--allow-unrelated-histories",
        GitMergeOption::Message(text) => return vec!["-m".to_owned(), text.clone()],
    };
    vec![flag.to_owned()]
}

/// The repositories whose local changes are in the stash until their rebase is done (`GitRebaseSpec`'s saver).
#[derive(Default)]
pub(crate) struct StashedForRebase(Mutex<HashSet<PathBuf>>);

impl StashedForRebase {
    fn of(&self, repository: &Repository) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).contains(repository.root())
    }

    fn set(&self, repository: &Repository, has_stashed: bool) {
        let mut stashed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if has_stashed {
            stashed.insert(repository.root().to_owned());
        } else {
            stashed.remove(repository.root());
        }
    }
}

/// `GitRebaseProcess.rebase` for one repository: the local changes stashed, the rebase started or gone on with, and the changes back
/// once it is done.
pub(crate) fn rebase(request: &RebaseGit, stashed: &StashedForRebase) -> GitRebase {
    let repository = match git::changeable(&request.folder) {
        Ok(repository) => repository,
        Err(error) => return GitRebase::failed(error),
    };
    let old_head = repository.head();
    // One that ended without Jolt may have left its changes in the stash.
    let is_start = matches!(request.step, GitRebaseStep::Start(_) | GitRebaseStep::Edit { .. });
    let mut has_stashed = !is_start && stashed.of(&repository);
    let outcome = rebase_step(&repository, &request.step, &mut has_stashed);
    let is_done = matches!(outcome, GitRebaseOutcome::Done | GitRebaseOutcome::ChangesNotRestored);
    stashed.set(&repository, has_stashed && !is_done);
    let base = if let GitRebaseStep::Edit { base, .. } = &request.step { base.as_deref() } else { None };
    let rewritten = || {
        let first_new = repository.commits_after(base).ok().and_then(|commits| commits.into_iter().next());
        let (commits, branches) = Default::default();
        Some(Rewritten { old_head: old_head?, new_head: repository.head()?, first_new, commits, branches })
    };
    GitRebase {
        rewritten: if outcome == GitRebaseOutcome::Done { rewritten() } else { None },
        outcome,
        has_stashed: has_stashed && !is_done,
        is_under_way: repository.state() == RepositoryState::Rebasing,
        branch: repository.current_branch(),
    }
}

fn rebase_step(repository: &Repository, step: &GitRebaseStep, has_stashed: &mut bool) -> GitRebaseOutcome {
    if matches!(step, GitRebaseStep::Start(_) | GitRebaseStep::Edit { .. }) && repository.has_tracked_changes() {
        match repository.stash_save("Uncommitted changes before rebase") {
            Ok(stashed) => *has_stashed = stashed,
            Err(error) => return GitRebaseOutcome::Failed(error.to_string()),
        }
    }
    let result = match step {
        GitRebaseStep::Start(start) => repository.rebase_with(&rebase_arguments(start)),
        GitRebaseStep::Edit { base, entries } => repository.rebase_by(base.as_deref(), entries),
        GitRebaseStep::Continue => repository.rebase_continue(),
        GitRebaseStep::Skip => repository.rebase_skip(),
    };
    match result {
        // `GitRebaseProblemDetector.hasStoppedForEditing`: git is done without the rebase being so.
        Ok(()) if repository.state() == RepositoryState::Rebasing => GitRebaseOutcome::StoppedToEdit,
        Ok(()) if *has_stashed && repository.stash_pop().is_err() => GitRebaseOutcome::ChangesNotRestored,
        Ok(()) => GitRebaseOutcome::Done,
        Err(UpdateFailure::Conflicts | UpdateFailure::Unmerged) => GitRebaseOutcome::Conflicts,
        Err(UpdateFailure::Error(error) | UpdateFailure::InUse { message: error, .. }) => GitRebaseOutcome::Failed(error),
        Err(UpdateFailure::LocalChangesOverwritten(_)) => {
            GitRebaseOutcome::Failed("Your local changes would be overwritten by the rebase.".into())
        }
        Err(UpdateFailure::UntrackedOverwritten(_)) => {
            GitRebaseOutcome::Failed("Untracked working tree files would be overwritten by the rebase.".into())
        }
    }
}

/// `GitRebaseParams.asCommandLineArguments`.
fn rebase_arguments(start: &GitRebaseStart) -> Vec<String> {
    let flag = |option: &GitRebaseOption| match option {
        GitRebaseOption::RebaseMerges => "--rebase-merges",
        GitRebaseOption::KeepEmpty => "--keep-empty",
        GitRebaseOption::UpdateRefs => "--update-refs",
        GitRebaseOption::Autosquash => "--autosquash",
        GitRebaseOption::NoAutosquash => "--no-autosquash",
    };
    let mut arguments: Vec<String> = start.options.iter().map(|option| flag(option).to_owned()).collect();
    if let Some(onto) = &start.onto {
        arguments.extend(["--onto".to_owned(), onto.clone()]);
    }
    arguments.push(start.upstream.clone().unwrap_or_else(|| "--root".to_owned()));
    arguments.extend(start.branch.clone());
    arguments
}

/// `GitAbortRebaseProcess` for a rebase: the changes that it had stashed come back.
pub(crate) fn abort(repository: &Repository, state: RepositoryState, stashed: &StashedForRebase) -> Result<GitStashedChanges> {
    let command = match state {
        RepositoryState::Merging => "merge",
        RepositoryState::Grafting => "cherry-pick",
        RepositoryState::Reverting => "revert",
        RepositoryState::Rebasing => "rebase",
        RepositoryState::Normal | RepositoryState::Detached => return Err(Error("There is nothing to abort".to_owned())),
    };
    if repository.state() != state {
        return Err(Error(format!("There is no {command} to abort")));
    }
    repository.abort(command)?;
    if state != RepositoryState::Rebasing || !stashed.of(repository) {
        return Ok(GitStashedChanges::None);
    }
    stashed.set(repository, false);
    Ok(repository.stash_pop().map_or_else(GitStashedChanges::NotRestored, |()| GitStashedChanges::Restored))
}

/// One after another until one fails.
fn apply(folder: &jolt_protocol::WorkerPath, commits: &[String], apply: impl Fn(&Repository, &str) -> Attempt) -> GitAppliedCommits {
    let repository = match git::changeable(folder) {
        Ok(repository) => repository,
        Err(error) => return GitAppliedCommits::failed(error),
    };
    for (applied, commit) in commits.iter().enumerate() {
        if let Err(failure) = apply(&repository, commit) {
            return GitAppliedCommits { applied, failure: Err(failure) };
        }
    }
    GitAppliedCommits { applied: commits.len(), failure: Ok(()) }
}

pub(crate) fn cherry_pick(request: &CherryPickGitCommits) -> GitAppliedCommits {
    apply(&request.folder, &request.commits, |repository, commit| {
        repository.cherry_pick(commit, request.mark_published && repository.is_published(commit))
    })
}

pub(crate) fn revert(request: &RevertGitCommits) -> GitAppliedCommits {
    apply(&request.folder, &request.commits, Repository::revert_commit)
}

pub(crate) fn commits_to_rebase(repository: &Repository, base: Option<&str>) -> Result<GitCommitsToRebase> {
    Ok(GitCommitsToRebase {
        commits: repository.commits_to_rebase(base)?,
        arranges_fixups: repository.arranges_fixups(),
        branches: repository.branches_along()?,
    })
}

/// Tries it without force first (`GitDeleteBranchOperation`).
pub(crate) fn delete_branch(repository: &Repository, name: &str) -> Result<bool> {
    let not_merged = || Error(format!("The branch {name} is not fully merged"));
    match repository.delete_branch(name, false) {
        Ok(()) => Ok(false),
        Err(DeleteFailure::NotFullyMerged) => match repository.delete_branch(name, true) {
            Ok(()) => Ok(true),
            Err(DeleteFailure::Error(error)) => Err(Error(error)),
            Err(DeleteFailure::NotFullyMerged) => Err(not_merged()),
        },
        Err(DeleteFailure::Error(error)) => Err(Error(error)),
    }
}

pub(crate) fn delete_remote_branch(repository: &Repository, request: &DeleteGitRemoteBranch) -> Result<Vec<String>> {
    repository.delete_remote_branch(&request.remote, &request.branch)?;
    Ok(request.tracking.iter().filter(|local| delete_branch(repository, local).is_ok()).cloned().collect())
}

pub(crate) fn rename_branch(repository: &Repository, request: &RenameGitBranch) -> Result<()> {
    let RenameGitBranch { old, new, unset_upstream, .. } = request;
    repository.rename_branch(old, new)?;
    if *unset_upstream {
        repository.unset_upstream(new).map_err(|error| Error(format!("Could not unset upstream of branch {new}: {error}")))?;
    }
    Ok(())
}

pub(crate) fn update_branch(repository: &Repository, request: &UpdateGitBranch) -> Result<GitBranchUpdate> {
    let UpdateGitBranch { branch, remote, remote_branch, .. } = request;
    let mut updated = 0;
    for folder in repository.other_worktrees_with(branch) {
        if let Err(error) = repository.update_worktree(&folder, remote, remote_branch, jolt_git::is_trusted(&folder)) {
            log::warn!("cannot update {branch} in {}: {error}", folder.display());
            return Ok(GitBranchUpdate::NotUpdatedAt(folder));
        }
        updated += 1;
    }
    if updated > 0 {
        return Ok(GitBranchUpdate::Elsewhere(updated));
    }
    repository.fetch_refspec(remote, &format!("{remote_branch}:{branch}")).map(|()| GitBranchUpdate::Fetched)
}

pub(crate) fn delete_tag(repository: &Repository, name: &str) -> Result<Option<String>> {
    let Some(target) = repository.tag_target(name) else { return Ok(None) };
    repository.delete_tag(name).map(|()| Some(target))
}

pub(crate) fn define_remote(repository: &Repository, request: &DefineGitRemote) -> Result<()> {
    let DefineGitRemote { old_name, name, url, .. } = request;
    let Some(old_name) = old_name else { return repository.add_remote(name, url) };
    let remotes = repository.remotes_with_urls()?;
    let has_url = remotes.iter().any(|(remote, urls)| remote == old_name && urls.first() == Some(url));
    if name != old_name {
        repository.rename_remote(old_name, name)?;
    }
    if !has_url {
        repository.set_remote_url(name, url)?;
    }
    Ok(())
}

pub(crate) fn push(repository: &Repository, options: &PushOptions, progress: &Progress) -> Option<GitPushed> {
    let output = repository.push(options, progress)?;
    // `collectNumberOfPushedCommits`: only for a plain success, from its range.
    let source = options.spec.split_once(':').map_or(&*options.spec, |(source, _)| source);
    let result = output.results.iter().find(|result| result.from == source).or_else(|| output.results.first());
    let range = result.filter(|result| result.kind == PushRefType::Success).and_then(|result| result.range.as_deref());
    Some(GitPushed { commits: range.and_then(|range| repository.count_commits(range)), output })
}

/// `GitUpdateInfoAsLog.calculateDataFromGit`.
pub(crate) fn received(repository: &Repository, request: &ReadGitReceivedCommits) -> Option<GitReceivedCommits> {
    let range = format!("{}..{}", request.start, request.end);
    let commits = repository.count_commits(&range).filter(|commits| *commits > 0)?;
    let matching = || {
        let paths = request.paths.iter().map(|path| jolt_vcs_log::filters::plain_path(path).to_owned()).collect();
        let query = LogQuery { starts: vec![range], paths, ..Default::default() };
        Some(repository.find_commits(&query, &Progress::default()).ok()??.len())
    };
    let matching = if request.paths.is_empty() { None } else { matching() };
    Some(GitReceivedCommits { commits, files: repository.updated_files(&request.start), matching })
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_git::FetchTagsMode;
    use jolt_protocol::{AbortGitOperation, Client, GitRebaseStart, WorkerPath};

    use super::*;
    use crate::tests::{on_worker, with_worker};

    fn git(folder: &Path, args: &[&str]) -> String {
        let settings = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
        let output = Command::new("git").current_dir(folder).args(settings).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn write(folder: &Path, file: &str, text: &str) {
        std::fs::write(folder.join(file), text).unwrap();
    }

    fn commit_file(folder: &Path, file: &str, text: &str) {
        write(folder, file, text);
        git(folder, &["add", "-A"]);
        git(folder, &["commit", "-q", "-m", text]);
    }

    fn read(folder: &Path, file: &str) -> String {
        std::fs::read_to_string(folder.join(file)).unwrap().replace("\r\n", "\n")
    }

    /// Two branches that changed the same file, with `topic` checked out and a local change in the other file.
    fn diverged(root: &Path) -> WorkerPath {
        for (name, value) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
            git(root, &["config", name, value]);
        }
        git(root, &["checkout", "-q", "-b", "topic"]);
        commit_file(root, "edited", "topic");
        git(root, &["checkout", "-q", "main"]);
        commit_file(root, "edited", "main");
        git(root, &["checkout", "-q", "topic"]);
        write(root, "typed", "local");
        on_worker(root)
    }

    fn step(client: &Client, folder: &WorkerPath, step: GitRebaseStep) -> GitRebase {
        block_on(client.ask(RebaseGit { folder: folder.clone(), step })).unwrap()
    }

    fn onto_main() -> GitRebaseStep {
        GitRebaseStep::Start(GitRebaseStart { upstream: Some("main".into()), onto: None, branch: None, options: Vec::new() })
    }

    #[test]
    fn a_rebase_keeps_local_changes_until_it_ends() {
        with_worker(|client, root| {
            let folder = diverged(root);
            let stopped = step(client, &folder, onto_main());
            assert_eq!((&stopped.outcome, stopped.has_stashed, stopped.is_under_way), (&GitRebaseOutcome::Conflicts, true, true));
            assert_eq!(read(root, "typed"), "text");
            // Still in conflict.
            assert_eq!(step(client, &folder, GitRebaseStep::Continue).outcome, GitRebaseOutcome::Conflicts);
            write(root, "edited", "both");
            git(root, &["add", "edited"]);
            let done = step(client, &folder, GitRebaseStep::Continue);
            assert_eq!((&done.outcome, done.is_under_way, done.branch.as_deref()), (&GitRebaseOutcome::Done, false, Some("topic")));
            assert_eq!((read(root, "edited"), read(root, "typed")), ("both".into(), "local".into()));
            assert_eq!(git(root, &["rev-parse", "HEAD~1"]), git(root, &["rev-parse", "main"]));
            assert_eq!(git(root, &["stash", "list"]), "");
        });
    }

    #[test]
    fn an_aborted_rebase_leaves_all_as_it_was() {
        with_worker(|client, root| {
            let folder = diverged(root);
            let before = git(root, &["rev-parse", "HEAD"]);
            assert_eq!(step(client, &folder, onto_main()).outcome, GitRebaseOutcome::Conflicts);
            let abort = |state| block_on(client.ask(AbortGitOperation { folder: folder.clone(), state })).unwrap();
            assert_eq!(abort(RepositoryState::Rebasing), Ok(GitStashedChanges::Restored));
            assert_eq!(git(root, &["symbolic-ref", "--short", "HEAD"]), "topic");
            assert_eq!(git(root, &["rev-parse", "HEAD"]), before);
            assert_eq!((read(root, "typed"), git(root, &["stash", "list"])), ("local".into(), String::new()));
        });
    }

    #[test]
    fn an_update_brings_commits_and_keeps_local_changes() {
        with_worker(|client, root| {
            let origin = tempfile::tempdir().unwrap();
            let origin = dunce::canonicalize(origin.path()).unwrap();
            git(&origin, &["clone", "-q", "--bare", &root.to_string_lossy(), "."]);
            git(root, &["remote", "add", "origin", &origin.to_string_lossy()]);
            git(root, &["fetch", "-q", "origin"]);
            git(root, &["branch", "-q", "-u", "origin/main"]);
            let start = git(root, &["rev-parse", "HEAD"]);
            commit_file(root, "edited", "remote");
            git(root, &["push", "-q", "origin", "main"]);
            let end = git(root, &["rev-parse", "HEAD"]);
            git(root, &["reset", "-q", "--hard", &start]);
            write(root, "typed", "local");
            for method in [GitUpdateMethod::Merge, GitUpdateMethod::Rebase] {
                git(root, &["update-ref", "refs/remotes/origin/main", &start]);
                git(root, &["reset", "-q", "--soft", &start]);
                git(root, &["checkout", "-q", "HEAD", "--", "edited"]);
                let (folder, saved_as) = (on_worker(root), "saved".to_owned());
                let update = UpdateFromGit { folder, method, tags: FetchTagsMode::Default, upstream: None, saved_as };
                let updated = block_on(client.ask(update)).unwrap();
                assert_eq!(updated.outcome, GitUpdateOutcome::Updated, "{method:?}");
                assert_eq!(updated.range, Some(GitRange { start: start.clone(), end: end.clone() }));
                assert_eq!((read(root, "edited"), read(root, "typed")), ("remote".into(), "local".into()));
                assert_eq!(git(root, &["stash", "list"]), "");
            }
        });
    }

    #[test]
    fn stops_at_the_commit_that_does_not_fit() {
        with_worker(|client, root| {
            let folder = diverged(root);
            git(root, &["checkout", "-q", "--", "typed"]);
            commit_file(root, "new", "new");
            git(root, &["checkout", "-q", "main"]);
            let commits = ["topic", "topic~1"].map(|name| git(root, &["rev-parse", name])).to_vec();
            let picked = block_on(client.ask(CherryPickGitCommits { folder: folder.clone(), commits, mark_published: false })).unwrap();
            assert_eq!((picked.applied, picked.failure), (1, Err(UpdateFailure::Conflicts)));
            assert_eq!(read(root, "new"), "new");
            // What is asked for has to be what is going on.
            let abort = |state| block_on(client.ask(AbortGitOperation { folder: folder.clone(), state })).unwrap();
            assert!(abort(RepositoryState::Merging).is_err());
            assert!(abort(RepositoryState::Grafting).is_ok());
            assert_eq!(read(root, "edited"), "main");
        });
    }
}
