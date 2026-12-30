//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use std::time::SystemTime;

use jolt_git::{CheckedOut, Pending, Progress, Status, StatusRecord};

use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::wire;

/// A request, with the type of its answer.
pub trait Ask: Into<Request> + 'static {
    /// Its name in `worker.proto`.
    const NAME: &'static str;
    type Answer: Send + 'static;

    /// Its answer in a response. `None` for the answer to another request.
    #[doc(hidden)]
    fn answer(response: Response) -> Option<Self::Answer>;
}

macro_rules! requests {
    ($($name:ident = $wire_name:literal -> $answer:ty;)*) => {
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
