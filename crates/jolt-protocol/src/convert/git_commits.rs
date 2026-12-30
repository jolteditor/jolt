//! Those of `proto/git_commits.proto`.

use jolt_git::{Commit, CommitHash};
use jolt_vcs_log::NotLinear;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{CheckGitLinearHistory, ReadGitCommits, ReadGitContainingBranches};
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
