//! How much of the computer is in use.

use jolt_env::resources::{self, Processes, Space};
use jolt_protocol::{MachineSpace, MachineUsage, ReadMachineUsage};

use crate::language_servers::Running;
use crate::path_buf;

pub fn usage(request: &ReadMachineUsage, servers: &Running) -> MachineUsage {
    let processes = Processes::now();
    let space = |space: Space| MachineSpace { used: space.used, total: space.total };
    MachineUsage {
        memory: resources::memory().map(space),
        disk: std::env::home_dir().and_then(|home| resources::disk(&home)).map(space),
        projects: request.projects.iter().map(|project| servers.memory(&path_buf(project), &processes)).collect(),
    }
}
