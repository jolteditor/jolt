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

/// What a commit changed as against its first parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitChanges {
    pub folder: WorkerPath,
    pub hash: String,
}

/// What a commit changed as against each of its parents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitChangesToParents {
    pub folder: WorkerPath,
    pub hash: String,
    pub parents: Vec<String>,
}

/// The files that differ between two revisions, or between one and the files on the disk; only those at or under the paths, if there are any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareGitRevisions {
    pub folder: WorkerPath,
    pub from: String,
    pub to: Option<String>,
    pub paths: Vec<String>,
}

/// The commit that a revision stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommit {
    pub folder: WorkerPath,
    pub revision: String,
}

/// Who committed something and when, and the whole message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitDetails {
    pub folder: WorkerPath,
    pub hash: String,
}

/// The commits of one revision that another one lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitsBetween {
    pub folder: WorkerPath,
    pub from: String,
    pub to: String,
}

/// The commits that a push from a branch would send to a remote's branch, or as a new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitOutgoingCommits {
    pub folder: WorkerPath,
    pub source: String,
    pub target: String,
    pub remote: String,
    pub new_branch: bool,
}

/// The full hashes of the commits that are there, by what stands for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitCommits {
    pub folder: WorkerPath,
    pub hashes: Vec<String>,
}

/// The messages of commits by their hashes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitMessages {
    pub folder: WorkerPath,
    pub commits: Vec<String>,
}

/// The first lines of commits' messages, in the same order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitSubjects {
    pub folder: WorkerPath,
    pub commits: Vec<String>,
}

/// The message of the commit that is checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitLastMessage {
    pub folder: WorkerPath,
}

/// Whether commits are signed, by their hashes. Those without a signature are left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitSignatures {
    pub folder: WorkerPath,
    pub hashes: Vec<String>,
}

/// The commit that a revision names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolveGitRevision {
    pub folder: WorkerPath,
    pub revision: String,
}

/// How many commits a range has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CountGitCommits {
    pub folder: WorkerPath,
    pub range: String,
}

/// How many commits each of two revisions has that the other lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CountGitDivergence {
    pub folder: WorkerPath,
    pub left: String,
    pub right: String,
}

/// The remote branches that contain a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitRemoteBranches {
    pub folder: WorkerPath,
    pub hash: String,
}

/// Whether merge commits that a branch has beyond another one had conflicts, which a rebase would bring up again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitMergeConflicts {
    pub folder: WorkerPath,
    pub base: String,
    pub current: String,
}

/// What came to a branch that moved from one commit to another; nothing without commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitReceivedCommits {
    pub folder: WorkerPath,
    pub start: String,
    pub end: String,
    pub paths: Vec<String>,
}

/// What came to a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitReceivedCommits {
    pub commits: usize,
    /// How many files have changed.
    pub files: usize,
    /// How many of the commits change the paths asked for, if there were any.
    pub matching: Option<usize>,
}
