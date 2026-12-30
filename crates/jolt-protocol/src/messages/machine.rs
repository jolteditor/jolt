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

/// In bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MachineSpace {
    pub used: u64,
    pub total: u64,
}
