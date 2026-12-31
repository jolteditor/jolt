//! Folders anywhere on the computer, for the user to choose one.

use super::WorkerPath;

/// Lists the folders that are in others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowseFolders {
    pub folders: Vec<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowsedFolder {
    /// What the system says if it can't be read.
    pub error: Option<String>,
    /// By name.
    pub folders: Vec<FolderInside>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderInside {
    pub path: WorkerPath,
    pub is_repository: bool,
    /// Whether it has folders that show.
    pub has_folders: bool,
    /// Hidden files don't show unless the user asks for one.
    pub is_hidden: bool,
}

/// Finds the folders in the user's home folder that have several repositories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindRepositoryFolders {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MakeFolder {
    pub folder: WorkerPath,
}
