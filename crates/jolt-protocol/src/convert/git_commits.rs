//! Those of `proto/git_commits.proto`.

use std::collections::HashMap;

use jolt_git::{Change, Commit, CommitDetails, CommitHash, Error, Signature, Unverified};
use jolt_vcs_log::NotLinear;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    CheckGitLinearHistory, CheckGitMergeConflicts, CompareGitRevisions, CountGitCommits, CountGitDivergence, FindGitCommits,
    FindGitRemoteBranches, GitReceivedCommits, ReadGitChangesToParents, ReadGitCommit, ReadGitCommitChanges, ReadGitCommitDetails,
    ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommits, ReadGitCommitsBetween, ReadGitContainingBranches, ReadGitLastMessage,
    ReadGitOutgoingCommits, ReadGitReceivedCommits, ReadGitSignatures, ResolveGitRevision,
};
use crate::wire;

messages! {
    ReadGitCommits = ReadGitCommits { folder, hashes }
    Commit = GitCommit {
        hash, parents, author, author_email, author_time, committer, committer_email, commit_time, subject, message,
    }
    ReadGitContainingBranches = ReadGitContainingBranches { folder, hashes }
    CheckGitLinearHistory = CheckGitLinearHistory { folder, hashes }
}

wrapped! {
    Vec<Commit> = ReadGitCommitsAnswer { commits }
    Vec<String> = GitBranchNames { names }
    Vec<Vec<String>> = ReadGitContainingBranchesAnswer { commits }
    Option<NotLinear> = CheckGitLinearHistoryAnswer { problem }
}

impl Field<wire::check_git_linear_history_answer::Problem> for NotLinear {
    fn into_wire(self) -> wire::check_git_linear_history_answer::Problem {
        use wire::check_git_linear_history_answer::Problem;
        match self {
            Self::RootOrMerge { hash, parents } => {
                Problem::RootOrMerge(wire::GitRootOrMerge { hash: hash.into_wire(), parents: parents.into_wire() })
            }
            Self::NotInHead(hash) => Problem::NotInHead(hash.into_wire()),
        }
    }

    fn from_wire(wire: wire::check_git_linear_history_answer::Problem) -> Result<Self, Unknown> {
        use wire::check_git_linear_history_answer::Problem;
        Ok(match wire {
            Problem::RootOrMerge(wire::GitRootOrMerge { hash, parents }) => {
                Self::RootOrMerge { hash: read(hash, "hash")?, parents: read(parents, "parents")? }
            }
            Problem::NotInHead(hash) => Self::NotInHead(CommitHash::from_bytes(&hash).ok_or(NOT_KNOWN)?),
        })
    }
}

messages! {
    ReadGitCommitChanges = ReadGitCommitChanges { folder, hash }
    ReadGitChangesToParents = ReadGitChangesToParents { folder, hash, parents }
    CompareGitRevisions = CompareGitRevisions { folder, from, to, paths }
    ReadGitCommit = ReadGitCommit { folder, revision }
    ReadGitCommitDetails = ReadGitCommitDetails { folder, hash }
    ReadGitCommitsBetween = ReadGitCommitsBetween { folder, from, to }
    ReadGitOutgoingCommits = ReadGitOutgoingCommits { folder, source, target, remote, new_branch }
    FindGitCommits = FindGitCommits { folder, hashes }
    ReadGitCommitMessages = ReadGitCommitMessages { folder, commits }
    ReadGitCommitSubjects = ReadGitCommitSubjects { folder, commits }
    ReadGitLastMessage = ReadGitLastMessage { folder }
    ReadGitSignatures = ReadGitSignatures { folder, hashes }
    ResolveGitRevision = ResolveGitRevision { folder, revision }
    CountGitCommits = CountGitCommits { folder, range }
    CountGitDivergence = CountGitDivergence { folder, left, right }
    FindGitRemoteBranches = FindGitRemoteBranches { folder, hash }
}

results! {
    Vec<Change> = ReadGitCommitChangesAnswer { changes }
    Vec<Vec<Change>> = ReadGitChangesToParentsAnswer { parents }
    Vec<Change> = CompareGitRevisionsAnswer { changes }
    Option<Commit> = ReadGitCommitAnswer { commit }
    CommitDetails = ReadGitCommitDetailsAnswer { details }
    Vec<Commit> = ReadGitCommitsBetweenAnswer { commits }
    Vec<Commit> = ReadGitOutgoingCommitsAnswer { commits }
    HashMap<String, String> = FindGitCommitsAnswer { commits }
    HashMap<String, String> = ReadGitCommitMessagesAnswer { messages }
    Vec<String> = ReadGitCommitSubjectsAnswer { subjects }
    String = ReadGitLastMessageAnswer { message }
    HashMap<String, Signature> = ReadGitSignaturesAnswer { signatures }
}

wrapped! {
    Option<String> = ResolveGitRevisionAnswer { hash }
    Option<usize> = CountGitCommitsAnswer { count }
    Option<(usize, usize)> = CountGitDivergenceAnswer { counts }
    Vec<String> = FindGitRemoteBranchesAnswer { branches }
}

values! {
    Unverified = GitNotVerified {
        Unknown = Unknown,
        Expired = Expired,
        ExpiredKey = ExpiredKey,
        RevokedKey = RevokedKey,
        CannotVerify = CannotVerify,
    }
}

messages! {
    CommitDetails = GitCommitDetails { committer, committer_email, commit_time, message }
}

wrapped! {
    Vec<Change> = GitChangeList { changes }
}

impl Field<wire::GitDivergence> for (usize, usize) {
    fn into_wire(self) -> wire::GitDivergence {
        wire::GitDivergence { left: self.0.into_wire(), right: self.1.into_wire() }
    }

    fn from_wire(wire: wire::GitDivergence) -> Result<Self, Unknown> {
        Ok((read(wire.left, "left")?, read(wire.right, "right")?))
    }
}

impl Field<Vec<wire::GitSignature>> for HashMap<String, Signature> {
    fn into_wire(self) -> Vec<wire::GitSignature> {
        use wire::git_signature::Kind;
        let kind = |signature| match signature {
            Signature::Verified { signer, fingerprint } => Kind::Verified(wire::GitSigner { signer, fingerprint }),
            Signature::NotVerified(why) => Kind::NotVerified(why.into_wire()),
            Signature::Bad => Kind::Bad(wire::GitBadSignature {}),
        };
        self.into_iter().map(|(hash, signature)| wire::GitSignature { hash, kind: Some(kind(signature)) }).collect()
    }

    fn from_wire(wire: Vec<wire::GitSignature>) -> Result<Self, Unknown> {
        use wire::git_signature::Kind;
        let signature = |kind| {
            Ok(match kind {
                Kind::Verified(wire::GitSigner { signer, fingerprint }) => Signature::Verified { signer, fingerprint },
                Kind::NotVerified(why) => Signature::NotVerified(read(why, "not_verified")?),
                Kind::Bad(_) => Signature::Bad,
            })
        };
        wire.into_iter().map(|wire| Ok((wire.hash, signature(wire.kind.ok_or(Unknown("kind"))?)?))).collect()
    }
}

messages! {
    CheckGitMergeConflicts = CheckGitMergeConflicts { folder, base, current }
}

wrapped! {
    bool = CheckGitMergeConflictsAnswer { has_conflicts }
}

messages! {
    ReadGitReceivedCommits = ReadGitReceivedCommits { folder, start, end, paths }
}

wrapped! {
    Option<GitReceivedCommits> = ReadGitReceivedCommitsAnswer { received }
}

messages! {
    GitReceivedCommits = GitReceivedCommits { commits, files, matching }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_keeps_commits_from_being_changed_arrives() {
        let hash = CommitHash::parse("12ab").unwrap();
        for problem in [None, Some(NotLinear::RootOrMerge { hash, parents: 2 }), Some(NotLinear::NotInHead(hash))] {
            let wire: wire::CheckGitLinearHistoryAnswer = problem.into_wire();
            assert_eq!(Option::<NotLinear>::from_wire(wire), Ok(problem));
        }
    }
}
