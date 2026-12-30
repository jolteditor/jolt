//! What Jolt asks about commits that are made anew: `proto/git_rewriting.proto`.

use jolt_git::{Commit, RebaseEntry, Rewritten};

use crate::WorkerPath;

/// The commits after another one up to the current one, the oldest first, or all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitCommitsAfter {
    pub folder: WorkerPath,
    pub base: Option<String>,
}

/// What an interactive rebase starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCommitsToRebase {
    pub folder: WorkerPath,
    pub base: Option<String>,
}

/// Makes the commits after another one anew without touching the files; nothing if that takes a rebase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewriteGitCommits {
    pub folder: WorkerPath,
    pub base: Option<String>,
    pub entries: Vec<RebaseEntry>,
}

/// Gives a commit another message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewordGitCommit {
    pub folder: WorkerPath,
    pub commit: String,
    pub message: String,
}

/// Puts the branches back to where they were before commits were rewritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoGitRewriting {
    pub folder: WorkerPath,
    pub rewritten: Rewritten,
}

/// What an interactive rebase starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCommitsToRebase {
    pub commits: Vec<Commit>,
    /// Whether git's settings have fixups go to their commits.
    pub arranges_fixups: bool,
    /// The branches on the way that move along, each with its commit before it.
    pub branches: Vec<(String, String)>,
}
