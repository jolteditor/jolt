//! What Jolt asks about tags: `proto/git_tags.proto`.

use crate::WorkerPath;

/// Makes a tag, one with a message if there is any, of a revision or of what is checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateGitTag {
    pub folder: WorkerPath,
    pub name: String,
    pub force: bool,
    pub message: String,
    pub object: String,
}

/// Tags a commit without a message, unless git's settings have tags signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagGitCommit {
    pub folder: WorkerPath,
    pub name: String,
    pub commit: String,
}

/// Deletes a tag, and answers with what it was of; nothing if there is no such tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteGitTag {
    pub folder: WorkerPath,
    pub name: String,
}

/// Makes a deleted tag again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreGitTag {
    pub folder: WorkerPath,
    pub name: String,
    pub target: String,
}

/// Deletes a tag from every remote that has it as it was here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteGitRemoteTag {
    pub folder: WorkerPath,
    pub name: String,
    pub target: String,
}
