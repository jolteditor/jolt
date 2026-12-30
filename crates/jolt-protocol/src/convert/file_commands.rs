//! Those of `proto/file_commands.proto`.

use jolt_git::Error;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::WorkerPath;
use crate::messages::{
    ChangeFiles, CheckFileCommand, CheckTrash, CompareFolders, CopyFiles, FileAction, FileCommandRepeated, FileContents, FileObstacles,
    FileOperation, FileOperationDone, FileStep, FilesChanged, FilesCopied, FilesToCopy, FolderDifference, FolderSide, ForgetFileCommands,
    IfFileExists, PathKind, PathType, PlanFileCopy, ReadPathKinds, RepeatFileCommand,
};
use crate::wire;

messages! {
    ChangeFiles = ChangeFiles { operations, is_all_or_nothing }
    FileOperation = FileOperation { group, action }
    FilesChanged = FilesChanged { command, operations }
    FileOperationDone = FileOperationDone { steps, error }
    CheckFileCommand = CheckFileCommand { command, is_redo, checked }
    FileObstacles = FileObstacles { changed, not_undoable }
    RepeatFileCommand = RepeatFileCommand { command, is_redo }
    FileCommandRepeated = FileCommandRepeated { steps, error }
    ForgetFileCommands = ForgetFileCommands { commands }
    PlanFileCopy = PlanFileCopy { files }
    FilesToCopy = FilesToCopy { paths, name, target }
    CopyFiles = CopyFiles { files, overwritten }
    FilesCopied = FilesCopied { command, steps, error }
    ReadPathKinds = ReadPathKinds { paths }
    PathKind = PathKind { r#type, is_link, is_read_only, is_executable, identity }
    CheckTrash = CheckTrash { paths }
    CompareFolders = CompareFolders { left, right }
    FolderDifference = FolderDifference { path, side }
}

wrapped! {
    Option<FileObstacles> = CheckFileCommandAnswer { obstacles }
    Vec<PathKind> = ReadPathKindsAnswer { kinds }
    bool = CheckTrashAnswer { has_trash }
}

results! {
    Vec<WorkerPath> = PlanFileCopyAnswer { existing }
    Vec<FolderDifference> = CompareFoldersAnswer { differences }
}

values! {
    IfFileExists = IfFileExists {
        Fail = Fail,
        Overwrite = Overwrite,
        Skip = Skip,
    }
    PathType = PathType {
        Missing = Missing,
        File = File,
        Folder = Folder,
        Other = Other,
    }
    FolderSide = FolderSide {
        Left = Left,
        Right = Right,
        Both = Both,
    }
}

choices! {
    FileAction = FileAction in file_action {
        Create { path, content, if_exists } as CreateFile,
        CreateFolder(path),
        Rename { old, new, if_exists } as RenameFile,
        Delete { path, is_recursive } as DeleteFile,
        Remove(path),
        Write { path, contents } as WriteFile,
        SetExecutable { path, is_executable } as SetFileExecutable,
    }
    FileContents = FileContents in file_contents {
        File(content),
        Link(target),
    }
    FileStep = FileStep in file_step {
        Create { path, stamp } as CreatedFile,
        CreateFolder(path),
        Rename { old, new } as MovedFile,
        Delete { path, files } as DeletedFile,
        Copy { old, new, stamp } as CopiedFile,
        Write { path, stamp, before } as WrittenFile,
        SetExecutable(path),
    }
}

impl Field<wire::ForgetFileCommandsAnswer> for () {
    fn into_wire(self) -> wire::ForgetFileCommandsAnswer {
        wire::ForgetFileCommandsAnswer {}
    }

    fn from_wire(_: wire::ForgetFileCommandsAnswer) -> Result<Self, Unknown> {
        Ok(())
    }
}
