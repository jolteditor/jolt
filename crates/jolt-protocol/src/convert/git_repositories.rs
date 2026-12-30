//! Those of `proto/git_repositories.proto`.

use jolt_git::{Change, CheckedOut, Error, FileStatus, Pending, RepositoryState, Status, StatusRecord};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    AddGitWorktree, AddedGitWorktree, CloneGitRepository, DeleteGitWorktree, DeleteUnchangedGitWorktree, FileInGitRepository,
    FindGitRepositories, FindGitRoots, GitBranchInUse, GitChanges, GitChangesByKind, GitFileState, GitOrigin, GitRefs, GitRepository,
    GitRepositoryAtHome, GitRepositoryStatus, GitSigning, GitWorktree, GitWorktreeDeletion, GitWorktreeLoss, GitWorktreeOf, LocalGitBranch,
    MeasureGitWorktree, ReadGitChanges, ReadGitCheckedOut, ReadGitCurrentBranches, ReadGitFileState, ReadGitOrigin, ReadGitPending,
    ReadGitRefs, ReadGitRepositories, ReadGitSigning, ReadGitWorktreeLoss, ReadGitWorktreePending,
};
use crate::path::WorkerPath;
use crate::wire;

/// Git's message.
impl Field<String> for Error {
    fn into_wire(self) -> String {
        self.0
    }

    fn from_wire(wire: String) -> Result<Self, Unknown> {
        Ok(Self(wire))
    }
}

/// Its error, if there was one.
impl Field<Option<String>> for Result<(), Error> {
    fn into_wire(self) -> Option<String> {
        self.err().into_wire()
    }

    fn from_wire(wire: Option<String>) -> Result<Self, Unknown> {
        Ok(wire.map_or(Ok(()), |error| Err(Error(error))))
    }
}

values! {
    RepositoryState = GitRepositoryState {
        Normal = Normal,
        Merging = Merging,
        Rebasing = Rebasing,
        Detached = Detached,
        Grafting = CherryPicking,
        Reverting = Reverting,
    }
    FileStatus = GitFileStatus {
        Modified = Modified,
        Added = Added,
        Deleted = Deleted,
        Conflict = Conflict,
    }
}

messages! {
    ReadGitCheckedOut = ReadGitCheckedOut { folder }
    CheckedOut = GitCheckedOut { state, branch, detached_hash, tag }
    ReadGitCurrentBranches = ReadGitCurrentBranches { folders }
    ReadGitPending = ReadGitPending { folder }
    Pending = GitPending { changed, to_push }
    ReadGitRepositories = ReadGitRepositories { folders, with_commits }
    GitRepository = GitRepository { root, branch, is_worktree, has_commits, shared, main_branch, worktrees, name }
    GitWorktree = GitWorktree { folder, branch, detached_hash, is_main, is_locked, is_there, message, last_used, is_merged, commit }
    ReadGitWorktreePending = ReadGitWorktreePending { folder, worktree }
    MeasureGitWorktree = MeasureGitWorktree { folder }
    ReadGitRefs = ReadGitRefs { folder }
    GitRefs = GitRefs { current, head, locals, remotes, tags, recent, has_remotes, default_branch }
    LocalGitBranch = LocalGitBranch { name, upstream, incoming, outgoing, worktree }
    AddGitWorktree = AddGitWorktree { folder, worktree, from, branch, is_trusted, shares_branch }
    GitBranchInUse = GitBranchInUse { branch, folder, error }
    ReadGitWorktreeLoss = ReadGitWorktreeLoss { folder, worktree }
    GitWorktreeLoss = GitWorktreeLoss { files, commits, worktrees, branch, is_detached }
    DeleteGitWorktree = DeleteGitWorktree { folder, worktree, files_first }
    DeleteUnchangedGitWorktree = DeleteUnchangedGitWorktree { folder, worktree, commit, with_branch }
    GitWorktreeDeletion = GitWorktreeDeletion { is_gone, error }
    ReadGitFileState = ReadGitFileState { path, known }
    FindGitRoots = FindGitRoots { paths }
    ReadGitSigning = ReadGitSigning { folder }
    GitSigning = GitSigning { is_on, key }
    GitFileState = GitFileState { is_folder, in_repository }
    FileInGitRepository = FileInGitRepository { root, path, is_tracked, is_untracked, is_ignored, is_conflicted, statuses, repository }
    GitRepositoryStatus = GitRepositoryStatus { state, has_changes, has_conflicts, has_stashes, has_commits, has_remotes }
    ReadGitOrigin = ReadGitOrigin { folder }
    GitOrigin = GitOrigin { branch, remote, worktree_of }
    GitWorktreeOf = GitWorktreeOf { shared, main }
    FindGitRepositories = FindGitRepositories {}
    GitRepositoryAtHome = GitRepositoryAtHome { folder, branch, last_used }
    ReadGitChanges = ReadGitChanges { folder, by_stage, unsaved, unsaved_staged }
    GitChanges = GitChanges { changes, prepared_message, commit_template, head }
    Status = GitStatus { changes, unversioned, ignored }
    Change = GitChange { path, status, old_path }
    StatusRecord = GitStatusRecord { index, work_tree, path, orig_path }
}

wrapped! {
    Option<CheckedOut> = ReadGitCheckedOutAnswer { checked_out }
    Vec<Option<String>> = ReadGitCurrentBranchesAnswer { branches }
    Option<String> = GitCurrentBranch { name }
    Option<Pending> = ReadGitPendingAnswer { pending }
    Option<Pending> = ReadGitWorktreePendingAnswer { pending }
    Option<u64> = MeasureGitWorktreeAnswer { size }
    Vec<Option<GitRepository>> = ReadGitRepositoriesAnswer { repositories }
    Option<GitRepository> = FoundGitRepository { repository }
    Option<GitRefs> = ReadGitRefsAnswer { refs }
    AddedGitWorktree = AddGitWorktreeAnswer { added }
    Option<GitWorktreeLoss> = ReadGitWorktreeLossAnswer { loss }
    Result<(), Error> = DeleteGitWorktreeAnswer { error }
    GitWorktreeDeletion = DeleteUnchangedGitWorktreeAnswer { deletion }
    GitFileState = ReadGitFileStateAnswer { state }
    Vec<Option<WorkerPath>> = FindGitRootsAnswer { roots }
    Option<GitSigning> = ReadGitSigningAnswer { signing }
    Option<WorkerPath> = FoundGitRoot { root }
    GitOrigin = ReadGitOriginAnswer { origin }
    Vec<GitRepositoryAtHome> = FindGitRepositoriesAnswer { repositories }
    Option<GitChanges> = ReadGitChangesAnswer { changes }
    Vec<StatusRecord> = GitStatusRecords { records }
}

impl Field<Option<wire::git_changes::Changes>> for Result<GitChangesByKind, String> {
    fn into_wire(self) -> Option<wire::git_changes::Changes> {
        Some(match self {
            Err(error) => wire::git_changes::Changes::Error(error),
            Ok(GitChangesByKind::Status(status)) => wire::git_changes::Changes::Status(status.into_wire()),
            Ok(GitChangesByKind::Records(records)) => wire::git_changes::Changes::Records(records.into_wire()),
        })
    }

    fn from_wire(wire: Option<wire::git_changes::Changes>) -> Result<Self, Unknown> {
        Ok(match wire.ok_or(NOT_KNOWN)? {
            wire::git_changes::Changes::Error(error) => Err(error),
            wire::git_changes::Changes::Status(status) => Ok(GitChangesByKind::Status(Field::from_wire(status)?)),
            wire::git_changes::Changes::Records(records) => Ok(GitChangesByKind::Records(Field::from_wire(records)?)),
        })
    }
}

impl Field<Option<wire::add_git_worktree_answer::Added>> for AddedGitWorktree {
    fn into_wire(self) -> Option<wire::add_git_worktree_answer::Added> {
        use wire::add_git_worktree_answer::Added;
        Some(match self {
            Self::Made(folder) => Added::Made(folder.into_wire()),
            Self::Cancelled => Added::Cancelled(wire::Cancelled {}),
            Self::InUse(in_use) => Added::InUse(in_use.into_wire()),
            Self::Failed(error) => Added::Error(error.into_wire()),
        })
    }

    fn from_wire(wire: Option<wire::add_git_worktree_answer::Added>) -> Result<Self, Unknown> {
        use wire::add_git_worktree_answer::Added;
        Ok(match wire.ok_or(NOT_KNOWN)? {
            Added::Made(folder) => Self::Made(Field::from_wire(folder)?),
            Added::Cancelled(wire::Cancelled {}) => Self::Cancelled,
            Added::InUse(in_use) => Self::InUse(Field::from_wire(in_use)?),
            Added::Error(error) => Self::Failed(Error(error)),
        })
    }
}

messages! {
    CloneGitRepository = CloneGitRepository { folder, url }
}

wrapped! {
    Option<Result<(), Error>> = CloneGitRepositoryAnswer { ended }
}
