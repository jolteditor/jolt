//! What Jolt asks about commits, whatever shows them: `proto/git_commits.proto`.

use jolt_git::CommitHash;

use crate::WorkerPath;

/// Commits with their whole messages, in the same order. Those that git doesn't have are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommits {
    pub folder: WorkerPath,
    pub hashes: Vec<CommitHash>,
}

/// For each commit the branches that it is in, as far as the log is read, in the order of the labels: `HEAD`, local and
/// remote ones. None if nobody watches the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitContainingBranches {
    pub folder: WorkerPath,
    pub hashes: Vec<CommitHash>,
}

/// Whether the branch that is checked out has these commits one after the other, so that they can be changed together. Otherwise
/// what the problem is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitLinearHistory {
    pub folder: WorkerPath,
    pub hashes: Vec<CommitHash>,
}
