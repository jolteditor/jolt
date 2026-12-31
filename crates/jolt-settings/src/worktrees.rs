//! Which folders are worktrees of another folder's repository. Jolt's own.
//!
//! On this computer the folder tells. What the worker of a server told is kept with the recent projects, so that it is known before
//! there is a connection to the server.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

use jolt_git::LinkedWorktree;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use jolt_util::trusted_folders::SharedFolder;

/// The repository that a folder is another worktree of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeOf {
    /// The folder with what its worktrees share; none for a folder that only claims to be a worktree.
    pub shared: SharedFolder,
    /// The repository's own folder. A bare one has none.
    pub main: Option<MachinePathBuf>,
}

/// The worktrees on servers.
static TOLD: LazyLock<RwLock<HashMap<MachinePathBuf, WorktreeOf>>> = LazyLock::new(|| RwLock::new(crate::recent_projects::worktrees()));

/// What a server's worker told of the folder.
pub(crate) fn told_of(folder: &MachinePath) -> Option<WorktreeOf> {
    TOLD.read().unwrap_or_else(PoisonError::into_inner).get(folder).cloned()
}

/// Takes in what the worker of a server tells of a folder there: the repository, if the folder is a worktree of another's. Whether
/// that is new.
pub fn told(folder: &MachinePath, worktree: Option<WorktreeOf>) -> bool {
    if folder.as_local().is_some() || told_of(folder) == worktree {
        return false;
    }
    {
        let mut told = TOLD.write().unwrap_or_else(PoisonError::into_inner);
        match worktree {
            Some(worktree) => _ = told.insert(folder.to_owned(), worktree),
            None => _ = told.remove(folder),
        }
    }
    crate::recent_projects::worktree_told(folder);
    true
}

/// The folder that the worktree in `folder` shares with the others of its repository. None if it isn't a worktree of another folder's.
pub fn shared_by(folder: &MachinePath) -> Option<SharedFolder> {
    match folder.as_local() {
        Some(folder) => LinkedWorktree::at(folder).map(|worktree| worktree.shared.map(Into::into)),
        None => told_of(folder).map(|worktree| worktree.shared),
    }
}

/// The own folder of the repository that the project in `folder` is another worktree of.
pub fn main_of(folder: &MachinePath) -> Option<MachinePathBuf> {
    match folder.as_local() {
        Some(folder) => LinkedWorktree::main_of(folder).map(Into::into),
        None => told_of(folder)?.main,
    }
}

#[cfg(test)]
#[test]
fn a_server_tells_of_its_worktrees() {
    let (side, app) = (MachinePathBuf::from("ssh://build-of-worktrees/app-side"), MachinePathBuf::from("ssh://build-of-worktrees/app"));
    let of = WorktreeOf { shared: Some(app.join(".git")), main: Some(app.clone()) };
    assert_eq!((shared_by(&side), main_of(&side)), (None, None));
    assert!(told(&side, Some(of.clone())));
    assert!(!told(&side, Some(of.clone())), "it is known");
    assert_eq!((shared_by(&side), main_of(&side)), (Some(of.shared.clone()), Some(app)));
    assert!(told(&side, None));
    assert_eq!(main_of(&side), None);
    assert!(!told("/somewhere/here".as_ref(), Some(of)), "a folder of this computer tells by itself");
}
