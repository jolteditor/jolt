//! The requests about the computer that a worker runs on.

use crate::WorkerPath;

/// How much memory and disk space is in use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadMachineUsage {
    pub projects: Vec<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineUsage {
    pub memory: Option<MachineSpace>,
    /// The disk with the user's home folder.
    pub disk: Option<MachineSpace>,
    /// The memory of what runs for each of the projects, in bytes.
    pub projects: Vec<u64>,
}

/// Which folders the user trusts, in place of what was said before. Programs that a project's files name only run in those.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustFolders {
    pub everything: bool,
    /// What the user said about folders. The closest one counts for what is in them.
    pub trusted: Vec<WorkerPath>,
    pub not_trusted: Vec<WorkerPath>,
    /// Projects in these are trusted if nothing was said about them, also worktrees.
    pub locations: Vec<WorkerPath>,
    /// The folders that the worktrees of a repository share. Those are all trusted.
    pub with_worktrees: Vec<WorkerPath>,
}

/// In bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MachineSpace {
    pub used: u64,
    pub total: u64,
}

/// Describes the computer, and the user whom the worker runs as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DescribeMachine {}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MachineDescription {
    pub user: String,
    pub host: String,
    /// With its version, such as `Ubuntu 26.04`.
    pub system: String,
    pub home: Option<WorkerPath>,
    /// `/`, or the drives of Windows.
    pub roots: Vec<WorkerPath>,
}

/// Ends all terminals of the user, and the worker unless it runs inside Jolt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StopWorker {}
