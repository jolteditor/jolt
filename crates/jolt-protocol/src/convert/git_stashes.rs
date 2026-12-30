//! Those of `proto/git_stashes.proto`.

use jolt_git::{Error, StashPopFailure};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{BranchFromGitStash, ClearGitStashes, DropGitStash, StashGitChanges, UnstashGitChanges};
use crate::wire;

messages! {
    StashGitChanges = StashGitChanges { folder, keep_index, include_untracked, message }
    UnstashGitChanges = UnstashGitChanges { folder, stash, pop, reinstate_index }
    BranchFromGitStash = BranchFromGitStash { folder, branch, stash }
    DropGitStash = DropGitStash { folder, stash }
    ClearGitStashes = ClearGitStashes { folder }
}

wrapped! {
    Result<(), Error> = StashGitChangesAnswer { error }
    Result<(), StashPopFailure> = UnstashGitChangesAnswer { failure }
    Result<(), Error> = BranchFromGitStashAnswer { error }
    Result<(), Error> = DropGitStashAnswer { error }
    Result<(), Error> = ClearGitStashesAnswer { error }
}

choices! {
    StashPopFailure = GitUnstashFailure in git_unstash_failure {
        IndexConflict(error),
        Conflicts,
        UntrackedOverwritten,
        LocalChangesOverwritten,
        Error(error),
    }
}

/// Its failure, if there was one.
impl Field<Option<wire::GitUnstashFailure>> for Result<(), StashPopFailure> {
    fn into_wire(self) -> Option<wire::GitUnstashFailure> {
        self.err().map(Field::into_wire)
    }

    fn from_wire(wire: Option<wire::GitUnstashFailure>) -> Result<Self, Unknown> {
        Ok(wire.map(StashPopFailure::from_wire).transpose()?.map_or(Ok(()), Err))
    }
}
