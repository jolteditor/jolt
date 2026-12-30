//! What Jolt asks about branches, tags, remotes and stashes: `proto/git_branches.proto`.

use jolt_git::{Ref, RepositoryState};

use std::path::PathBuf;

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

/// Makes a branch without checking it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateGitBranch {
    pub folder: WorkerPath,
    pub name: String,
    pub start_point: String,
    pub force: bool,
}

/// Deletes a local branch, and answers whether it had commits that no other branch has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteGitBranch {
    pub folder: WorkerPath,
    pub name: String,
}

/// Deletes a branch of a remote and the local ones that track it, and answers with those of them that are gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteGitRemoteBranch {
    pub folder: WorkerPath,
    pub remote: String,
    pub branch: String,
    pub tracking: Vec<String>,
}

/// Renames a local branch, which stops tracking its remote one if asked to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameGitBranch {
    pub folder: WorkerPath,
    pub old: String,
    pub new: String,
    pub unset_upstream: bool,
}

/// Fast-forwards a branch that isn't checked out here to its remote one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateGitBranch {
    pub folder: WorkerPath,
    pub branch: String,
    pub remote: String,
    pub remote_branch: String,
}

/// Whether a branch has commits that another revision lacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitCommitsBeyond {
    pub folder: WorkerPath,
    pub start_point: String,
    pub branch: String,
}

/// Checks a branch out and rebases it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseGitBranch {
    pub folder: WorkerPath,
    pub upstream: String,
    pub branch: String,
}

/// How a branch that isn't checked out here was updated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitBranchUpdate {
    Fetched,
    /// In as many other worktrees that have it checked out.
    Elsewhere(usize),
    /// The worktree in which it couldn't be.
    NotUpdatedAt(PathBuf),
}
