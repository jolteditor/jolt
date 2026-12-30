//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use jolt_git::{CheckedOut, Pending, Status, StatusRecord};

use crate::WorkerPath;
use crate::convert::Unknown;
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

/// Some messages have nothing that could be unknown.
fn known<T, E: Into<Unknown>>(converted: Result<T, E>) -> Result<T, Unknown> {
    converted.map_err(Into::into)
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
                    $(Self::$name(request) => wire::request::Kind::$name(request.into()),)*
                }
            }

            pub(crate) fn decoded(kind: wire::request::Kind) -> Result<Self, Unknown> {
                Ok(match kind {
                    $(wire::request::Kind::$name(request) => Self::$name(known(request.try_into())?),)*
                })
            }
        }

        impl Response {
            pub(crate) fn encoded(self) -> wire::response::Kind {
                match self {
                    $(Self::$name(answer) => wire::response::Kind::$name(answer.into()),)*
                }
            }

            /// `None` for what is no answer.
            pub(crate) fn decoded(kind: wire::response::Kind) -> Result<Option<Self>, Unknown> {
                Ok(match kind {
                    $(wire::response::Kind::$name(answer) => Some(Self::$name(known(answer.try_into())?)),)*
                    wire::response::Kind::NotSupported(_) | wire::response::Kind::Invalid(_) => None,
                })
            }
        }

        /// How a worker answers. A request without an answer doesn't compile. The functions have the names of the requests.
        #[allow(non_snake_case)]
        pub trait Answers: Send + Sync + 'static {
            $(fn $name(&self, request: $name) -> $answer;)*

            #[doc(hidden)]
            fn answer(&self, request: Request) -> Response {
                match request {
                    $(Request::$name(request) => Response::$name(self.$name(request)),)*
                }
            }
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
    ReadBranches = "read_branches" -> Branches;
    ReadPending = "read_pending" -> Option<Pending>;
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

/// The branches that projects have checked out. No git runs for it, so projects that aren't trusted have one, too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadBranches {
    pub folders: Vec<WorkerPath>,
}

/// For each folder, in the same order. `None` without a repository or without a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branches(pub Vec<Option<String>>);

/// How much there is to commit and to push in a project. `None` as for [`ReadCheckedOut`], or if git has an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadPending {
    pub folder: WorkerPath,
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
