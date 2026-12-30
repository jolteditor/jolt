//! What Jolt asks about branches, tags, remotes and stashes: `proto/git_branches.proto`.

use jolt_git::{Ref, RepositoryState};

use crate::WorkerPath;

/// What the interface shows of a repository in many places, read together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitInfo {
    pub folder: WorkerPath,
}

/// What a repository has checked out. This only reads files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitHead {
    pub folder: WorkerPath,
}

/// All branches and tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitRefs {
    pub folder: WorkerPath,
}

/// The remotes with their URLs, in the order of the configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitRemotes {
    pub folder: WorkerPath,
}

/// The branches that have commits which the current one lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitUnmergedBranches {
    pub folder: WorkerPath,
}

/// The stashes, the last one first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitStashes {
    pub folder: WorkerPath,
}

/// The changed, unversioned and, if wanted, ignored files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitStatus {
    pub folder: WorkerPath,
    pub with_ignored: bool,
}

/// Whether a remote repository answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitRemote {
    pub folder: WorkerPath,
    pub url: String,
}

/// The answer to [`ReadGitInfo`] (`GitRepoInfo`). It is empty if there is no repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitInfo {
    pub head: GitHead,
    pub refs: Vec<Ref>,
    /// Each remote's name and URLs.
    pub remotes: Vec<(String, Vec<String>)>,
}

impl GitInfo {
    pub fn remote_names(&self) -> Vec<String> {
        self.remotes.iter().map(|(name, _)| name.clone()).collect()
    }
}

/// What a repository has checked out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitHead {
    /// The hash of the commit, and its branch.
    pub commit: Option<String>,
    pub branch: Option<String>,
    /// During a rebase, the branch that is rebased.
    pub rebased_branch: Option<String>,
    pub state: RepositoryState,
}
