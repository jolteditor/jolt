//! The files and folders that the worker finds by their names.

use std::ops::Range;

use jolt_protocol::FoundFile;
use jolt_util::machine_path::{Machine, MachinePathBuf};

/// How many are asked for at a time.
pub(super) const PAGE: usize = 1000;

#[derive(Clone)]
pub(crate) struct FileItem {
    pub path: MachinePathBuf,
    pub name: String,
    pub folder: bool,
    /// How well it matches.
    pub weight: i32,
    /// The parts of the name that match.
    pub fragments: Vec<Range<usize>>,
}

impl FileItem {
    pub fn of(machine: &Machine, file: FoundFile) -> Self {
        Self { path: machine.path(&file.path), name: file.name, folder: file.is_folder, weight: file.weight, fragments: file.matches }
    }
}
