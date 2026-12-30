//! Those of `proto/git_branches.proto`.

use std::collections::HashSet;

use jolt_git::{Error, Ref, StashInfo, Status};

use super::{Field, Unknown, read};
use crate::messages::{
    CheckGitRemote, GitHead, GitInfo, ListGitRefs, ListGitRemotes, ListGitStashes, ListGitUnmergedBranches, ReadGitHead, ReadGitInfo,
    ReadGitStatus,
};
use crate::wire;

messages! {
    ReadGitHead = ReadGitHead { folder }
    ReadGitInfo = ReadGitInfo { folder }
    GitInfo = GitInfo { head, refs, remotes }
    ListGitRefs = ListGitRefs { folder }
    ListGitRemotes = ListGitRemotes { folder }
    ListGitUnmergedBranches = ListGitUnmergedBranches { folder }
    ListGitStashes = ListGitStashes { folder }
    ReadGitStatus = ReadGitStatus { folder, with_ignored }
    CheckGitRemote = CheckGitRemote { folder, url }
}

results! {
    Vec<Ref> = ListGitRefsAnswer { refs }
    Vec<(String, Vec<String>)> = ListGitRemotesAnswer { remotes }
    HashSet<String> = ListGitUnmergedBranchesAnswer { branches }
    Vec<StashInfo> = ListGitStashesAnswer { stashes }
    Status = ReadGitStatusAnswer { status }
}

wrapped! {
    GitHead = ReadGitHeadAnswer { head }
    GitInfo = ReadGitInfoAnswer { info }
    Result<(), Error> = CheckGitRemoteAnswer { error }
}

messages! {
    GitHead = GitHead { commit, branch, rebased_branch, state }
    StashInfo = GitStash { hash, stash, branch, message, author_time }
}

impl Field<wire::GitRemote> for (String, Vec<String>) {
    fn into_wire(self) -> wire::GitRemote {
        wire::GitRemote { name: self.0, urls: self.1 }
    }

    fn from_wire(wire: wire::GitRemote) -> Result<Self, Unknown> {
        Ok((wire.name, wire.urls))
    }
}
