//! Those of `proto/file_info.proto`.

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    CheckTextFiles, DescribeFile, FileAbove, FileDescription, FindReferencedFiles, FolderChild, FolderState, InspectFolders,
    InspectedFolder, ListedFolder, LookAroundPath, MeasurePictures, MeasuredPicture, PathSurroundings, PictureSize, ReadFilesAbove,
    ReferenceStart, ReferencedFile,
};
use crate::wire;

messages! {
    CheckTextFiles = CheckTextFiles { paths }
    InspectFolders = InspectFolders { folders }
    InspectedFolder = InspectedFolder { state, is_writable, real_path }
    DescribeFile = DescribeFile { path }
    FileDescription = FileDescription { size, modified, created }
    ReadFilesAbove = ReadFilesAbove { path, name }
    FileAbove = FileAbove { folder, content }
    LookAroundPath = LookAroundPath { path }
    PathSurroundings = LookAroundPathAnswer { closest, is_folder, folders }
    ListedFolder = ListedFolder { folder, children }
    FolderChild = FolderChild { name, is_folder, is_hidden }
    FindReferencedFiles = FindReferencedFiles { starts, path, with_pictures }
    ReferencedFile = ReferencedFile { path, is_folder, picture }
    PictureSize = PictureSize { width, height }
    MeasurePictures = MeasurePictures { paths }
    MeasuredPicture = MeasuredPicture { size }
}

wrapped! {
    Vec<bool> = CheckTextFilesAnswer { are_text }
    Vec<InspectedFolder> = InspectFoldersAnswer { folders }
    Option<FileDescription> = DescribeFileAnswer { file }
    Vec<FileAbove> = ReadFilesAboveAnswer { files }
    Vec<ReferencedFile> = FindReferencedFilesAnswer { files }
    Vec<MeasuredPicture> = MeasurePicturesAnswer { pictures }
}

values! {
    FolderState = FolderState {
        Missing = Missing,
        Empty = Empty,
        NotEmpty = NotEmpty,
        NotAFolder = NotAFolder,
        Unreadable = Unreadable,
    }
}

choices! {
    ReferenceStart = ReferenceStart in reference_start {
        Folder(folder),
        Home,
        Variable(name),
    }
}
