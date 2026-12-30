//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use jolt_git::{CheckedOut, Error, Pending, Progress};

use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::wire;

mod git;

pub use git::*;

/// A request, with the type of its answer.
pub trait Ask: Into<Request> + 'static {
    /// Its name in `proto/connection.proto`.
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
            /// All that this version knows, by their names in `proto/connection.proto`.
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
    ReadGitCheckedOut = "read_git_checked_out" -> Option<CheckedOut>;
    ReadGitChanges = "read_git_changes" -> Option<GitChanges>;
    ReadGitCurrentBranches = "read_git_current_branches" -> Vec<Option<String>>;
    ReadGitPending = "read_git_pending" -> Option<Pending>;
    ReadGitRepositories = "read_git_repositories" -> Vec<Option<GitRepository>>;
    ReadGitOrigin = "read_git_origin" -> GitOrigin;
    FindGitRepositories = "find_git_repositories" -> Vec<GitRepositoryAtHome>;
    ReadGitWorktreePending = "read_git_worktree_pending" -> Option<Pending>;
    MeasureGitWorktree = "measure_git_worktree" -> Option<u64>;
    ReadGitRefs = "read_git_refs" -> Option<GitRefs>;
    AddGitWorktree = "add_git_worktree" -> AddedGitWorktree, changes;
    ReadGitWorktreeLoss = "read_git_worktree_loss" -> Option<GitWorktreeLoss>;
    DeleteGitWorktree = "delete_git_worktree" -> Result<(), Error>, changes;
    DeleteUnchangedGitWorktree = "delete_unchanged_git_worktree" -> GitWorktreeDeletion, changes;
    ReadGitFileState = "read_git_file_state" -> GitFileState;
    FindGitRoots = "find_git_roots" -> Vec<Option<WorkerPath>>;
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
