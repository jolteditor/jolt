//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use std::path::PathBuf;
use std::time::SystemTime;

use jolt_git::{CheckedOut, Error, FileStatus, Pending, Progress, RepositoryState, Status, StatusRecord};

use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::wire;

/// A request, with the type of its answer.
pub trait Ask: Into<Request> + 'static {
    /// Its name in `worker.proto`.
    const NAME: &'static str;
    /// Whether it changes something. The worker completes it then, unless it is cancelled on purpose.
    const CHANGES: bool;
    type Answer: Send + 'static;

    /// Its answer in a response. `None` for the answer to another request.
    #[doc(hidden)]
    fn answer(response: Response) -> Option<Self::Answer>;
}

macro_rules! is_change {
    () => {
        false
    };
    (changes) => {
        true
    };
}

macro_rules! requests {
    ($($name:ident = $wire_name:literal -> $answer:ty $(, $changes:ident)?;)*) => {
        /// What Jolt can ask a worker for.
        #[derive(Clone, Debug)]
        pub enum Request {
            $($name($name),)*
        }

        /// What a worker can answer.
        #[doc(hidden)]
        #[derive(Debug)]
        pub enum Response {
            $($name($answer),)*
        }

        impl Request {
            /// All that this version knows, by their names in `worker.proto`.
            pub(crate) const NAMES: &[&str] = &[$($wire_name,)*];

            /// [`Ask::CHANGES`]
            pub(crate) fn changes(&self) -> bool {
                match self {
                    $(Self::$name(_) => $name::CHANGES,)*
                }
            }

            pub(crate) fn encoded(self) -> wire::request::Kind {
                match self {
                    $(Self::$name(request) => wire::request::Kind::$name(request.into_wire()),)*
                }
            }

            pub(crate) fn decoded(kind: wire::request::Kind) -> Result<Self, Unknown> {
                Ok(match kind {
                    $(wire::request::Kind::$name(request) => Self::$name(Field::from_wire(request)?),)*
                })
            }
        }

        impl Response {
            pub(crate) fn encoded(self) -> wire::response::Kind {
                match self {
                    $(Self::$name(answer) => wire::response::Kind::$name(answer.into_wire()),)*
                }
            }

            /// `None` for what is no answer.
            pub(crate) fn decoded(kind: wire::response::Kind) -> Result<Option<Self>, Unknown> {
                Ok(match kind {
                    $(wire::response::Kind::$name(answer) => Some(Self::$name(Field::from_wire(answer)?)),)*
                    wire::response::Kind::NotSupported(_) | wire::response::Kind::Invalid(_) => None,
                })
            }
        }

        /// How a worker answers. A request without an answer doesn't compile. The functions have the names of the requests. They may
        /// give any answer once the request is cancelled.
        #[allow(non_snake_case)]
        pub trait Answers: Send + Sync + 'static {
            $(fn $name(&self, request: $name, progress: &Progress) -> $answer;)*

            #[doc(hidden)]
            fn answer(&self, request: Request, progress: &Progress) -> Response {
                match request {
                    $(Request::$name(request) => Response::$name(self.$name(request, progress)),)*
                }
            }
        }

        /// A worker that is asked for nothing.
        #[cfg(test)]
        pub(crate) struct Unasked;

        #[cfg(test)]
        #[allow(non_snake_case)]
        impl Answers for Unasked {
            $(fn $name(&self, request: $name, _: &Progress) -> $answer {
                panic!("{request:?}")
            })*
        }

        $(
            impl Ask for $name {
                const NAME: &'static str = $wire_name;
                const CHANGES: bool = is_change!($($changes)?);
                type Answer = $answer;

                fn answer(response: Response) -> Option<$answer> {
                    #[allow(unreachable_patterns)]
                    match response {
                        Response::$name(answer) => Some(answer),
                        _ => None,
                    }
                }
            }

            impl From<$name> for Request {
                fn from(request: $name) -> Self {
                    Self::$name(request)
                }
            }
        )*
    };
}

requests! {
    ReadCheckedOut = "read_checked_out" -> Option<CheckedOut>;
    ReadChanges = "read_changes" -> Option<Changes>;
    ReadBranches = "read_branches" -> Vec<Option<String>>;
    ReadPending = "read_pending" -> Option<Pending>;
    ReadRepositories = "read_repositories" -> Vec<Option<Repository>>;
    ReadOrigin = "read_origin" -> Origin;
    FindRepositories = "find_repositories" -> Vec<RepositoryAtHome>;
    ReadWorktreePending = "read_worktree_pending" -> Option<Pending>;
    MeasureWorktree = "measure_worktree" -> Option<u64>;
    ReadRefs = "read_refs" -> Option<Refs>;
    AddWorktree = "add_worktree" -> AddedWorktree, changes;
    ReadWorktreeLoss = "read_worktree_loss" -> Option<WorktreeLoss>;
    DeleteWorktree = "delete_worktree" -> Result<(), Error>, changes;
    DeleteUnchangedWorktree = "delete_unchanged_worktree" -> Deletion, changes;
    ReadFileState = "read_file_state" -> FileState;
    FindRoots = "find_roots" -> Vec<Option<WorkerPath>>;
}

/// What the project's repository has checked out. `None` without a repository, or in a project that isn't trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadCheckedOut {
    pub folder: WorkerPath,
}

/// The changes in the project's repository, and what a commit's message starts with. `None` as above.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadChanges {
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
pub struct ReadBranches {
    pub folders: Vec<WorkerPath>,
}

/// How much there is to commit and to push in a project. `None` as for [`ReadCheckedOut`], or if git has an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPending {
    pub folder: WorkerPath,
}

/// The repositories that projects are in, with their worktrees: for each folder, in the same order. It is read from their
/// files, so projects that aren't trusted have it, too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadRepositories {
    pub folders: Vec<WorkerPath>,
    /// Whether git runs to tell which worktrees are merged. It doesn't in projects that aren't trusted.
    pub with_commits: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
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
    pub worktrees: Vec<Worktree>,
    /// The name of its own folder, or of a bare repository's.
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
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
pub struct ReadWorktreePending {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
}

/// How many bytes of the disk the files of a worktree take, without those of other worktrees in its folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasureWorktree {
    pub folder: WorkerPath,
}

/// Makes a worktree of the project's repository. Cancelled, it takes away what it had made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddWorktree {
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
pub enum AddedWorktree {
    /// Its folder as the system has it.
    Made(WorkerPath),
    Cancelled,
    InUse(BranchInUse),
    Failed(Error),
}

/// Another worktree has the branch checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchInUse {
    pub branch: String,
    pub folder: WorkerPath,
    pub error: Error,
}

/// What is gone with another worktree of the project's repository if it is deleted. `None` if the repository doesn't have it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadWorktreeLoss {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeLoss {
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
pub struct DeleteWorktree {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
    /// Whether its files are deleted without git first: on Windows git can't delete those that a program had open just before.
    pub files_first: bool,
}

/// Deletes another worktree if nothing in it has changed and `commit` is still its last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeleteUnchangedWorktree {
    pub folder: WorkerPath,
    pub worktree: WorkerPath,
    pub commit: String,
    /// Whether its branch is deleted too, unless another worktree has it.
    pub with_branch: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Deletion {
    /// It can be gone though there is an error, if its branch is still there.
    pub is_gone: bool,
    pub error: Option<Error>,
}

/// What a file or folder is, and what git has of it, for the actions on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadFileState {
    pub path: WorkerPath,
    /// A repository whose own state is known. It is left out for what is in it.
    pub known: Option<WorkerPath>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileState {
    pub is_folder: bool,
    /// `None` as for [`ReadCheckedOut`].
    pub in_repository: Option<FileInRepository>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInRepository {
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
    pub repository: Option<RepositoryStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepositoryStatus {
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
/// [`ReadCheckedOut`]. No git runs for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindRoots {
    pub paths: Vec<WorkerPath>,
}

/// The branches and tags of the project's repository. `None` as for [`ReadCheckedOut`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadRefs {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    pub current: Option<String>,
    /// The hash of the commit that is checked out. `None` before the first one.
    pub head: Option<String>,
    pub locals: Vec<LocalBranch>,
    pub remotes: Vec<String>,
    pub tags: Vec<String>,
    /// The branches that were checked out before, the last one first.
    pub recent: Vec<String>,
    pub has_remotes: bool,
    /// The branch that the remote repository `origin` has checked out.
    pub default_branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalBranch {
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
pub struct ReadOrigin {
    pub folder: WorkerPath,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Origin {
    pub branch: Option<String>,
    /// The address of the remote repository.
    pub remote: Option<String>,
    /// `None` for a repository's own folder, and without a repository.
    pub worktree_of: Option<WorktreeOf>,
}

/// The repository that a folder is another worktree of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeOf {
    /// As in [`Repository`]. `None` if the folder only claims to be a worktree.
    pub shared: Option<WorkerPath>,
    /// The repository's own folder. A bare one has none.
    pub main: Option<WorkerPath>,
}

/// Looks for repositories below the user's home folder, which takes seconds. The last changed is the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindRepositories {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepositoryAtHome {
    pub folder: WorkerPath,
    pub branch: Option<String>,
    pub last_used: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// Git's message, if it had an error.
    pub changes: Result<ChangesByKind, String>,
    /// The message that git prepared for a merge.
    pub prepared_message: Option<String>,
    pub commit_template: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangesByKind {
    Status(Status),
    /// With the state of each file in the staging area.
    Records(Vec<StatusRecord>),
}

/// What each side says first: which versions it works with, and what it can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Greeting {
    pub version: u32,
    /// The oldest version that this side still works with.
    pub oldest: u32,
    /// The requests that it answers.
    pub requests: Vec<String>,
}

impl Greeting {
    const VERSION: u32 = 1;
    const OLDEST: u32 = 1;

    pub(crate) fn of_client() -> Self {
        Self { version: Self::VERSION, oldest: Self::OLDEST, requests: Vec::new() }
    }

    pub(crate) fn of_worker() -> Self {
        Self { requests: Request::NAMES.iter().map(|name| name.to_string()).collect(), ..Self::of_client() }
    }

    /// Whether the two can work together.
    pub(crate) fn fits(&self, other: &Self) -> bool {
        self.version >= other.oldest && other.version >= self.oldest
    }
}
