//! What Jolt asks about files that commands in Jolt created, deleted and moved: `proto/git_file_changes.proto`.

use std::path::PathBuf;

use crate::WorkerPath;

/// What git has to be told after a command here created, deleted and moved files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitFileChanges {
    pub folder: WorkerPath,
    pub created: Vec<WorkerPath>,
    pub deleted: Vec<WorkerPath>,
    pub moved: Vec<MovedPath>,
}

/// Tells git of files, of several repositories too. What fails is only logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TellGitOfFiles {
    pub folder: WorkerPath,
    pub added: Vec<GitFile>,
    pub as_empty: bool,
    pub deleted: Vec<GitFile>,
    pub changed_case: Vec<GitMovedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedPath {
    pub from: WorkerPath,
    pub to: WorkerPath,
}

/// What git has to be told after a command here created, deleted and moved files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitFileChanges {
    /// Those that git neither tracks nor ignores.
    pub added: Vec<GitFile>,
    /// Those that git tracks.
    pub deleted: Vec<GitFile>,
    pub moved: Vec<GitMovedFile>,
    /// Of these only the case of the path changed, where that is no other file.
    pub changed_case: Vec<GitMovedFile>,
}

impl GitFileChanges {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.deleted.is_empty() && self.moved.is_empty() && self.changed_case.is_empty()
    }
}

/// A file or folder by its path in its repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitFile {
    pub repository: PathBuf,
    pub path: PathBuf,
}

impl GitFile {
    pub fn full_path(&self) -> PathBuf {
        self.repository.join(&self.path)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitMovedFile {
    pub from: GitFile,
    pub to: GitFile,
}
