//! Those of `proto/git_index.proto`.

use std::path::PathBuf;

use jolt_git::{CommitContent, Error, PartialFile};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    AddToGit, CommitGitMerge, CommitToGit, FindGitExcludeFile, GitCommitted, RemoveFromGit, ResetGitPaths, RestoreGitPaths,
    RollBackGitChanges,
};
use crate::wire;

messages! {
    AddToGit = AddToGit { folder, paths, as_empty }
    ResetGitPaths = ResetGitPaths { folder, paths }
    RestoreGitPaths = RestoreGitPaths { folder, paths }
    RemoveFromGit = RemoveFromGit { folder, paths, recursive }
    RollBackGitChanges = RollBackGitChanges { folder, changes, delete_added }
    CommitToGit = CommitToGit { folder, message, content, amend }
    CommitGitMerge = CommitGitMerge { folder }
    FindGitExcludeFile = FindGitExcludeFile { folder }
}

results! {
    Option<String> = CommitToGitAnswer { head }
}

wrapped! {
    Result<(), Error> = AddToGitAnswer { error }
    Result<(), Error> = ResetGitPathsAnswer { error }
    Result<(), Error> = RestoreGitPathsAnswer { error }
    Result<(), Error> = RemoveFromGitAnswer { error }
    Result<(), Error> = RollBackGitChangesAnswer { error }
    Result<(), Error> = CommitGitMergeAnswer { error }
    Option<PathBuf> = FindGitExcludeFileAnswer { path }
}

impl Field<wire::GitCommitted> for GitCommitted {
    fn into_wire(self) -> wire::GitCommitted {
        let kind = match self {
            Self::Index { add } => wire::git_committed::Kind::Index(wire::GitCommittedIndex { add: add.into_wire() }),
            Self::Files { unversioned, content: CommitContent { files, removed, parts } } => {
                wire::git_committed::Kind::Files(wire::GitCommittedFiles {
                    unversioned: unversioned.into_wire(),
                    changed: files.into_wire(),
                    removed: removed.into_wire(),
                    parts: parts.into_wire(),
                })
            }
        };
        wire::GitCommitted { kind: Some(kind) }
    }

    fn from_wire(wire: wire::GitCommitted) -> Result<Self, Unknown> {
        Ok(match wire.kind.ok_or(NOT_KNOWN)? {
            wire::git_committed::Kind::Index(index) => Self::Index { add: read(index.add, "add")? },
            wire::git_committed::Kind::Files(wire::GitCommittedFiles { unversioned, changed, removed, parts }) => Self::Files {
                unversioned: read(unversioned, "unversioned")?,
                content: CommitContent {
                    files: read(changed, "changed")?,
                    removed: read(removed, "removed")?,
                    parts: read(parts, "parts")?,
                },
            },
        })
    }
}

required!(GitCommitted = GitCommitted);

messages! {
    PartialFile = GitCommittedPart { path, old_path, content }
}
