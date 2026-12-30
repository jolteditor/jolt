//! Those of `proto/file_folders.proto`.

use jolt_git::Error;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    DiskChange, DiskChangeKind, DiskChanges, FileDetails, FileExclusion, FindExclusion, FolderAmount, FolderContents, FolderFile,
    FolderListing, FolderOptions, IncludeModuleFolder, KnownFolder, PlanExclusions, PlannedExclusions, ReadSourceFolders, RefreshFolders,
    SourceFolder, WatchDiskChanges, WatchFolders,
};
use crate::wire;

messages! {
    WatchFolders = WatchFolders { project, folders, options }
    FolderOptions = FolderOptions { default_exclusions, with_details }
    FolderListing = FolderListing { folder, version, is_there, is_excluded, files, repository }
    FolderFile = FolderFile { name, is_folder, is_link, is_excluded, contents, details }
    FolderContents = FolderContents { all, included }
    FileDetails = FileDetails { size, modified }
    RefreshFolders = RefreshFolders { project, folders, options }
    KnownFolder = KnownFolder { folder, version }
    WatchDiskChanges = WatchDiskChanges { project, default_exclusions }
    DiskChanges = DiskChanges { files, git_index, git_repository, git_worktrees }
    DiskChange = DiskChange { path, kind, is_excluded }
    FindExclusion = FindExclusion { project, path, default_exclusions }
    PlanExclusions = PlanExclusions { project, paths, default_exclusions }
    PlannedExclusions = PlannedExclusions { file, lines, new_file }
    IncludeModuleFolder = IncludeModuleFolder { project, folder }
    ReadSourceFolders = ReadSourceFolders { project }
    SourceFolder = SourceFolder { folder, is_test }
}

wrapped! {
    Option<FileExclusion> = FindExclusionAnswer { exclusion }
    Vec<PlannedExclusions> = PlanExclusionsAnswer { files }
    Vec<SourceFolder> = ReadSourceFoldersAnswer { folders }
    Vec<FolderListing> = RefreshFoldersAnswer { folders }
    Vec<FolderListing> = WatchFoldersAnswer { folders }
    Result<(), Error> = IncludeModuleFolderAnswer { error }
}

values! {
    FolderAmount = FolderAmount {
        Nothing = Nothing,
        OneFolder = OneFolder,
        More = More,
    }
    DiskChangeKind = DiskChangeKind {
        Created = Created,
        Changed = Changed,
        Deleted = Deleted,
    }
}

choices! {
    FileExclusion = FileExclusion in file_exclusion {
        Module,
        Line { file, line } as ExclusionLine,
        Default(line),
    }
}
