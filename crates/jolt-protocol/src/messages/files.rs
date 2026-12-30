//! What Jolt asks about files, and the answers: `proto/file.proto`.

use crate::WorkerPath;

/// Reads a file, unless it has more than `most` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadFile {
    pub path: WorkerPath,
    pub most: u64,
}

/// Reads those files that have other content than Jolt knows. The answers are in the order of the files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadChangedFiles {
    pub files: Vec<KnownFile>,
    pub most: u64,
    /// Whether to read files whose stamp is the same, too.
    pub is_thorough: bool,
}

/// Replaces the content of files, unless they have other content by now than Jolt has seen. The answers are in the order of the files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveFiles {
    pub files: Vec<FileToSave>,
    /// How many bytes of a file with other content are of use.
    pub most: u64,
}

/// Makes files read-only, or those that are writable again. The answers are in the order of the files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleFilesReadOnly {
    pub paths: Vec<WorkerPath>,
}

/// By what a changed file is noticed without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    /// In nanoseconds since 1970.
    pub modified: u64,
    pub size: u64,
    pub is_read_only: bool,
}

/// The SHA-256 hash of a file's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentHash([u8; 32]);

impl ContentHash {
    pub fn of(content: &[u8]) -> Self {
        use sha2::Digest as _;
        Self(sha2::Sha256::digest(content).into())
    }

    pub(crate) fn bytes(self) -> Vec<u8> {
        self.0.into()
    }

    /// `None` for what isn't one.
    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Option<Self> {
        bytes.try_into().ok().map(Self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOnDisk {
    Content {
        stamp: FileStamp,
        content: Vec<u8>,
    },
    TooLarge(FileStamp),
    Missing,
    /// What the system says.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownFile {
    pub path: WorkerPath,
    /// None for a file that was missing, or whose text came from elsewhere.
    pub stamp: Option<FileStamp>,
    /// None if Jolt has no text of it.
    pub hash: Option<ContentHash>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileChange {
    None,
    /// Only the stamp is another one.
    Stamp(FileStamp),
    File(FileOnDisk),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileToSave {
    pub path: WorkerPath,
    /// The content that this replaces. None if there must not be a file.
    pub expected: Option<ContentHash>,
    pub content: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSaved {
    Saved(FileStamp),
    /// It has other content by now, and stays.
    Changed(FileOnDisk),
    /// What the system says.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileToggled {
    Toggled(FileStamp),
    /// What the system says.
    Failed(String),
}

/// Writes a file, whatever is there, and makes the folders that it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverwriteFile {
    pub path: WorkerPath,
    pub content: Vec<u8>,
}
