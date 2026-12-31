//! Which folders are trusted here, as the Jolts that are connected say. What is trusted in one of them is trusted for all: they are
//! the same user's, who may run any program.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};

use jolt_git::LinkedWorktree;
use jolt_protocol::{TrustFolders, WorkerPath};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use jolt_util::trusted_folders::TrustedFolders;

/// What each session has said. `None` is for one that trusts every folder.
static TOLD: RwLock<BTreeMap<u64, Option<TrustedFolders>>> = RwLock::new(BTreeMap::new());

/// Trusts no folder unless a Jolt says so. Before this and before any has said something, all are trusted, as tests need it.
pub fn trust_nothing_untold() {
    jolt_git::set_trust_check(is_trusted);
}

fn is_trusted(path: &Path) -> bool {
    let worktree = |folder: &MachinePath| LinkedWorktree::at(folder.as_local()?).map(|worktree| worktree.shared.map(Into::into));
    let is_trusted = |folders: &Option<TrustedFolders>| {
        folders.as_ref().is_none_or(|folders| folders.state(MachinePath::new(path), worktree) == Some(true))
    };
    TOLD.read().unwrap_or_else(PoisonError::into_inner).values().any(is_trusted)
}

/// What a session has said, which is forgotten with it.
pub(crate) struct Trust(u64);

impl Default for Trust {
    fn default() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed))
    }
}

impl Trust {
    pub fn set(&self, told: TrustFolders) {
        let known = |paths: Vec<WorkerPath>| paths.into_iter().map(|path| MachinePathBuf::on(&Machine::Local, &path));
        let answers = known(told.trusted).map(|folder| (folder, true)).chain(known(told.not_trusted).map(|folder| (folder, false)));
        let folders = TrustedFolders {
            projects: answers.collect(),
            locations: known(told.locations).collect(),
            worktrees: known(told.with_worktrees).collect(),
        };
        let folders = (!told.everything).then_some(folders);
        if folders.is_some() {
            trust_nothing_untold();
        }
        TOLD.write().unwrap_or_else(PoisonError::into_inner).insert(self.0, folders);
    }
}

impl Drop for Trust {
    fn drop(&mut self) {
        TOLD.write().unwrap_or_else(PoisonError::into_inner).remove(&self.0);
    }
}
