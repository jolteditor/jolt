//! Those of `proto/file_browsing.proto`.

use jolt_git::Error;

use super::{Field, Unknown, read};
use crate::WorkerPath;
use crate::messages::{BrowseFolders, BrowsedFolder, FindRepositoryFolders, FolderInside, MakeFolder};
use crate::wire;

messages! {
    BrowseFolders = BrowseFolders { folders }
    BrowsedFolder = BrowsedFolder { error, folders }
    FolderInside = FolderInside { path, is_repository, has_folders, is_hidden }
    FindRepositoryFolders = FindRepositoryFolders {}
    MakeFolder = MakeFolder { folder }
}

wrapped! {
    Vec<BrowsedFolder> = BrowseFoldersAnswer { folders }
    Vec<WorkerPath> = FindRepositoryFoldersAnswer { folders }
    Result<(), Error> = MakeFolderAnswer { error }
}
