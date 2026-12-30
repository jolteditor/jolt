//! Those of `proto/git_branches.proto`.

use std::collections::HashSet;

use jolt_git::{Error, Ref, StashInfo, Status};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    CheckGitCommitsBeyond, CheckGitRemote, CreateGitBranch, DeleteGitBranch, DeleteGitRemoteBranch, GitBranchUpdate, GitHead, GitInfo,
    ListGitRefs, ListGitRemotes, ListGitStashes, ListGitUnmergedBranches, ReadGitHead, ReadGitInfo, ReadGitStatus, RebaseGitBranch,
    RenameGitBranch, UpdateGitBranch,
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
messages! {
    CreateGitBranch = CreateGitBranch { folder, name, start_point, force }
    DeleteGitBranch = DeleteGitBranch { folder, name }
    DeleteGitRemoteBranch = DeleteGitRemoteBranch { folder, remote, branch, tracking }
    RenameGitBranch = RenameGitBranch { folder, old, new, unset_upstream }
    UpdateGitBranch = UpdateGitBranch { folder, branch, remote, remote_branch }
    CheckGitCommitsBeyond = CheckGitCommitsBeyond { folder, start_point, branch }
    RebaseGitBranch = RebaseGitBranch { folder, upstream, branch }
}

results! {
    bool = DeleteGitBranchAnswer { was_unmerged }
    Vec<String> = DeleteGitRemoteBranchAnswer { deleted }
    GitBranchUpdate = UpdateGitBranchAnswer { update }
}

wrapped! {
    Result<(), Error> = CreateGitBranchAnswer { error }
    Result<(), Error> = RenameGitBranchAnswer { error }
    bool = CheckGitCommitsBeyondAnswer { has_commits }
    Result<(), Error> = RebaseGitBranchAnswer { error }
}

choices! {
    GitBranchUpdate = GitBranchUpdate in git_branch_update {
        Fetched,
        Elsewhere(count),
        NotUpdatedAt(folder),
    }
}
