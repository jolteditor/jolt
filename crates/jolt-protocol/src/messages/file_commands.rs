//! Commands on files, such as New, Rename, Copy and Delete, and undoing them: `proto/file_commands.proto`.

use super::FileStamp;
use crate::WorkerPath;

/// Changes files as one command of the user does it. The worker keeps what it needs to undo and to redo that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeFiles {
    pub operations: Vec<FileOperation>,
    /// Whether everything is taken back if one of them can't be done. Otherwise what was done stays.
    pub is_all_or_nothing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOperation {
    /// If one can't be done, the later ones of its group aren't either.
    pub group: u32,
    pub action: FileAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileAction {
    Create {
        path: WorkerPath,
        content: Vec<u8>,
        if_exists: IfFileExists,
    },
    /// Also those that are missing on the way to it.
    CreateFolder(WorkerPath),
    /// Renames or moves a file or folder.
    Rename {
        old: WorkerPath,
        new: WorkerPath,
        if_exists: IfFileExists,
    },
    /// Deletes a file or folder, to the trash if there is one.
    Delete {
        path: WorkerPath,
        /// Whether a folder may have something in it.
        is_recursive: bool,
    },
    /// Takes a file away for another in its place. It goes to the trash only if undoing couldn't bring it back.
    Remove(WorkerPath),
    /// Gives a file these contents, or makes it.
    Write {
        path: WorkerPath,
        contents: FileContents,
    },
    SetExecutable {
        path: WorkerPath,
        is_executable: bool,
    },
}

/// What a file or link has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileContents {
    File(Vec<u8>),
    /// Where it leads.
    Link(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfFileExists {
    Fail,
    Overwrite,
    /// Leaves the operation out.
    Skip,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesChanged {
    /// By what it is undone. None if nothing was done.
    pub command: Option<u64>,
    /// In the order of the operations.
    pub operations: Vec<FileOperationDone>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileOperationDone {
    /// None for one that was left out.
    pub steps: Vec<FileStep>,
    /// What the system says.
    pub error: Option<String>,
}

/// What was done to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileStep {
    Create {
        path: WorkerPath,
        stamp: FileStamp,
    },
    CreateFolder(WorkerPath),
    Rename {
        old: WorkerPath,
        new: WorkerPath,
    },
    Delete {
        path: WorkerPath,
        /// It, or the files that were in it, if they can be brought back.
        files: Vec<WorkerPath>,
    },
    Copy {
        old: WorkerPath,
        new: WorkerPath,
        stamp: FileStamp,
    },
    Write {
        path: WorkerPath,
        stamp: FileStamp,
        /// What it had, if that can be brought back.
        before: Option<Vec<u8>>,
    },
    SetExecutable(WorkerPath),
}

/// What stands in the way of undoing or redoing a command. None if the worker doesn't have it any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckFileCommand {
    pub command: u64,
    pub is_redo: bool,
    /// The files whose texts Jolt has checked.
    pub checked: Vec<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileObstacles {
    /// Files that have changed since.
    pub changed: Vec<WorkerPath>,
    /// Files of which too little is known.
    pub not_undoable: Vec<WorkerPath>,
}

/// Undoes or redoes a command, up to the first step that can't be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepeatFileCommand {
    pub command: u64,
    pub is_redo: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileCommandRepeated {
    /// Those that were done, or taken back, in the order of the command.
    pub steps: Vec<FileStep>,
    /// What the system says.
    pub error: Option<String>,
}

/// Commands that can't be undone or redone any more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetFileCommands {
    pub commands: Vec<u64>,
}

/// Finds the files that are in the way of copying files and folders into a folder, or why that isn't possible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanFileCopy {
    pub files: FilesToCopy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilesToCopy {
    pub paths: Vec<WorkerPath>,
    /// A new name for a single one.
    pub name: Option<String>,
    pub target: WorkerPath,
}

/// Copies files and folders into a folder. It can be cancelled, and what was done stays then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyFiles {
    pub files: FilesToCopy,
    /// The files in the way that are to go. Others stay as they are.
    pub overwritten: Vec<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesCopied {
    pub command: Option<u64>,
    pub steps: Vec<FileStep>,
    pub error: Option<String>,
}

/// Says what is at paths. The answers are in their order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPathKinds {
    pub paths: Vec<WorkerPath>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathKind {
    pub r#type: PathType,
    pub is_link: bool,
    pub is_read_only: bool,
    pub is_executable: bool,
    /// The same for two paths that lead to the same file. None if nothing is there.
    pub identity: Option<String>,
}

impl PathKind {
    pub fn is_file(&self) -> bool {
        self.r#type == PathType::File
    }

    pub fn is_folder(&self) -> bool {
        self.r#type == PathType::Folder
    }

    /// Whether there is something, a broken link too.
    pub fn is_there(&self) -> bool {
        self.is_link || self.r#type != PathType::Missing
    }

    pub fn is_same_file(&self, other: &Self) -> bool {
        self.identity.is_some() && self.identity == other.identity
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathType {
    /// A link that leads nowhere is missing, too.
    Missing,
    File,
    Folder,
    /// Such as a device.
    Other,
}

/// Whether all of them can go to the trash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckTrash {
    pub paths: Vec<WorkerPath>,
}

/// Finds the files that two folders don't have in common, or that differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareFolders {
    pub left: WorkerPath,
    pub right: WorkerPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderDifference {
    /// From the folders.
    pub path: String,
    pub side: FolderSide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderSide {
    Left,
    Right,
    /// They differ.
    Both,
}
