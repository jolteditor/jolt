//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use std::ops::Range;

use jolt_git::{CheckedOut, Commit, CommitHash, Error, Pending, Progress};
use jolt_vcs_log::{CommitPlace, HistoryError, KeptRows, NotLinear};

use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::server::{Answering, Updates};
use crate::wire;

mod git_commits;
mod git_file_history;
mod git_log;
mod git_repositories;

pub use git_commits::*;
pub use git_file_history::*;
pub use git_log::*;
pub use git_repositories::*;

/// A request, with the type of its answer.
pub trait Ask: Into<Request> + 'static {
    /// Its name in the feature's .proto file.
    const NAME: &'static str;
    /// Whether it changes something. The worker completes it then, unless it is cancelled on purpose.
    const CHANGES: bool;
    type Answer: Send + 'static;

    /// Its answer in a response. `None` for the answer to another request.
    #[doc(hidden)]
    fn answer(response: Response) -> Option<Self::Answer>;
}

/// A request to watch something. It is answered at once, and again each time that this changes.
pub trait Watch: Into<Request> + 'static {
    /// Its name in the feature's .proto file.
    const NAME: &'static str;
    type State: Send + 'static;

    /// Its answer in a response. `None` for the answer to another request.
    #[doc(hidden)]
    fn state(response: Response) -> Option<Self::State>;
}

/// How a request is answered: `changes` for one that changes something, `watches` for one that has several answers.
macro_rules! by_kind {
    (changes: ) => { false };
    (changes: changes) => { true };
    (changes: watches) => { false };

    (function: $name:ident -> $answer:ty) => {
        fn $name(&self, request: $name, progress: &Progress) -> $answer;
    };
    (function: $name:ident -> $answer:ty, changes) => {
        fn $name(&self, request: $name, progress: &Progress) -> $answer;
    };
    (function: $name:ident -> $answer:ty, watches) => {
        fn $name(&self, request: $name, updates: Updates<$answer>);
    };

    (answer: $self:ident, $request:ident, $answering:ident, $name:ident) => {
        Some(Response::$name($self.$name($request, $answering.progress())))
    };
    (answer: $self:ident, $request:ident, $answering:ident, $name:ident, changes) => {
        Some(Response::$name($self.$name($request, $answering.progress())))
    };
    (answer: $self:ident, $request:ident, $answering:ident, $name:ident, watches) => {{
        $self.$name($request, $answering.updates(Response::$name));
        None
    }};

    (unasked: $name:ident -> $answer:ty) => {
        fn $name(&self, request: $name, _: &Progress) -> $answer {
            panic!("{request:?}")
        }
    };
    (unasked: $name:ident -> $answer:ty, changes) => {
        fn $name(&self, request: $name, _: &Progress) -> $answer {
            panic!("{request:?}")
        }
    };
    (unasked: $name:ident -> $answer:ty, watches) => {
        fn $name(&self, request: $name, _: Updates<$answer>) {
            panic!("{request:?}")
        }
    };

    (ask: $name:ident = $wire_name:literal -> $answer:ty) => {
        by_kind!(ask: $name = $wire_name -> $answer, is false);
    };
    (ask: $name:ident = $wire_name:literal -> $answer:ty, changes) => {
        by_kind!(ask: $name = $wire_name -> $answer, is true);
    };
    (ask: $name:ident = $wire_name:literal -> $answer:ty, is $changes:literal) => {
        impl Ask for $name {
            const NAME: &'static str = $wire_name;
            const CHANGES: bool = $changes;
            type Answer = $answer;

            fn answer(response: Response) -> Option<$answer> {
                match response {
                    Response::$name(answer) => Some(answer),
                    _ => None,
                }
            }
        }
    };
    (ask: $name:ident = $wire_name:literal -> $answer:ty, watches) => {
        impl Watch for $name {
            const NAME: &'static str = $wire_name;
            type State = $answer;

            fn state(response: Response) -> Option<$answer> {
                match response {
                    Response::$name(state) => Some(state),
                    _ => None,
                }
            }
        }
    };
}

macro_rules! requests {
    ($(
        $feature:ident = ($request:ident in $request_kind:ident, $response:ident in $response_kind:ident) {
            $($name:ident = $wire_name:literal -> $answer:ty $(, $kind:ident)?;)*
        }
    )*) => {
        /// What Jolt can ask a worker for.
        #[derive(Clone, Debug)]
        pub enum Request {
            $($($name($name),)*)*
        }

        /// What a worker can answer.
        #[doc(hidden)]
        #[derive(Debug)]
        pub enum Response {
            $($($name($answer),)*)*
        }

        impl Request {
            /// All that this version knows, by their names in the features' .proto files.
            pub(crate) const NAMES: &[&str] = &[$($($wire_name,)*)*];

            /// [`Ask::CHANGES`]
            pub(crate) fn changes(&self) -> bool {
                match self {
                    $($(Self::$name(_) => by_kind!(changes: $($kind)?),)*)*
                }
            }

            pub(crate) fn encoded(self) -> wire::request::Kind {
                match self {
                    $($(Self::$name(request) => {
                        let kind = Some(wire::$request_kind::Kind::$name(request.into_wire()));
                        wire::request::Kind::$feature(wire::$request { kind })
                    })*)*
                }
            }

            /// `None` for one that this version doesn't know.
            pub(crate) fn decoded(kind: wire::request::Kind) -> Result<Option<Self>, Unknown> {
                Ok(match kind {
                    $(wire::request::Kind::$feature(wire::$request { kind }) => match kind {
                        $(Some(wire::$request_kind::Kind::$name(request)) => Some(Self::$name(Field::from_wire(request)?)),)*
                        None => None,
                    },)*
                })
            }
        }

        impl Response {
            pub(crate) fn encoded(self) -> wire::response::Kind {
                match self {
                    $($(Self::$name(answer) => {
                        let kind = Some(wire::$response_kind::Kind::$name(answer.into_wire()));
                        wire::response::Kind::$feature(wire::$response { kind })
                    })*)*
                }
            }

            /// `None` for what is no answer.
            pub(crate) fn decoded(kind: wire::response::Kind) -> Result<Option<Self>, Unknown> {
                Ok(match kind {
                    $(wire::response::Kind::$feature(wire::$response { kind }) => match kind {
                        $(Some(wire::$response_kind::Kind::$name(answer)) => Some(Self::$name(Field::from_wire(answer)?)),)*
                        None => None,
                    },)*
                    wire::response::Kind::NotSupported(_) | wire::response::Kind::Invalid(_) => None,
                })
            }
        }

        /// How a worker answers. A request without an answer doesn't compile. The functions have the names of the requests. They may
        /// give any answer once the request is cancelled.
        #[allow(non_snake_case)]
        pub trait Answers: Send + Sync + 'static {
            $($(by_kind!(function: $name -> $answer $(, $kind)?);)*)*

            /// The answer, but to one that watches something, which gets its answers later, too.
            #[doc(hidden)]
            fn answer(&self, request: Request, answering: &Answering) -> Option<Response> {
                match request {
                    $($(Request::$name(request) => by_kind!(answer: self, request, answering, $name $(, $kind)?),)*)*
                }
            }
        }

        /// A worker that is asked for nothing.
        #[cfg(test)]
        pub(crate) struct Unasked;

        #[cfg(test)]
        #[allow(non_snake_case)]
        impl Answers for Unasked {
            $($(by_kind!(unasked: $name -> $answer $(, $kind)?);)*)*
        }

        $($(
            by_kind!(ask: $name = $wire_name -> $answer $(, $kind)?);

            impl From<$name> for Request {
                fn from(request: $name) -> Self {
                    Self::$name(request)
                }
            }
        )*)*
    };
}

requests! {
    Git = (GitRequest in git_request, GitResponse in git_response) {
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
        WatchGitLog = "watch_git_log" -> Option<GitLogState>, watches;
        RefreshGitLog = "refresh_git_log" -> u64, changes;
        ShowGitLog = "show_git_log" -> Option<GitLogView>;
        ReadGitLogRows = "read_git_log_rows" -> Option<GitLogRows>;
        ChangeGitLogView = "change_git_log_view" -> ChangedGitLogView;
        FindGitLogFragment = "find_git_log_fragment" -> Vec<Range<usize>>;
        FindGitLogCommit = "find_git_log_commit" -> Option<CommitPlace>;
        ReadGitLogHashes = "read_git_log_hashes" -> Option<Vec<CommitHash>>;
        FollowGitLogRows = "follow_git_log_rows" -> Option<KeptRows>;
        ReadGitLogUsers = "read_git_log_users" -> Vec<String>;
        ReadGitCommits = "read_git_commits" -> Vec<Commit>;
        ReadGitContainingBranches = "read_git_containing_branches" -> Vec<Vec<String>>;
        CheckGitLinearHistory = "check_git_linear_history" -> Option<NotLinear>;
        ReadGitFileHistory = "read_git_file_history" -> Result<GitFileHistory, HistoryError>;
    }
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
