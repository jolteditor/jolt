//! What Jolt asks about what can run into local changes or conflicts: checking out, updating, merging and rebasing: `proto/git_operations.proto`.

use jolt_git::{Checkout, Error, FetchTagsMode, RebaseEntry, RepositoryState, ResetMode, Rewritten, StashPopFailure, UpdateFailure};

use crate::WorkerPath;

/// Does something that can run into local changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunGitOperation {
    pub folder: WorkerPath,
    pub operation: GitOperation,
    pub local_changes: GitLocalChanges,
}

/// Fetches and updates the current branch from its upstream, or from another branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateFromGit {
    pub folder: WorkerPath,
    pub method: GitUpdateMethod,
    pub tags: FetchTagsMode,
    pub upstream: Option<GitRemoteBranch>,
    pub saved_as: String,
}

/// Merges something into the current branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeInGit {
    pub folder: WorkerPath,
    pub merged: GitMerged,
    pub options: Vec<GitMergeOption>,
}

/// Starts a rebase or goes on with one. Local changes are stashed before it and come back once it is done, however many steps that takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseGit {
    pub folder: WorkerPath,
    pub step: GitRebaseStep,
}

/// Aborts the merge, rebase, cherry-pick or revert that is under way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AbortGitOperation {
    pub folder: WorkerPath,
    pub state: RepositoryState,
}

/// Applies commits one after another until one fails, and names them in the messages of the new ones if they were pushed and that is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CherryPickGitCommits {
    pub folder: WorkerPath,
    pub commits: Vec<String>,
    pub mark_published: bool,
}

/// Reverts commits one after another until one fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevertGitCommits {
    pub folder: WorkerPath,
    pub commits: Vec<String>,
}

/// What can run into local changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOperation {
    CheckOut {
        target: Checkout,
        /// Whether it may have a branch that another worktree has checked out.
        is_shared: bool,
    },
    /// This branch into the current one.
    Merge(String),
    Reset {
        mode: ResetMode,
        commit: String,
    },
}

/// What happens with local changes that are in the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitLocalChanges {
    /// The operation fails.
    Keep,
    Overwrite,
    /// They are stashed with this message and come back after the operation, staged as before `with_index`.
    Stash {
        message: String,
        with_index: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitOperationDone {
    pub failure: Result<(), UpdateFailure>,
    pub stashed: GitStashedChanges,
}

/// What became of local changes that had to be stashed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitStashedChanges {
    /// There were none, or they weren't in the way.
    None,
    Restored,
    NotRestored(StashPopFailure),
    /// They stay in the stash because the operation didn't come to its end.
    Kept,
    /// They couldn't be stashed, so nothing was done.
    NotStashed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitUpdateMethod {
    Merge,
    Rebase,
    Reset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRemoteBranch {
    pub remote: String,
    /// With the remote's name before it.
    pub branch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitUpdate {
    pub outcome: GitUpdateOutcome,
    pub stashed: GitStashedChanges,
    pub range: Option<GitRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitUpdateOutcome {
    NotNeeded,
    Updated,
    /// A rebase is under way.
    Rebasing,
    /// There are conflicts of an earlier operation.
    HasConflicts,
    NoCurrentBranch,
    /// The current branch, which tracks none.
    NoTrackedBranch(String),
    NotFetched(String),
    Failed(UpdateFailure),
}

/// Where the current branch and the other one parted, before and after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRange {
    pub start: String,
    pub end: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitMerged {
    /// A local or remote branch, a tag or a commit.
    Revision(String),
    /// It is fetched first.
    Pull(GitRemoteBranch),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitMergeOption {
    NoFastForward,
    FastForwardOnly,
    Squash,
    NoCommit,
    NoVerify,
    AllowUnrelatedHistories,
    Message(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitMerge {
    pub failure: Result<(), UpdateFailure>,
    pub range: Option<GitRange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRebaseStep {
    Start(GitRebaseStart),
    /// Makes the commits after `base` anew, or all without one.
    Edit {
        base: Option<String>,
        entries: Vec<RebaseEntry>,
    },
    Continue,
    Skip,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRebaseStart {
    /// None rebases all commits.
    pub upstream: Option<String>,
    /// Where the commits go if not onto the upstream.
    pub onto: Option<String>,
    /// What is checked out first.
    pub branch: Option<String>,
    pub options: Vec<GitRebaseOption>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitRebaseOption {
    RebaseMerges,
    KeepEmpty,
    UpdateRefs,
    Autosquash,
    NoAutosquash,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRebase {
    pub outcome: GitRebaseOutcome,
    /// Whether local changes are still in the stash.
    pub has_stashed: bool,
    pub is_under_way: bool,
    /// The current branch.
    pub branch: Option<String>,
    /// What it made of the commits, once it is done.
    pub rewritten: Option<Rewritten>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitRebaseOutcome {
    Done,
    /// At a commit that is to be edited.
    StoppedToEdit,
    Conflicts,
    Failed(String),
    /// It is done, but the local changes are still in the stash.
    ChangesNotRestored,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitAppliedCommits {
    /// How many of them.
    pub applied: usize,
    /// Why the next one wasn't.
    pub failure: Result<(), UpdateFailure>,
}

// Without an answer it is as if git had failed.

impl GitOperationDone {
    pub fn failed(error: Error) -> Self {
        Self { failure: Err(UpdateFailure::Error(error.0)), stashed: GitStashedChanges::None }
    }
}

impl GitUpdate {
    pub fn failed(error: Error) -> Self {
        Self::ended(GitUpdateOutcome::Failed(UpdateFailure::Error(error.0)))
    }

    pub fn ended(outcome: GitUpdateOutcome) -> Self {
        Self { outcome, stashed: GitStashedChanges::None, range: None }
    }
}

impl GitMerge {
    pub fn failed(error: Error) -> Self {
        Self { failure: Err(UpdateFailure::Error(error.0)), range: None }
    }
}

impl GitRebase {
    pub fn failed(error: Error) -> Self {
        let outcome = GitRebaseOutcome::Failed(error.0);
        Self { outcome, has_stashed: false, is_under_way: false, branch: None, rewritten: None }
    }
}

impl GitAppliedCommits {
    pub fn failed(error: Error) -> Self {
        Self { applied: 0, failure: Err(UpdateFailure::Error(error.0)) }
    }
}
