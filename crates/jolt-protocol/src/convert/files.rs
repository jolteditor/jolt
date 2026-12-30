//! Those of `proto/file.proto`.

use jolt_git::Error;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    ContentHash, FileChange, FileOnDisk, FileSaved, FileStamp, FileToSave, FileToggled, KnownFile, OverwriteFile, ReadChangedFiles,
    ReadFile, SaveFiles, ToggleFilesReadOnly,
};
use crate::wire;

messages! {
    ReadFile = ReadFile { path, most }
    ReadChangedFiles = ReadChangedFiles { files, most, is_thorough }
    SaveFiles = SaveFiles { files, most }
    ToggleFilesReadOnly = ToggleFilesReadOnly { paths }
    OverwriteFile = OverwriteFile { path, content }
    FileStamp = FileStamp { modified, size, is_read_only }
    KnownFile = KnownFile { path, stamp, hash }
    FileToSave = FileToSave { path, expected, content }
}

wrapped! {
    Result<(), Error> = OverwriteFileAnswer { error }
    FileOnDisk = ReadFileAnswer { file }
    Vec<FileChange> = ReadChangedFilesAnswer { files }
    Vec<FileSaved> = SaveFilesAnswer { files }
    Vec<FileToggled> = ToggleFilesReadOnlyAnswer { files }
}

choices! {
    FileOnDisk = FileOnDisk in file_on_disk {
        Content { stamp, content } as FileContent,
        TooLarge(stamp),
        Missing,
        Failed(error),
    }
    FileChange = FileChange in file_change {
        None,
        Stamp(stamp),
        File(file),
    }
    FileSaved = FileSaved in file_saved {
        Saved(stamp),
        Changed(file),
        Failed(error),
    }
    FileToggled = FileToggled in file_toggled {
        Toggled(stamp),
        Failed(error),
    }
}

impl Field<Vec<u8>> for ContentHash {
    fn into_wire(self) -> Vec<u8> {
        self.bytes()
    }

    fn from_wire(wire: Vec<u8>) -> Result<Self, Unknown> {
        Self::from_bytes(wire).ok_or(NOT_KNOWN)
    }
}
