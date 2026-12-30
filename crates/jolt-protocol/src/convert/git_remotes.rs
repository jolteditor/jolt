//! Those of `proto/git_remotes.proto`.

use jolt_git::{Error, FetchResult, FetchTagsMode, Force, PushOptions, PushOutput, PushRefResult, PushRefType};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{DefineGitRemote, FetchFromGit, FetchGitBranch, FindGitRemoteCommit, GitPushed, PushToGit, RemoveGitRemote};
use crate::wire;

messages! {
    DefineGitRemote = DefineGitRemote { folder, old_name, name, url }
    RemoveGitRemote = RemoveGitRemote { folder, name }
    FetchFromGit = FetchFromGit { folder, remotes, tags }
    FetchGitBranch = FetchGitBranch { folder, remote, branch }
    FindGitRemoteCommit = FindGitRemoteCommit { folder, remote, branch }
    PushToGit = PushToGit { folder, options }
}

wrapped! {
    Result<(), Error> = DefineGitRemoteAnswer { error }
    Result<(), Error> = RemoveGitRemoteAnswer { error }
    Option<Vec<FetchResult>> = FetchFromGitAnswer { fetched }
    Option<Result<(), Error>> = FetchGitBranchAnswer { ended }
    Option<Result<Option<String>, Error>> = FindGitRemoteCommitAnswer { commit }
    Option<GitPushed> = PushToGitAnswer { pushed }
}

wrapped! {
    Result<(), Error> = GitEnded { error }
    Vec<FetchResult> = GitFetches { fetches }
}

results! {
    Option<String> = GitRemoteCommit { hash }
}

messages! {
    FetchResult = GitFetch { remote, error, pruned }
    PushOptions = GitPushOptions { remote, spec, set_upstream, force, tag_mode, skip_hooks }
    PushRefResult = GitPushedRef { kind, from, reason, range }
}

choices! {
    Force = GitForce in git_force {
        None,
        Force,
        WithLease { branch, hash } as GitLease,
    }
}

values! {
    FetchTagsMode = GitFetchedTags {
        Default = Default,
        PruneTags = Prune,
        AllTags = All,
        NoTags = None,
    }
    PushRefType = GitPushedRefKind {
        Success = Success,
        ForcedUpdate = ForcedUpdate,
        Deleted = Deleted,
        NewRef = NewRef,
        Rejected = Rejected,
        UpToDate = UpToDate,
    }
}

impl Field<wire::GitPushed> for GitPushed {
    fn into_wire(self) -> wire::GitPushed {
        let Self { output: PushOutput { results, error }, commits } = self;
        wire::GitPushed { results: results.into_wire(), error, commits: commits.into_wire() }
    }

    fn from_wire(wire: wire::GitPushed) -> Result<Self, Unknown> {
        let wire::GitPushed { results, error, commits } = wire;
        Ok(Self { output: PushOutput { results: read(results, "results")?, error }, commits: read(commits, "commits")? })
    }
}
