//! Those of `proto/machine.proto`.

use super::{Field, Unknown, read};
use crate::messages::{MachineSpace, MachineUsage, ReadMachineUsage};
use crate::wire;

messages! {
    ReadMachineUsage = ReadMachineUsage { projects }
    MachineUsage = ReadMachineUsageAnswer { memory, disk, projects }
    MachineSpace = MachineSpace { used, total }
}
