//! What Jolt and the worker of a project say to each other. The worker has the project's files and runs its programs, in Jolt
//! itself for a local project. `docs/remote.md` has the plan.
//!
//! The files in `proto` define the messages: `connection.proto` what every connection needs, `shared.proto` what several features
//! have, and some for each feature, such as `git.proto`. The types made from them stay in this crate. The others get types of
//! its own, of `jolt-git` or of `jolt-vcs-log`, so that a change of those doesn't change the messages.

mod client;
mod convert;
mod messages;
mod path;
mod pipe;
mod server;

pub use client::{Asked, Client, NoAnswer, Watching};
pub use messages::{
    AddGitWorktree, AddedGitWorktree, AnnotateGitFile, Answers, Ask, ChangeGitLogView, ChangedGitLogView, CheckGitIgnored,
    CheckGitLinearHistory, CheckGitRemote, CheckGitTracked, CompareGitRevisions, CountGitCommits, CountGitDivergence, DeleteGitWorktree,
    DeleteUnchangedGitWorktree, FileInGitRepository, FindGitCommits, FindGitCommittedPath, FindGitLastRevision, FindGitLogCommit,
    FindGitLogFragment, FindGitMergeBase, FindGitRemoteBranches, FindGitRepositories, FindGitRoots, FollowGitLogRows, GitBranchInUse,
    GitChanges, GitChangesByKind, GitFileHistory, GitFileState, GitHead, GitInfo, GitLogKept, GitLogRows, GitLogRowsWanted, GitLogState,
    GitLogView, GitLogViewChange, GitOrigin, GitRefs, GitRepository, GitRepositoryAtHome, GitRepositoryStatus, GitWorktree,
    GitWorktreeDeletion, GitWorktreeLoss, GitWorktreeOf, Greeting, HashGitContent, ListGitFolder, ListGitIgnoredPaths, ListGitRefs,
    ListGitRemotes, ListGitStashes, ListGitTrackedFiles, ListGitUnmergedBranches, ListGitUntrackedFiles, LocalGitBranch,
    MeasureGitWorktree, ReadGitChanges, ReadGitChangesToParents, ReadGitCheckedOut, ReadGitCommit, ReadGitCommitChanges,
    ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommits, ReadGitCommitsBetween, ReadGitContainingBranches,
    ReadGitCurrentBranches, ReadGitFileContent, ReadGitFileHistory, ReadGitFileModes, ReadGitFileRevisions, ReadGitFileState, ReadGitHead,
    ReadGitInfo, ReadGitLastMessage, ReadGitLogHashes, ReadGitLogRows, ReadGitLogUsers, ReadGitOrigin, ReadGitOutgoingCommits,
    ReadGitPending, ReadGitRefs, ReadGitRepositories, ReadGitSignatures, ReadGitStagedFile, ReadGitStatus, ReadGitWorktreeLoss,
    ReadGitWorktreePending, RefreshGitLog, Request, ResolveGitRevision, ShowGitLog, Watch, WatchGitLog,
};
pub use path::{Machine, MachinePath, WorkerPath};
pub use pipe::{Message, Pipe, delay, pipe};
pub use server::{Updates, serve};

/// The types made from the files in `proto`.
mod wire {
    #![allow(clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/jolt.worker.rs"));

    pub fn encoded(kind: envelope::Kind) -> crate::Message {
        prost::Message::encode_to_vec(&Envelope { kind: Some(kind) })
    }

    /// `None` for a kind of message that this version doesn't know.
    pub fn decoded(message: &[u8]) -> Result<Option<envelope::Kind>, prost::DecodeError> {
        <Envelope as prost::Message>::decode(message).map(|envelope| envelope.kind)
    }
}
