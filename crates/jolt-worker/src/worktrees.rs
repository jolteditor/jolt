//! The other worktrees of a project's repository: what is in them, making and deleting them.

use jolt_git::{Error, NewWorktree, Pending, Progress, Repository, WorktreeFailure};
use jolt_protocol::{
    AddWorktree, AddedWorktree, BranchInUse, DeleteUnchangedWorktree, DeleteWorktree, Deletion, ReadWorktreeLoss, ReadWorktreePending,
    WorkerPath, WorktreeLoss,
};

use crate::{disk_usage, git};

/// The worktree in `folder`, if it is one of the repository's beside its own folder.
fn worktree_in(repository: &Repository, folder: &WorkerPath) -> Option<jolt_git::Worktree> {
    let folder = folder.to_path_buf()?;
    repository.worktrees().into_iter().find(|worktree| worktree.path == folder && !worktree.is_main)
}

pub(crate) fn pending(request: &ReadWorktreePending) -> Option<Pending> {
    let repository = git::repository(&request.folder)?;
    let worktree = worktree_in(&repository, &request.worktree)?;
    repository.pending_in(&worktree, jolt_git::is_trusted(&worktree.path)).ok()
}

pub(crate) fn size(folder: &WorkerPath, progress: &Progress) -> Option<u64> {
    let folder = folder.to_path_buf()?;
    let others = Repository::locate(&folder).map(|repository| repository.worktrees_inside(&folder)).unwrap_or_default();
    disk_usage::size_of(&folder, &others, progress)
}

pub(crate) fn add(request: AddWorktree, progress: &Progress) -> AddedWorktree {
    let AddWorktree { folder, worktree, from, branch, is_trusted, shares_branch } = request;
    let (repository, worktree) = match (git::changeable(&folder), worktree.to_path_buf()) {
        (Ok(repository), Some(worktree)) => (repository, worktree),
        (Ok(_), None) => return AddedWorktree::Failed(Error(format!("{worktree} is not a path here"))),
        (Err(error), _) => return AddedWorktree::Failed(error),
    };
    let new = NewWorktree { folder: worktree.clone(), from, branch, is_trusted };
    match repository.add_worktree(&new, shares_branch, progress) {
        None => AddedWorktree::Cancelled,
        Some(Ok(())) => AddedWorktree::Made(WorkerPath::of_this_computer(&dunce::canonicalize(&worktree).unwrap_or(worktree))),
        Some(Err(WorktreeFailure::InUse { branch, folder, error })) => {
            AddedWorktree::InUse(BranchInUse { branch, folder: WorkerPath::of_this_computer(&folder), error })
        }
        Some(Err(WorktreeFailure::Other(error))) => AddedWorktree::Failed(error),
    }
}

pub(crate) fn loss(request: &ReadWorktreeLoss) -> Option<WorktreeLoss> {
    let repository = git::repository(&request.folder)?;
    let worktree = worktree_in(&repository, &request.worktree)?;
    let all = repository.worktrees();
    let is_shared = |branch: &str| all.iter().filter(|other| other.branch.as_deref() == Some(branch)).count() > 1;
    let can_go = |branch: &String| !is_shared(branch) && repository.default_branch().as_ref() != Some(branch);
    let only_there = repository.only_in_worktree(&worktree, jolt_git::is_trusted(&worktree.path));
    Some(WorktreeLoss {
        files: only_there.files,
        commits: only_there.commits,
        // Git takes those in its folder along.
        worktrees: all.iter().filter(|other| other.path != worktree.path && other.path.starts_with(&worktree.path)).count(),
        is_detached: worktree.branch.is_none(),
        branch: worktree.branch.filter(can_go),
    })
}

/// The repository, and its worktree in `folder`.
fn to_change(project: &WorkerPath, folder: &WorkerPath) -> Result<(Repository, jolt_git::Worktree), Error> {
    let repository = git::changeable(project)?;
    let worktree = worktree_in(&repository, folder).ok_or_else(|| Error(format!("{folder} is not a worktree of the repository")))?;
    Ok((repository, worktree))
}

pub(crate) fn delete(request: &DeleteWorktree) -> Result<(), Error> {
    let (repository, worktree) = to_change(&request.folder, &request.worktree)?;
    if request.files_first && worktree.path.exists() {
        std::fs::remove_dir_all(&worktree.path).map_err(|error| Error(error.to_string()))?;
    }
    repository.remove_worktree(&worktree.path)
}

pub(crate) fn delete_unchanged(request: &DeleteUnchangedWorktree) -> Deletion {
    let (repository, worktree) = match to_change(&request.folder, &request.worktree) {
        Ok(found) => found,
        Err(error) => return Deletion { is_gone: false, error: Some(error) },
    };
    let delete = || {
        if !repository.remove_unchanged_worktree(&worktree, &request.commit, jolt_git::is_trusted(&worktree.path))? {
            return Ok(());
        }
        // Another worktree that has the branch keeps it.
        let is_kept = |branch: &String| repository.worktrees().iter().any(|other| other.branch.as_ref() == Some(branch));
        match worktree.branch.as_ref().filter(|branch| request.with_branch && !is_kept(branch)) {
            Some(branch) => repository.delete_branch(branch, true).map_err(|error| Error(format!("{branch}: {error:?}"))),
            None => Ok(()),
        }
    };
    let error = delete().err();
    Deletion { is_gone: !worktree.path.exists(), error }
}
