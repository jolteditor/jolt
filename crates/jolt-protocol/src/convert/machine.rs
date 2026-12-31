//! Those of `proto/machine.proto`.

use super::{Field, Unknown, read};
use crate::messages::{DescribeMachine, MachineDescription, MachineSpace, MachineUsage, ReadMachineUsage, StopWorker, TrustFolders};
use crate::wire;

messages! {
    ReadMachineUsage = ReadMachineUsage { projects }
    MachineUsage = ReadMachineUsageAnswer { memory, disk, projects }
    MachineSpace = MachineSpace { used, total }
    TrustFolders = TrustFolders { everything, trusted, not_trusted, locations, with_worktrees }
    DescribeMachine = DescribeMachine {}
    StopWorker = StopWorker {}
    MachineDescription = MachineDescription { user, host, system, home, roots }
}

impl Field<wire::StopWorkerAnswer> for () {
    fn into_wire(self) -> wire::StopWorkerAnswer {
        wire::StopWorkerAnswer {}
    }

    fn from_wire(_: wire::StopWorkerAnswer) -> Result<Self, Unknown> {
        Ok(())
    }
}

impl Field<wire::TrustFoldersAnswer> for () {
    fn into_wire(self) -> wire::TrustFoldersAnswer {
        wire::TrustFoldersAnswer {}
    }

    fn from_wire(_: wire::TrustFoldersAnswer) -> Result<Self, Unknown> {
        Ok(())
    }
}
