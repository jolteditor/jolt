//! What Jolt and the worker of a project say to each other. The worker has the project's files and runs its programs, in Jolt
//! itself for a local project. `docs/remote.md` has the plan.
//!
//! `proto/worker.proto` defines the messages. The types made from it stay in this crate, which has a type of its own or of
//! `jolt-git` for each, so that a change of those doesn't change the messages.

mod client;
mod convert;
mod messages;
mod path;
mod pipe;
mod server;

pub use client::{Asked, Client, NoAnswer};
pub use messages::{
    AddWorktree, AddedWorktree, Answers, Ask, BranchInUse, Changes, ChangesByKind, DeleteUnchangedWorktree, DeleteWorktree, Deletion,
    FileInRepository, FileState, FindRepositories, FindRoots, Greeting, LocalBranch, MeasureWorktree, Origin, ReadBranches, ReadChanges,
    ReadCheckedOut, ReadFileState, ReadOrigin, ReadPending, ReadRefs, ReadRepositories, ReadWorktreeLoss, ReadWorktreePending, Refs,
    Repository, RepositoryAtHome, RepositoryStatus, Request, Worktree, WorktreeLoss, WorktreeOf,
};
pub use path::{Machine, MachinePath, WorkerPath};
pub use pipe::{Message, Pipe, delay, pipe};
pub use server::serve;

/// The types made from `proto/worker.proto`.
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
