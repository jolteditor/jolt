//! Those of `proto/git_tags.proto`.

use jolt_git::{Error, RemoteTagDeletion};

use super::{Field, Unknown, read};
use crate::messages::{CreateGitTag, DeleteGitRemoteTag, DeleteGitTag, RestoreGitTag, TagGitCommit};
use crate::wire;

messages! {
    CreateGitTag = CreateGitTag { folder, name, force, message, object }
    TagGitCommit = TagGitCommit { folder, name, commit }
    DeleteGitTag = DeleteGitTag { folder, name }
    RestoreGitTag = RestoreGitTag { folder, name, target }
    DeleteGitRemoteTag = DeleteGitRemoteTag { folder, name, target }
}

results! {
    Option<String> = DeleteGitTagAnswer { target }
    RemoteTagDeletion = DeleteGitRemoteTagAnswer { deletion }
}

wrapped! {
    Result<(), Error> = CreateGitTagAnswer { error }
    Result<(), Error> = TagGitCommitAnswer { error }
    Result<(), Error> = RestoreGitTagAnswer { error }
}

messages! {
    RemoteTagDeletion = GitRemoteTagDeletion { deleted, errors }
}
