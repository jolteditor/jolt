//! What folders have, what a project excludes from search, and what changes on the disk: `proto/file_folders.proto`.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::WorkerPath;

/// Watches folders. The first answer has all of them, the later ones those that have changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchFolders {
    pub project: WorkerPath,
    pub folders: Vec<WorkerPath>,
    pub options: FolderOptions,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FolderOptions {
    /// The lines that exclude files in a project without an `.analysisignore` file.
    pub default_exclusions: Vec<String>,
    /// Whether sizes and times are wanted.
    pub with_details: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderListing {
    pub folder: WorkerPath,
    /// Greater for one that was read later.
    pub version: u64,
    /// Whether there is such a folder.
    pub is_there: bool,
    pub is_excluded: bool,
    pub files: Vec<FolderFile>,
    /// The folder of the Git repository that it is in.
    pub repository: Option<WorkerPath>,
}

/// A file or folder in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderFile {
    pub name: PathBuf,
    /// Also for a link to one.
    pub is_folder: bool,
    pub is_link: bool,
    pub is_excluded: bool,
    /// For a folder.
    pub contents: Option<FolderContents>,
    /// If it is wanted.
    pub details: Option<FileDetails>,
}

/// How much a folder has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderContents {
    pub all: FolderAmount,
    /// Without what the project excludes.
    pub included: FolderAmount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderAmount {
    Nothing,
    /// One folder and nothing else.
    OneFolder,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileDetails {
    pub size: u64,
    pub modified: SystemTime,
}

/// Reads folders again that somebody watches, and answers with those that have changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshFolders {
    pub project: WorkerPath,
    pub folders: Vec<KnownFolder>,
    pub options: FolderOptions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownFolder {
    pub folder: WorkerPath,
    /// That of the listing that Jolt has.
    pub version: u64,
}

/// Watches what other programs, or Jolt itself, change in a project. Several changes are told together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchDiskChanges {
    pub project: WorkerPath,
    pub default_exclusions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiskChanges {
    /// Files and folders, but not Git's.
    pub files: Vec<DiskChange>,
    /// What is staged.
    pub git_index: bool,
    /// Branches, tags, settings, or the state of a merge and the like.
    pub git_repository: bool,
    /// Which other worktrees there are, and what is checked out in them.
    pub git_worktrees: bool,
}

impl DiskChanges {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.git_index && !self.git_repository && !self.git_worktrees
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskChange {
    pub path: WorkerPath,
    pub kind: DiskChangeKind,
    pub is_excluded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskChangeKind {
    Created,
    Changed,
    Deleted,
}

/// Finds what excludes a file or folder from search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindExclusion {
    pub project: WorkerPath,
    pub path: WorkerPath,
    pub default_exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileExclusion {
    /// The file of a module has it as an excluded folder.
    Module,
    /// A line of an `.analysisignore` file.
    Line { file: WorkerPath, line: String },
    /// One of the default lines.
    Default(String),
}

/// Finds the lines that would exclude files and folders, and the files for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanExclusions {
    pub project: WorkerPath,
    pub paths: Vec<WorkerPath>,
    pub default_exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedExclusions {
    pub file: WorkerPath,
    pub lines: Vec<String>,
    /// What the file starts with if it is new.
    pub new_file: Vec<String>,
}

/// Includes a folder again that the file of a module excludes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncludeModuleFolder {
    pub project: WorkerPath,
    pub folder: WorkerPath,
}

/// Reads the source folders that the files of the project's modules name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadSourceFolders {
    pub project: WorkerPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFolder {
    pub folder: WorkerPath,
    pub is_test: bool,
}
