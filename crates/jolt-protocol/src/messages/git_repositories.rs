//! What Jolt asks about Git, and to do with it: `proto/git_repositories.proto`.

use std::path::PathBuf;
use std::time::SystemTime;

use jolt_git::{Error, FileStatus, RepositoryState, Status, StatusRecord};

use crate::WorkerPath;

/// What the project's repository has checked out. `None` without a repository, or in a project that isn't trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCheckedOut {
    pub folder: WorkerPath,
}

/// The changes in the project's repository, and what a commit's message starts with. `None` as above.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitChanges {
    pub folder: WorkerPath,
    /// Whether the staging area is used.
    pub by_stage: bool,
    /// Files whose text in the editor isn't saved, so that they are changed whatever is on the disk.
    pub unsaved: Vec<WorkerPath>,
    /// The same for texts of the staging area.
    pub unsaved_staged: Vec<WorkerPath>,
}

/// The branches that projects have checked out: for each folder, in the same order. `None` without a repository or without a
/// branch. No git runs for it, so projects that aren't trusted have one, too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitCurrentBranches {
    pub folders: Vec<WorkerPath>,
}

/// How much there is to commit and to push in a project. `None` as for [`ReadGitCheckedOut`], or if git has an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitPending {
    pub folder: WorkerPath,
}

/// The repositories that projects are in, with their worktrees: for each folder, in the same order. It is read from their
/// files, so projects that aren't trusted have it, too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitRepositories {
    pub folders: Vec<WorkerPath>,
    /// Whether git runs to tell which worktrees are merged. It doesn't in projects that aren't trusted.
    pub with_commits: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepository {
    /// The top folder of its files, which the project may be in.
    pub root: WorkerPath,
    pub branch: Option<String>,
    /// Whether `root` is another worktree, not the repository's own folder.
    pub is_worktree: bool,
    /// Whether it has a commit that a worktree can start from.
    pub has_commits: bool,
    /// The folder with what all worktrees share, such as the branches.
    pub shared: WorkerPath,
    /// The branch that others are merged into. Only with commits, and if that can be told.
    pub main_branch: Option<String>,
    /// Its own folder first, and the others by their paths.
    pub worktrees: Vec<GitWorktree>,
    /// The name of its own folder, or of a bare repository's.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorktree {
    pub folder: WorkerPath,
    pub branch: Option<String>,
    /// Without a branch: the start of the commit's hash.
    pub detached_hash: Option<String>,
    /// Whether it is the repository's own folder.
    pub is_main: bool,
    /// Git keeps it though its folder isn't there, and doesn't delete it.
    pub is_locked: bool,
    /// Whether it can be opened. One on a drive that isn't connected can't.
    pub is_there: bool,
    /// The first line of the message of its last commit. Without git, of what was committed there last.
    pub message: Option<String>,
    /// When files were last checked out, added or committed.
    pub last_used: Option<SystemTime>,
    /// Whether the main branch has all its commits. Only with commits.
    pub is_merged: bool,
    /// The hash of its last commit. Only with commits.
    pub commit: Option<String>,
}

/// How much there is to commit, new files too, and to push in another worktree of the project's repository. The project is
/// trusted, but the worktree need not be: git runs nothing of its own there then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitWorktreePending {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
}

/// How many bytes of the disk the files of a worktree take, without those of other worktrees in its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasureGitWorktree {
    pub folder: WorkerPath,
}

/// Makes a worktree of the project's repository. Cancelled, it takes away what it had made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddGitWorktree {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
    /// The branch that it has checked out, or a tag with `refs/tags/`. For a new branch, the whole name of what that starts from.
    pub from: String,
    /// The name of a new branch.
    pub branch: Option<String>,
    /// Whether what is checked out may name programs that git then runs.
    pub is_trusted: bool,
    /// Whether a branch is checked out that another worktree has.
    pub shares_branch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddedGitWorktree {
    /// Its folder as the system has it.
    Made(WorkerPath),
    Cancelled,
    InUse(GitBranchInUse),
    Failed(Error),
}

/// Another worktree has the branch checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitBranchInUse {
    pub branch: String,
    pub folder: WorkerPath,
    pub error: Error,
}

/// What is gone with another worktree of the project's repository if it is deleted. `None` if the repository doesn't have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitWorktreeLoss {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitWorktreeLoss {
    /// Files with changes, and new ones that git doesn't ignore.
    pub files: usize,
    /// Commits that no other branch, remote branch or tag has.
    pub commits: usize,
    /// How many other worktrees are in its folder.
    pub worktrees: usize,
    /// Its branch, if that can be deleted too: no other worktree has it, and it isn't the default one.
    pub branch: Option<String>,
    /// Whether it has no branch, so that its commits are lost.
    pub is_detached: bool,
}

/// Deletes another worktree of the project's repository with all that is in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteGitWorktree {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
    /// Whether its files are deleted without git first: on Windows git can't delete those that a program had open just before.
    pub files_first: bool,
}

/// Deletes another worktree if nothing in it has changed and `commit` is still its last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteUnchangedGitWorktree {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
    pub commit: String,
    /// Whether its branch is deleted too, unless another worktree has it.
    pub with_branch: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitWorktreeDeletion {
    /// It can be gone though there is an error, if its branch is still there.
    pub is_gone: bool,
    pub error: Option<Error>,
}

/// What a file or folder is, and what git has of it, for the actions on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitFileState {
    pub path: WorkerPath,
    /// A repository whose own state is known. It is left out for what is in it.
    pub known: Option<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitFileState {
    pub is_folder: bool,
    /// `None` as for [`ReadGitCheckedOut`].
    pub in_repository: Option<FileInGitRepository>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInGitRepository {
    pub root: WorkerPath,
    /// From the root. Empty for the root.
    pub path: PathBuf,
    /// A folder always is.
    pub is_tracked: bool,
    pub is_untracked: bool,
    pub is_ignored: bool,
    pub is_conflicted: bool,
    /// What has changed about the file, or about any file in the folder.
    pub statuses: Vec<FileStatus>,
    /// `None` if it is known.
    pub repository: Option<GitRepositoryStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GitRepositoryStatus {
    pub state: RepositoryState,
    /// Whether any file has changed (`ChangeListManager.getAllChanges`).
    pub has_changes: bool,
    pub has_conflicts: bool,
    /// `GitStashTracker.isNotEmpty`
    pub has_stashes: bool,
    pub has_commits: bool,
    pub has_remotes: bool,
}

/// The folders of the repositories that files or folders are in: for each path, in the same order. `None` as for
/// [`ReadGitCheckedOut`]. No git runs for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitRoots {
    pub paths: Vec<WorkerPath>,
}

/// The branches and tags of the project's repository. `None` as for [`ReadGitCheckedOut`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitRefs {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitRefs {
    pub current: Option<String>,
    /// The hash of the commit that is checked out. `None` before the first one.
    pub head: Option<String>,
    pub locals: Vec<LocalGitBranch>,
    pub remotes: Vec<String>,
    pub tags: Vec<String>,
    /// The branches that were checked out before, the last one first.
    pub recent: Vec<String>,
    pub has_remotes: bool,
    /// The branch that the remote repository `origin` has checked out.
    pub default_branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalGitBranch {
    pub name: String,
    pub upstream: Option<String>,
    /// How many commits only the upstream has.
    pub incoming: usize,
    /// How many commits only the branch has.
    pub outgoing: usize,
    /// The folder of another worktree that has it checked out.
    pub worktree: Option<WorkerPath>,
}

/// What the files of a project say about where it is from, for the question whether to trust it. Nobody has looked whether it
/// is true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitOrigin {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitOrigin {
    pub branch: Option<String>,
    /// The address of the remote repository.
    pub remote: Option<String>,
    /// `None` for a repository's own folder, and without a repository.
    pub worktree_of: Option<GitWorktreeOf>,
}

/// The repository that a folder is another worktree of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWorktreeOf {
    /// As in [`GitRepository`]. `None` if the folder only claims to be a worktree.
    pub shared: Option<WorkerPath>,
    /// The repository's own folder. A bare one has none.
    pub main: Option<WorkerPath>,
}

/// Looks for repositories below the user's home folder, which takes seconds. The last changed is the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindGitRepositories {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRepositoryAtHome {
    pub folder: WorkerPath,
    pub branch: Option<String>,
    pub last_used: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitChanges {
    /// Git's message, if it had an error.
    pub changes: Result<GitChangesByKind, String>,
    /// The message that git prepared for a merge.
    pub prepared_message: Option<String>,
    pub commit_template: Option<String>,
    /// The hash of the commit that is checked out.
    pub head: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitChangesByKind {
    Status(Status),
    /// With the state of each file in the staging area.
    Records(Vec<StatusRecord>),
}

/// Clones a repository into a new folder; nothing if it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneGitRepository {
    pub folder: WorkerPath,
    pub url: String,
}

/// Whether git signs the commits of the repository that a folder is in. Answered with none outside a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadGitSigning {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitSigning {
    pub is_on: bool,
    pub key: Option<String>,
}
