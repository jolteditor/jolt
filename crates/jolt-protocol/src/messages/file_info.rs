//! What there is at a path.

use std::path::PathBuf;

use super::WorkerPath;

/// Finds out which files hold text, by how they start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckTextFiles {
    pub paths: Vec<WorkerPath>,
}

/// Finds out whether something new can be put into folders, or be a folder with such a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectFolders {
    pub folders: Vec<WorkerPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectedFolder {
    pub state: FolderState,
    pub is_writable: bool,
    /// Its path without links, if it is there.
    pub real_path: Option<WorkerPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderState {
    Missing,
    Empty,
    NotEmpty,
    /// A file, or in one.
    NotAFolder,
    Unreadable,
}

/// Answered with nothing for a folder, or if there is nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DescribeFile {
    pub path: WorkerPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileDescription {
    pub size: u64,
    pub modified: std::time::SystemTime,
    /// If the system tells.
    pub created: Option<std::time::SystemTime>,
}

/// Reads the files with a name in the folder of a path and in the folders that it is in. The closest is answered first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadFilesAbove {
    pub path: WorkerPath,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileAbove {
    pub folder: WorkerPath,
    /// None if it can't be read.
    pub content: Option<Vec<u8>>,
}

/// Lists what a path that is being typed can go on with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookAroundPath {
    pub path: WorkerPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathSurroundings {
    /// The path, or what is there of the folders that it is in.
    pub closest: WorkerPath,
    pub is_folder: bool,
    /// What the closest one has if it is a folder, and what the two folders have that it is in.
    pub folders: Vec<ListedFolder>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedFolder {
    pub folder: WorkerPath,
    pub children: Vec<FolderChild>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderChild {
    pub name: PathBuf,
    pub is_folder: bool,
    pub is_hidden: bool,
}

/// Lists the folder that a path in a text leads to, from each place that it can start at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindReferencedFiles {
    pub starts: Vec<ReferenceStart>,
    /// With slashes. Its names have to be written as the folders are called.
    pub path: String,
    pub with_pictures: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReferenceStart {
    Folder(WorkerPath),
    /// The user's home folder.
    Home,
    /// The folder that an environment variable names.
    Variable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedFile {
    pub path: WorkerPath,
    pub is_folder: bool,
    /// For a picture, if it is wanted.
    pub picture: Option<PictureSize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureSize {
    pub width: u32,
    pub height: u32,
}

/// The answers are in the order of the paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasurePictures {
    pub paths: Vec<WorkerPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeasuredPicture {
    /// None for what isn't a picture.
    pub size: Option<PictureSize>,
}
