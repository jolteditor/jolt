//! Those of `proto/git_rewriting.proto`.

use jolt_git::{Error, Rewritten};

use super::{Field, Unknown, read};
use crate::messages::{
    GitCommitsToRebase, ListGitCommitsAfter, ReadGitCommitsToRebase, RewordGitCommit, RewriteGitCommits, UndoGitRewriting,
};
use crate::wire;

messages! {
    ListGitCommitsAfter = ListGitCommitsAfter { folder, base }
    ReadGitCommitsToRebase = ReadGitCommitsToRebase { folder, base }
    RewriteGitCommits = RewriteGitCommits { folder, base, entries }
    RewordGitCommit = RewordGitCommit { folder, commit, message }
    UndoGitRewriting = UndoGitRewriting { folder, rewritten }
}

results! {
    Vec<String> = ListGitCommitsAfterAnswer { hashes }
    GitCommitsToRebase = ReadGitCommitsToRebaseAnswer { found }
    Option<Rewritten> = RewriteGitCommitsAnswer { rewritten }
    Rewritten = RewordGitCommitAnswer { rewritten }
}

wrapped! {
    Result<(), Error> = UndoGitRewritingAnswer { error }
}

messages! {
    GitCommitsToRebase = GitCommitsToRebase { commits, arranges_fixups, branches }
}

impl Field<wire::GitBranchAt> for (String, String) {
    fn into_wire(self) -> wire::GitBranchAt {
        let (commit, branch) = self;
        wire::GitBranchAt { commit, branch }
    }

    fn from_wire(wire: wire::GitBranchAt) -> Result<Self, Unknown> {
        Ok((wire.commit, wire.branch))
    }
}
