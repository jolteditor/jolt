//! The requests and their answers. A request says what is wanted, such as the changes of a project, and leaves how to the
//! worker. There is none to run any program or to read any file.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use jolt_git::{
    BlameLine, Change, CheckedOut, Commit, CommitDetails, CommitHash, ConsoleLine, Error, FetchResult, FileRevision, FolderEntry, Pending,
    Progress, Ref, RemoteTagDeletion, Rewritten, Signature, StagedFile, StashInfo, StashPopFailure, Status,
};
use jolt_vcs_log::{CommitPlace, HistoryError, KeptRows, NotLinear};

use crate::WorkerPath;
use crate::convert::{Field, Unknown};
use crate::server::{Answering, Heard, Updates};
use crate::wire;

mod file_browsing;
mod file_commands;
mod file_folders;
mod file_info;
mod files;
mod git_branches;
mod git_commits;
mod git_console;
mod git_file_changes;
mod git_file_history;
mod git_files;
mod git_index;
mod git_log;
mod git_operations;
mod git_remotes;
mod git_repositories;
mod git_rewriting;
mod git_stashes;
mod git_tags;
mod language_servers;
mod machine;
mod search;
mod terminals;

pub use file_browsing::*;
pub use file_commands::*;
pub use file_folders::*;
pub use file_info::*;
pub use files::*;
pub use git_branches::*;
pub use git_commits::*;
pub use git_console::*;
pub use git_file_changes::*;
pub use git_file_history::*;
pub use git_files::*;
pub use git_index::*;
pub use git_log::*;
pub use git_operations::*;
pub use git_remotes::*;
pub use git_repositories::*;
pub use git_rewriting::*;
pub use git_stashes::*;
pub use git_tags::*;
pub use language_servers::*;
pub use machine::*;
pub use search::*;
pub use terminals::*;

/// A request, with the type of its answer.
pub trait Ask: Into<Request> + 'static {
    /// Its name in the feature's .proto file.
    const NAME: &'static str;
    /// Whether it changes something, or is stopped by the user as such a request is. The worker completes it then, unless it is
    /// cancelled on purpose, and always answers.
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

/// A request that is told more after it was sent.
pub trait Talk: Watch {
    type Said: Into<Said>;

    /// `None` for what is said to another request.
    #[doc(hidden)]
    fn said(said: Said) -> Option<Self::Said>;
}

/// What is said to requests that [`Talk`] is for.
#[doc(hidden)]
#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    ToLanguageServer(Vec<u8>),
    ToTerminal(TerminalInput),
}

impl Said {
    pub(crate) fn encoded(self) -> wire::said::Kind {
        match self {
            Self::ToLanguageServer(message) => wire::said::Kind::ToLanguageServer(message),
            Self::ToTerminal(input) => wire::said::Kind::ToTerminal(input.into_wire()),
        }
    }

    pub(crate) fn decoded(kind: wire::said::Kind) -> Result<Self, Unknown> {
        Ok(match kind {
            wire::said::Kind::ToLanguageServer(message) => Self::ToLanguageServer(message),
            wire::said::Kind::ToTerminal(input) => Self::ToTerminal(Field::from_wire(input)?),
        })
    }
}

/// How a request is answered: `changes` for one that changes something, `watches` for one that has several answers, and `talks` for one
/// that is also told more after it was sent.
macro_rules! by_kind {
    (changes: ) => { false };
    (changes: changes) => { true };
    (changes: watches) => { false };
    (changes: talks) => { false };

    (talks: ) => { false };
    (talks: changes) => { false };
    (talks: watches) => { false };
    (talks: talks) => { true };

    (function: $name:ident -> $answer:ty) => {
        fn $name(&self, request: $name, progress: &Progress) -> $answer;
    };
    (function: $name:ident -> $answer:ty, changes) => {
        fn $name(&self, request: $name, progress: &Progress) -> $answer;
    };
    (function: $name:ident -> $answer:ty, watches) => {
        fn $name(&self, request: $name, updates: Updates<$answer>);
    };
    (function: $name:ident -> $answer:ty, talks) => {
        fn $name(&self, request: $name, updates: Updates<$answer>, heard: Heard<$name>);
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
    (answer: $self:ident, $request:ident, $answering:ident, $name:ident, talks) => {{
        $self.$name($request, $answering.updates(Response::$name), $answering.heard());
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
    (unasked: $name:ident -> $answer:ty, talks) => {
        fn $name(&self, request: $name, _: Updates<$answer>, _: Heard<$name>) {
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
    (ask: $name:ident = $wire_name:literal -> $answer:ty, talks) => {
        by_kind!(ask: $name = $wire_name -> $answer, watches);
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

            /// Whether it is one that [`Talk`] is for.
            pub(crate) fn talks(&self) -> bool {
                match self {
                    $($(Self::$name(_) => by_kind!(talks: $($kind)?),)*)*
                }
            }

            /// Whether what is asked for later has to wait for it: it is to find the files as they are saved, and to know
            /// which are trusted.
            pub(crate) fn goes_first(&self) -> bool {
                matches!(
                    self,
                    Self::SaveFiles(_)
                        | Self::ToggleFilesReadOnly(_)
                        | Self::ChangeFiles(_)
                        | Self::RepeatFileCommand(_)
                        | Self::SaveGitStagedFile(_)
                        | Self::OverwriteFile(_)
                        | Self::TrustFolders(_)
                )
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
    File = (FileRequest in file_request, FileResponse in file_response) {
        ReadFile = "read_file" -> FileOnDisk;
        ReadChangedFiles = "read_changed_files" -> Vec<FileChange>;
        SaveFiles = "save_files" -> Vec<FileSaved>, changes;
        ToggleFilesReadOnly = "toggle_files_read_only" -> Vec<FileToggled>, changes;
        ChangeFiles = "change_files" -> FilesChanged, changes;
        CheckFileCommand = "check_file_command" -> Option<FileObstacles>;
        RepeatFileCommand = "repeat_file_command" -> FileCommandRepeated, changes;
        ForgetFileCommands = "forget_file_commands" -> (), changes;
        PlanFileCopy = "plan_file_copy" -> Result<Vec<WorkerPath>, Error>;
        CopyFiles = "copy_files" -> FilesCopied, changes;
        ReadPathKinds = "read_path_kinds" -> Vec<PathKind>;
        CheckTrash = "check_trash" -> bool;
        CompareFolders = "compare_folders" -> Result<Vec<FolderDifference>, Error>;
        WatchFolders = "watch_folders" -> Vec<FolderListing>, watches;
        RefreshFolders = "refresh_folders" -> Vec<FolderListing>;
        WatchDiskChanges = "watch_disk_changes" -> DiskChanges, watches;
        FindExclusion = "find_exclusion" -> Option<FileExclusion>;
        PlanExclusions = "plan_exclusions" -> Vec<PlannedExclusions>;
        IncludeModuleFolder = "include_module_folder" -> Result<(), Error>, changes;
        ReadSourceFolders = "read_source_folders" -> Vec<SourceFolder>;
        CheckTextFiles = "check_text_files" -> Vec<bool>;
        InspectFolders = "inspect_folders" -> Vec<InspectedFolder>;
        DescribeFile = "describe_file" -> Option<FileDescription>;
        ReadFilesAbove = "read_files_above" -> Vec<FileAbove>;
        OverwriteFile = "overwrite_file" -> Result<(), Error>, changes;
        LookAroundPath = "look_around_path" -> PathSurroundings;
        FindReferencedFiles = "find_referenced_files" -> Vec<ReferencedFile>;
        MeasurePictures = "measure_pictures" -> Vec<MeasuredPicture>;
        BrowseFolders = "browse_folders" -> Vec<BrowsedFolder>;
        FindRepositoryFolders = "find_repository_folders" -> Vec<WorkerPath>;
        MakeFolder = "make_folder" -> Result<(), Error>, changes;
    }
    Search = (SearchRequest in search_request, SearchResponse in search_response) {
        FindText = "find_text" -> TextFound, watches;
        FindFiles = "find_files" -> FoundFiles;
        FindUsagesAt = "find_usages_at" -> UsagesFound, watches;
        PlanReplacements = "plan_replacements" -> PlannedReplacements;
        ListSearchedFiles = "list_searched_files" -> Vec<WorkerPath>;
        CheckSearchScope = "check_search_scope" -> Vec<bool>;
        FindSharedNames = "find_shared_names" -> Vec<String>;
    }
    Terminal = (TerminalRequest in terminal_request, TerminalResponse in terminal_response) {
        StartTerminal = "start_terminal" -> TerminalStarted, changes;
        ListTerminals = "list_terminals" -> Vec<TerminalInfo>;
        ShowTerminal = "show_terminal" -> TerminalOutput, talks;
        StopTerminal = "stop_terminal" -> (), changes;
    }

    LanguageServer = (LanguageServerRequest in language_server_request, LanguageServerResponse in language_server_response) {
        ListLanguageServers = "list_language_servers" -> Vec<LanguageServer>;
        RunLanguageServer = "run_language_server" -> LanguageServerOutput, talks;
        InstallLanguageServer = "install_language_server" -> LanguageServerInstallation, changes;
    }
    Machine = (MachineRequest in machine_request, MachineResponse in machine_response) {
        ReadMachineUsage = "read_machine_usage" -> MachineUsage;
        TrustFolders = "trust_folders" -> ();
        StopWorker = "stop_worker" -> (), changes;
        DescribeMachine = "describe_machine" -> MachineDescription;
    }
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
        ReadGitSigning = "read_git_signing" -> Option<GitSigning>;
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
        ReadGitFileContent = "read_git_file_content" -> Result<Vec<u8>, Error>;
        ReadGitStagedFile = "read_git_staged_file" -> Result<Option<StagedFile>, Error>;
        SaveGitStagedFile = "save_git_staged_file" -> Result<GitStagedSaved, Error>, changes;
        FindGitCommittedPath = "find_git_committed_path" -> PathBuf;
        FindGitLastRevision = "find_git_last_revision" -> Option<String>;
        CheckGitTracked = "check_git_tracked" -> bool;
        ReadGitFileModes = "read_git_file_modes" -> Result<HashMap<PathBuf, String>, Error>;
        HashGitContent = "hash_git_content" -> Result<String, Error>;
        ListGitTrackedFiles = "list_git_tracked_files" -> Result<Vec<PathBuf>, Error>;
        ListGitIgnoredPaths = "list_git_ignored_paths" -> Result<Vec<PathBuf>, Error>;
        ListGitFolder = "list_git_folder" -> Result<Vec<FolderEntry>, Error>;
        AnnotateGitFile = "annotate_git_file" -> Result<Vec<Option<BlameLine>>, Error>;
        ReadGitFileRevisions = "read_git_file_revisions" -> Result<Vec<FileRevision>, Error>;
        ReadGitCommitChanges = "read_git_commit_changes" -> Result<Vec<Change>, Error>;
        ReadGitChangesToParents = "read_git_changes_to_parents" -> Result<Vec<Vec<Change>>, Error>;
        CompareGitRevisions = "compare_git_revisions" -> Result<Vec<Change>, Error>;
        ReadGitCommit = "read_git_commit" -> Result<Option<Commit>, Error>;
        ReadGitCommitDetails = "read_git_commit_details" -> Result<CommitDetails, Error>;
        ReadGitCommitsBetween = "read_git_commits_between" -> Result<Vec<Commit>, Error>;
        ReadGitOutgoingCommits = "read_git_outgoing_commits" -> Result<Vec<Commit>, Error>;
        FindGitCommits = "find_git_commits" -> Result<HashMap<String, String>, Error>;
        ReadGitCommitMessages = "read_git_commit_messages" -> Result<HashMap<String, String>, Error>;
        ReadGitCommitSubjects = "read_git_commit_subjects" -> Result<Vec<String>, Error>;
        ReadGitLastMessage = "read_git_last_message" -> Result<String, Error>;
        ReadGitSignatures = "read_git_signatures" -> Result<HashMap<String, Signature>, Error>;
        ResolveGitRevision = "resolve_git_revision" -> Option<String>;
        CountGitCommits = "count_git_commits" -> Option<usize>;
        CountGitDivergence = "count_git_divergence" -> Option<(usize, usize)>;
        FindGitRemoteBranches = "find_git_remote_branches" -> Vec<String>;
        ReadGitHead = "read_git_head" -> GitHead;
        ReadGitInfo = "read_git_info" -> GitInfo;
        ListGitRefs = "list_git_refs" -> Result<Vec<Ref>, Error>;
        ListGitRemotes = "list_git_remotes" -> Result<Vec<(String, Vec<String>)>, Error>;
        ListGitUnmergedBranches = "list_git_unmerged_branches" -> Result<HashSet<String>, Error>;
        ListGitStashes = "list_git_stashes" -> Result<Vec<StashInfo>, Error>;
        ReadGitStatus = "read_git_status" -> Result<Status, Error>;
        CheckGitRemote = "check_git_remote" -> Result<(), Error>;
        AddToGit = "add_to_git" -> Result<(), Error>, changes;
        ResetGitPaths = "reset_git_paths" -> Result<(), Error>, changes;
        RestoreGitPaths = "restore_git_paths" -> Result<(), Error>, changes;
        RemoveFromGit = "remove_from_git" -> Result<(), Error>, changes;
        RollBackGitChanges = "roll_back_git_changes" -> Result<(), Error>, changes;
        CommitToGit = "commit_to_git" -> Result<Option<String>, Error>, changes;
        CommitGitMerge = "commit_git_merge" -> Result<(), Error>, changes;
        FindGitExcludeFile = "find_git_exclude_file" -> Option<PathBuf>;
        StashGitChanges = "stash_git_changes" -> Result<(), Error>, changes;
        UnstashGitChanges = "unstash_git_changes" -> Result<(), StashPopFailure>, changes;
        BranchFromGitStash = "branch_from_git_stash" -> Result<(), Error>, changes;
        DropGitStash = "drop_git_stash" -> Result<(), Error>, changes;
        ClearGitStashes = "clear_git_stashes" -> Result<(), Error>, changes;
        CreateGitBranch = "create_git_branch" -> Result<(), Error>, changes;
        DeleteGitBranch = "delete_git_branch" -> Result<bool, Error>, changes;
        DeleteGitRemoteBranch = "delete_git_remote_branch" -> Result<Vec<String>, Error>, changes;
        RenameGitBranch = "rename_git_branch" -> Result<(), Error>, changes;
        UpdateGitBranch = "update_git_branch" -> Result<GitBranchUpdate, Error>, changes;
        CheckGitCommitsBeyond = "check_git_commits_beyond" -> bool;
        RebaseGitBranch = "rebase_git_branch" -> Result<(), Error>, changes;
        CreateGitTag = "create_git_tag" -> Result<(), Error>, changes;
        TagGitCommit = "tag_git_commit" -> Result<(), Error>, changes;
        DeleteGitTag = "delete_git_tag" -> Result<Option<String>, Error>, changes;
        RestoreGitTag = "restore_git_tag" -> Result<(), Error>, changes;
        DeleteGitRemoteTag = "delete_git_remote_tag" -> Result<RemoteTagDeletion, Error>, changes;
        DefineGitRemote = "define_git_remote" -> Result<(), Error>, changes;
        RemoveGitRemote = "remove_git_remote" -> Result<(), Error>, changes;
        FetchFromGit = "fetch_from_git" -> Option<Vec<FetchResult>>, changes;
        FetchGitBranch = "fetch_git_branch" -> Option<Result<(), Error>>, changes;
        FindGitRemoteCommit = "find_git_remote_commit" -> Option<Result<Option<String>, Error>>, changes;
        PushToGit = "push_to_git" -> Option<GitPushed>, changes;
        RunGitOperation = "run_git_operation" -> GitOperationDone, changes;
        UpdateFromGit = "update_from_git" -> GitUpdate, changes;
        MergeInGit = "merge_in_git" -> GitMerge, changes;
        RebaseGit = "rebase_git" -> GitRebase, changes;
        AbortGitOperation = "abort_git_operation" -> Result<GitStashedChanges, Error>, changes;
        CherryPickGitCommits = "cherry_pick_git_commits" -> GitAppliedCommits, changes;
        RevertGitCommits = "revert_git_commits" -> GitAppliedCommits, changes;
        ListGitCommitsAfter = "list_git_commits_after" -> Result<Vec<String>, Error>;
        ReadGitCommitsToRebase = "read_git_commits_to_rebase" -> Result<GitCommitsToRebase, Error>;
        RewriteGitCommits = "rewrite_git_commits" -> Result<Option<Rewritten>, Error>, changes;
        RewordGitCommit = "reword_git_commit" -> Result<Rewritten, Error>, changes;
        UndoGitRewriting = "undo_git_rewriting" -> Result<(), Error>, changes;
        FindGitFileChanges = "find_git_file_changes" -> GitFileChanges;
        TellGitOfFiles = "tell_git_of_files" -> bool, changes;
        CloneGitRepository = "clone_git_repository" -> Option<Result<(), Error>>, changes;
        WatchGitConsole = "watch_git_console" -> Vec<ConsoleLine>, watches;
        CheckGitMergeConflicts = "check_git_merge_conflicts" -> bool;
        ReadGitReceivedCommits = "read_git_received_commits" -> Option<GitReceivedCommits>;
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
