//! The workers that Jolt brings to servers.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use sha2::{Digest as _, Sha256};

/// They are in the program, so that they fit it, also when an update has replaced its files while it runs.
static BUNDLED: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/workers.rs"));

/// Names a folder with others, for a Jolt that was built without them.
const FOLDER_VARIABLE: &str = "JOLT_WORKERS";

/// A worker for a kind of computer, compressed with gzip.
#[derive(Clone)]
pub struct WorkerFile {
    /// Of `packed`. A server keeps the worker by it.
    pub(crate) hash: String,
    pub(crate) packed: Arc<[u8]>,
}

impl WorkerFile {
    pub fn new(packed: impl Into<Arc<[u8]>>) -> Self {
        let packed = packed.into();
        let hash = Sha256::digest(&packed).iter().map(|byte| format!("{byte:02x}")).collect();
        Self { hash, packed }
    }
}

/// The worker for a system and a processor, as `uname` calls them.
pub fn worker_for(system: &str, processor: &str) -> Option<WorkerFile> {
    static WORKERS: [OnceLock<Option<WorkerFile>>; 2] = [const { OnceLock::new() }; 2];
    let index = match (system, processor) {
        ("Linux", "x86_64") => 0,
        ("Linux", "aarch64" | "arm64") => 1,
        _ => return None,
    };
    WORKERS[index].get_or_init(|| read(["x86_64", "aarch64"][index])).clone()
}

fn read(processor: &str) -> Option<WorkerFile> {
    if let Some((_, packed)) = BUNDLED.iter().find(|(name, _)| *name == processor) {
        return Some(WorkerFile::new(*packed));
    }
    let file = Path::new(&std::env::var_os(FOLDER_VARIABLE)?).join(format!("linux-{processor}.gz"));
    std::fs::read(&file).inspect_err(|error| log::error!("{}: {error}", file.display())).ok().map(WorkerFile::new)
}
