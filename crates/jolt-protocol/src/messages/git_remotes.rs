//! What Jolt asks about remotes: `proto/git_remotes.proto`.

use jolt_git::{FetchTagsMode, PushOptions, PushOutput};

use crate::WorkerPath;

/// Adds a remote, or gives the one with the old name another name or address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefineGitRemote {
    pub folder: WorkerPath,
    pub old_name: Option<String>,
    pub name: String,
    pub url: String,
}

/// Removes a remote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveGitRemote {
    pub folder: WorkerPath,
    pub name: String,
}

/// Fetches from remotes; nothing if it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchFromGit {
    pub folder: WorkerPath,
    pub remotes: Vec<String>,
    pub tags: FetchTagsMode,
}

/// Fetches one branch; nothing if it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchGitBranch {
    pub folder: WorkerPath,
    pub remote: String,
    pub branch: String,
}

/// Asks a remote for the commit that a branch of it is at; nothing if it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitRemoteCommit {
    pub folder: WorkerPath,
    pub remote: String,
    pub branch: String,
}

/// Pushes; nothing if it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushToGit {
    pub folder: WorkerPath,
    pub options: PushOptions,
}

/// What came of a push.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitPushed {
    pub output: PushOutput,
    /// How many commits went to a branch that was there before.
    pub commits: Option<usize>,
}
