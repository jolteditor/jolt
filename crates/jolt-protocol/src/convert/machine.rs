//! Those of `proto/machine.proto`.

use super::{Field, Unknown, read};
use crate::messages::{DescribeMachine, MachineDescription, MachineSpace, MachineUsage, ReadMachineUsage, TrustFolders};
use crate::wire;

messages! {
    ReadMachineUsage = ReadMachineUsage { projects }
    MachineUsage = ReadMachineUsageAnswer { memory, disk, projects }
    MachineSpace = MachineSpace { used, total }
    TrustFolders = TrustFolders { everything, trusted, not_trusted, locations, with_worktrees }
    DescribeMachine = DescribeMachine {}
    MachineDescription = MachineDescription { user, host, system, home, roots }
}

impl Field<wire::TrustFoldersAnswer> for () {
    fn into_wire(self) -> wire::TrustFoldersAnswer {
        wire::TrustFoldersAnswer {}
    }

    fn from_wire(_: wire::TrustFoldersAnswer) -> Result<Self, Unknown> {
        Ok(())
    }
}
