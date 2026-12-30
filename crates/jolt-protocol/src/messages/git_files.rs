//! What Jolt asks about files as the repository, its index or a revision has them, and who changed their lines: `proto/git_files.proto`.

use std::path::PathBuf;

use jolt_git::{BlameOptions, StagedFile};

use crate::WorkerPath;

/// A file as a revision has it, or the index without one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitFileContent {
    pub folder: WorkerPath,
    pub revision: String,
    pub path: WorkerPath,
}

/// What the index has of a file, if it has it and without conflicts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitStagedFile {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// Replaces the text that the index has of a file, unless it has another one by now than `expected`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveGitStagedFile {
    pub folder: WorkerPath,
    pub path: WorkerPath,
    pub expected: StagedFile,
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitStagedSaved {
    Saved(StagedFile),
    /// It has another text by now, and stays.
    Changed,
    Missing,
}

/// The path that a file has in the last commit, from the repository's root: its old one if it was renamed since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitCommittedPath {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// The last commit that changed a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitLastRevision {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// Whether git tracks a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitTracked {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// Whether git ignores a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckGitIgnored {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// The modes that files have at a revision, as the index writes them: `100755` for one that can be run, `120000` for a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitFileModes {
    pub folder: WorkerPath,
    pub revision: String,
    pub paths: Vec<WorkerPath>,
}

/// The hash that git has for a file with a content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashGitContent {
    pub folder: WorkerPath,
    pub content: Vec<u8>,
}

/// The tracked files at or under a path, from the repository's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitTrackedFiles {
    pub folder: WorkerPath,
    pub path: WorkerPath,
}

/// Which files at or under paths git neither tracks nor ignores, from the repository's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitUntrackedFiles {
    pub folder: WorkerPath,
    pub paths: Vec<WorkerPath>,
}

/// The files and folders that git ignores, from the repository's root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitIgnoredPaths {
    pub folder: WorkerPath,
}

/// What a folder holds at a revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListGitFolder {
    pub folder: WorkerPath,
    pub revision: String,
    pub at: WorkerPath,
}

/// Which commit each line of a file comes from, as the file is in a revision, or in the last commit without one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnnotateGitFile {
    pub folder: WorkerPath,
    pub path: WorkerPath,
    pub revision: Option<String>,
    pub options: BlameOptions,
}

/// The commits that changed the file at a path in a revision, the newest first, also under its older names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitFileRevisions {
    pub folder: WorkerPath,
    pub path: PathBuf,
    pub revision: String,
}
