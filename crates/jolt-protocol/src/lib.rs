//! What Jolt and the worker of a project say to each other. The worker has the project's files and runs its programs, in Jolt
//! itself for a local project. `docs/remote.md` has the plan.
//!
//! The files in `proto` define the messages: `session.proto` how messages survive a dropped
//! connection, `connection.proto` what every connection needs, `shared.proto` what several features
//! have, and some for each feature, such as `git.proto`. The types made from them stay in this crate. The others get types of
//! its own, of `jolt-git` or of `jolt-vcs-log`, so that a change of those doesn't change the messages.

mod client;
mod convert;
mod messages;
mod path;
mod pipe;
mod sending;
mod server;
mod session;
mod stream;
mod timers;

pub use client::{Asked, Client, NoAnswer, Speaker, Watching};
pub use messages::{
    AbortGitOperation, AddGitWorktree, AddToGit, AddedGitWorktree, AnnotateGitFile, Answers, Ask, BranchFromGitStash, BrowseFolders,
    BrowsedFolder, ChangeFiles, ChangeGitLogView, ChangedGitLogView, CheckFileCommand, CheckGitCommitsBeyond, CheckGitLinearHistory,
    CheckGitMergeConflicts, CheckGitRemote, CheckGitTracked, CheckSearchScope, CheckTextFiles, CheckTrash, CherryPickGitCommits,
    ClearGitStashes, CloneGitRepository, CommitGitMerge, CommitToGit, CompareFolders, CompareGitRevisions, ConfigurationFiles, ContentHash,
    CopyFiles, CountGitCommits, CountGitDivergence, CreateGitBranch, CreateGitTag, DefineGitRemote, DeleteGitBranch, DeleteGitRemoteBranch,
    DeleteGitRemoteTag, DeleteGitTag, DeleteGitWorktree, DeleteUnchangedGitWorktree, DescribeFile, DescribeMachine, DiskChange,
    DiskChangeKind, DiskChanges, DropGitStash, FetchFromGit, FetchGitBranch, FileAbove, FileAction, FileChange, FileCommandRepeated,
    FileContents, FileDescription, FileDetails, FileExclusion, FileInGitRepository, FileMatches, FileObstacles, FileOnDisk, FileOperation,
    FileOperationDone, FileReplacement, FileSaved, FileStamp, FileStep, FileToSave, FileToggled, FilesChanged, FilesCopied, FilesToCopy,
    FindExclusion, FindFiles, FindGitCommits, FindGitCommittedPath, FindGitExcludeFile, FindGitFileChanges, FindGitLastRevision,
    FindGitLogCommit, FindGitLogFragment, FindGitRemoteBranches, FindGitRemoteCommit, FindGitRepositories, FindGitRoots,
    FindReferencedFiles, FindRepositoryFolders, FindSharedNames, FindText, FindUsagesAt, FolderAmount, FolderChild, FolderContents,
    FolderDifference, FolderFile, FolderInside, FolderListing, FolderOptions, FolderSide, FolderState, FollowGitLogRows,
    ForgetFileCommands, FoundFile, FoundFiles, FromTerminalProcess, GitAppliedCommits, GitBranchInUse, GitBranchUpdate, GitChanges,
    GitChangesByKind, GitCommitsToRebase, GitCommitted, GitFile, GitFileChanges, GitFileHistory, GitFileState, GitHead, GitInfo,
    GitLocalChanges, GitLogKept, GitLogRows, GitLogRowsWanted, GitLogState, GitLogView, GitLogViewChange, GitMerge, GitMergeOption,
    GitMerged, GitMovedFile, GitOperation, GitOperationDone, GitOrigin, GitPushed, GitRange, GitRebase, GitRebaseOption, GitRebaseOutcome,
    GitRebaseStart, GitRebaseStep, GitReceivedCommits, GitRefs, GitRemoteBranch, GitRepository, GitRepositoryAtHome, GitRepositoryStatus,
    GitSigning, GitStagedSaved, GitStashedChanges, GitUpdate, GitUpdateMethod, GitUpdateOutcome, GitWorktree, GitWorktreeDeletion,
    GitWorktreeLoss, GitWorktreeOf, Greeting, HashGitContent, IfFileExists, IncludeModuleFolder, InspectFolders, InspectedFolder,
    InstallLanguageServer, KnownFile, KnownFolder, LanguageServer, LanguageServerActionKind, LanguageServerId, LanguageServerInstallation,
    LanguageServerOutput, LanguageServerSource, LinePosition, ListGitCommitsAfter, ListGitFolder, ListGitIgnoredPaths, ListGitRefs,
    ListGitRemotes, ListGitStashes, ListGitTrackedFiles, ListGitUnmergedBranches, ListLanguageServers, ListSearchedFiles, ListTerminals,
    ListedFolder, LocalGitBranch, LookAroundPath, MachineDescription, MachineSpace, MachineUsage, MakeFolder, MalformedReplacement,
    MatchRow, MatchRows, MeasureGitWorktree, MeasurePictures, MeasuredPicture, MergeInGit, MovedPath, OverwriteFile, PathKind,
    PathSurroundings, PathType, PictureSize, PlaceInFile, PlacesInFile, PlacesToReplace, PlanExclusions, PlanFileCopy, PlanReplacements,
    PlannedExclusions, PlannedReplacements, PushToGit, ReadChangedFiles, ReadFile, ReadFilesAbove, ReadGitChanges, ReadGitChangesToParents,
    ReadGitCheckedOut, ReadGitCommit, ReadGitCommitChanges, ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects,
    ReadGitCommits, ReadGitCommitsBetween, ReadGitCommitsToRebase, ReadGitContainingBranches, ReadGitCurrentBranches, ReadGitFileContent,
    ReadGitFileHistory, ReadGitFileModes, ReadGitFileRevisions, ReadGitFileState, ReadGitHead, ReadGitInfo, ReadGitLastMessage,
    ReadGitLogHashes, ReadGitLogRows, ReadGitLogUsers, ReadGitOrigin, ReadGitOutgoingCommits, ReadGitPending, ReadGitReceivedCommits,
    ReadGitRefs, ReadGitRepositories, ReadGitSignatures, ReadGitSigning, ReadGitStagedFile, ReadGitStatus, ReadGitWorktreeLoss,
    ReadGitWorktreePending, ReadMachineUsage, ReadPathKinds, ReadSourceFolders, RebaseGit, RebaseGitBranch, ReferenceStart, ReferencedFile,
    RefreshFolders, RefreshGitLog, RemoveFromGit, RemoveGitRemote, RenameGitBranch, RepeatFileCommand, Request, ResetGitPaths,
    ResolveGitRevision, RestoreGitPaths, RestoreGitTag, RevertGitCommits, RewordGitCommit, RewriteGitCommits, RollBackGitChanges,
    RunGitOperation, RunLanguageServer, SaveFiles, SaveGitStagedFile, SearchEnd, SearchPattern, SearchPosition, SearchScope, SearchedFiles,
    SearchedTexts, ShowGitLog, ShowTerminal, SourceFolder, StartTerminal, StashGitChanges, StopTerminal, StopWorker, TagGitCommit, Talk,
    TellGitOfFiles, TerminalClipboard, TerminalFileLink, TerminalInfo, TerminalInput, TerminalLook, TerminalOutput, TerminalSize,
    TerminalStarted, TextFound, ToLanguageServer, ToTerminalProcess, ToggleFilesReadOnly, TrustFolders, UndoGitRewriting, UnsavedText,
    UnstashGitChanges, UpdateFromGit, UpdateGitBranch, UsagesFound, Watch, WatchDiskChanges, WatchFolders, WatchGitConsole, WatchGitLog,
};
pub use path::{Machine, MachinePath, WorkerPath};
pub use pipe::{Message, Pipe, delay, drop_after, pipe};
pub use server::{End, Heard, Updates, serve};
pub use session::{Clock, Sessions, retry_after, sessions};
pub use stream::over;
pub use timers::Timers;

/// The line that a worker on a server says before its messages begin.
pub const READY: &str = "jolt-worker ready";

/// The types made from the files in `proto`.
mod wire {
    #![allow(clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/jolt.worker.rs"));

    pub fn encoded(kind: envelope::Kind) -> crate::Message {
        let is_of_terminal = is_of_terminal(&kind);
        let message = crate::Message::from(prost::Message::encode_to_vec(&Envelope { kind: Some(kind) }));
        if is_of_terminal { message.urgent() } else { message }
    }

    /// Whether it belongs to a `ShowTerminal` request. All its messages have the same priority, so that they stay in order.
    fn is_of_terminal(kind: &envelope::Kind) -> bool {
        match kind {
            envelope::Kind::Request(Request { kind: Some(request::Kind::Terminal(request)), .. }) => {
                matches!(request.kind, Some(terminal_request::Kind::ShowTerminal(_)))
            }
            envelope::Kind::Response(Response { kind: Some(response::Kind::Terminal(response)), .. }) => {
                matches!(response.kind, Some(terminal_response::Kind::ShowTerminal(_)))
            }
            envelope::Kind::Said(Said { kind: Some(said::Kind::ToTerminal(_)), .. }) => true,
            _ => false,
        }
    }

    /// `None` for a kind of message that this version doesn't know.
    pub fn decoded(message: &[u8]) -> Result<Option<envelope::Kind>, prost::DecodeError> {
        <Envelope as prost::Message>::decode(message).map(|envelope| envelope.kind)
    }
}
