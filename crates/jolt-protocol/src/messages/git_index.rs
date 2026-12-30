//! What Jolt asks about the index, commits and the files on the disk: `proto/git_index.proto`.

use std::path::PathBuf;

use jolt_git::{Change, CommitContent};

use crate::WorkerPath;

/// Adds files to the index, or only that they are there, with their text left to be staged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddToGit {
    pub folder: WorkerPath,
    pub paths: Vec<PathBuf>,
    pub as_empty: bool,
}

/// Takes files out of the index: they are there as the last commit has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetGitPaths {
    pub folder: WorkerPath,
    pub paths: Vec<PathBuf>,
}

/// Gives files the text that the index has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreGitPaths {
    pub folder: WorkerPath,
    pub paths: Vec<PathBuf>,
}

/// Takes files out of the index and leaves them on the disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveFromGit {
    pub folder: WorkerPath,
    pub paths: Vec<PathBuf>,
    pub recursive: bool,
}

/// Undoes local changes; those that added files delete them too if asked to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RollBackGitChanges {
    pub folder: WorkerPath,
    pub changes: Vec<Change>,
    pub delete_added: bool,
}

/// Commits, and answers with the new commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitToGit {
    pub folder: WorkerPath,
    pub message: String,
    pub content: GitCommitted,
    pub amend: bool,
}

/// Commits a merge whose conflicts are resolved, with git's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitGitMerge {
    pub folder: WorkerPath,
}

/// The file that says what to ignore in this clone only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitExcludeFile {
    pub folder: WorkerPath,
}

/// What goes into a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitCommitted {
    /// The index as it is once these files were added.
    Index { add: Vec<PathBuf> },
    /// The files as they are on the disk, whatever the index has of others. Those that git doesn't track are named twice, also in
    /// the content.
    Files { unversioned: Vec<PathBuf>, content: CommitContent },
}
