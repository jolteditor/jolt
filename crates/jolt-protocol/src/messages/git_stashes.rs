//! What Jolt asks about stashes: `proto/git_stashes.proto`.

use crate::WorkerPath;

/// Stashes the local changes; without a message git makes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashGitChanges {
    pub folder: WorkerPath,
    pub keep_index: bool,
    pub include_untracked: bool,
    pub message: String,
}

/// Brings the changes of a stash back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnstashGitChanges {
    pub folder: WorkerPath,
    pub stash: String,
    pub pop: bool,
    pub reinstate_index: bool,
}

/// Checks out a new branch with the changes of a stash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchFromGitStash {
    pub folder: WorkerPath,
    pub branch: String,
    pub stash: String,
}

/// Deletes a stash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropGitStash {
    pub folder: WorkerPath,
    pub stash: String,
}

/// Deletes every stash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClearGitStashes {
    pub folder: WorkerPath,
}
