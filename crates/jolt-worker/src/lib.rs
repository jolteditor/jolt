//! The side of Jolt that is where a project is: it has the project's files and runs its programs, and answers the requests of
//! `jolt-protocol`. For a local project it runs in Jolt.

mod browsing;
mod disk_changes;
mod disk_usage;
mod exclusions;
mod file_changes;
mod file_commands;
mod file_copies;
mod file_info;
mod file_state;
mod files;
mod folders;
mod git;
mod git_log;
mod ignored;
mod language_servers;
mod machine;
mod module_files;
mod operations;
mod parallel;
mod repositories;
mod search;
mod terminals;
mod trash;
mod trust;
mod unsaved;
mod watched_folders;
mod worktrees;

use exclusions::Cancel;
pub use folders::ChangesOnDisk;
pub use ignored::is_ignored;
#[cfg(unix)]
pub use terminals::over_socket;
pub use terminals::run_if_asked as run_terminal_if_asked;
pub use trash::use_test_trash;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use jolt_git::{
    BlameLine, Change, CheckedOut, Commit, CommitDetails, CommitHash, ConsoleLine, Error, FetchResult, FileRevision, FolderEntry, Pending,
    Progress, Ref, RemoteTagDeletion, Rewritten, Signature, StagedFile, StashInfo, StashPopFailure, Status,
};
use jolt_protocol::{
    AbortGitOperation, AddGitWorktree, AddToGit, AddedGitWorktree, AnnotateGitFile, Answers, BranchFromGitStash, BrowseFolders,
    BrowsedFolder, ChangeFiles, ChangeGitLogView, ChangedGitLogView, CheckFileCommand, CheckGitCommitsBeyond, CheckGitLinearHistory,
    CheckGitMergeConflicts, CheckGitRemote, CheckGitTracked, CheckSearchScope, CheckTextFiles, CheckTrash, CherryPickGitCommits,
    ClearGitStashes, Clock, CloneGitRepository, CommitGitMerge, CommitToGit, CompareFolders, CompareGitRevisions, CopyFiles,
    CountGitCommits, CountGitDivergence, CreateGitBranch, CreateGitTag, DefineGitRemote, DeleteGitBranch, DeleteGitRemoteBranch,
    DeleteGitRemoteTag, DeleteGitTag, DeleteGitWorktree, DeleteUnchangedGitWorktree, DescribeFile, DescribeMachine, DiskChanges,
    DropGitStash, FetchFromGit, FetchGitBranch, FileAbove, FileChange, FileCommandRepeated, FileDescription, FileExclusion, FileObstacles,
    FileOnDisk, FileSaved, FileToggled, FilesChanged, FilesCopied, FindExclusion, FindFiles, FindGitCommits, FindGitCommittedPath,
    FindGitExcludeFile, FindGitFileChanges, FindGitLastRevision, FindGitLogCommit, FindGitLogFragment, FindGitRemoteBranches,
    FindGitRemoteCommit, FindGitRepositories, FindGitRoots, FindReferencedFiles, FindRepositoryFolders, FindSharedNames, FindText,
    FindUsagesAt, FolderDifference, FolderListing, FollowGitLogRows, ForgetFileCommands, FoundFiles, GitAppliedCommits, GitBranchUpdate,
    GitChanges, GitCommitsToRebase, GitFileChanges, GitFileHistory, GitFileState, GitHead, GitInfo, GitLogRows, GitLogState, GitLogView,
    GitMerge, GitOperationDone, GitOrigin, GitPushed, GitRebase, GitReceivedCommits, GitRefs, GitRepository, GitRepositoryAtHome,
    GitSigning, GitStagedSaved, GitStashedChanges, GitUpdate, GitWorktreeDeletion, GitWorktreeLoss, HashGitContent, Heard,
    IncludeModuleFolder, InspectFolders, InspectedFolder, InstallLanguageServer, LanguageServer, LanguageServerInstallation,
    LanguageServerOutput, ListGitCommitsAfter, ListGitFolder, ListGitIgnoredPaths, ListGitRefs, ListGitRemotes, ListGitStashes,
    ListGitTrackedFiles, ListGitUnmergedBranches, ListLanguageServers, ListSearchedFiles, ListTerminals, LookAroundPath,
    MachineDescription, MachineUsage, MakeFolder, MeasureGitWorktree, MeasurePictures, MeasuredPicture, MergeInGit, OverwriteFile,
    PathKind, PathSurroundings, Pipe, PlanExclusions, PlanFileCopy, PlanReplacements, PlannedExclusions, PlannedReplacements, PushToGit,
    ReadChangedFiles, ReadFile, ReadFilesAbove, ReadGitChanges, ReadGitChangesToParents, ReadGitCheckedOut, ReadGitCommit,
    ReadGitCommitChanges, ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommits, ReadGitCommitsBetween,
    ReadGitCommitsToRebase, ReadGitContainingBranches, ReadGitCurrentBranches, ReadGitFileContent, ReadGitFileHistory, ReadGitFileModes,
    ReadGitFileRevisions, ReadGitFileState, ReadGitHead, ReadGitInfo, ReadGitLastMessage, ReadGitLogHashes, ReadGitLogRows,
    ReadGitLogUsers, ReadGitOrigin, ReadGitOutgoingCommits, ReadGitPending, ReadGitReceivedCommits, ReadGitRefs, ReadGitRepositories,
    ReadGitSignatures, ReadGitSigning, ReadGitStagedFile, ReadGitStatus, ReadGitWorktreeLoss, ReadGitWorktreePending, ReadMachineUsage,
    ReadPathKinds, ReadSourceFolders, RebaseGit, RebaseGitBranch, ReferencedFile, RefreshFolders, RefreshGitLog, RemoveFromGit,
    RemoveGitRemote, RenameGitBranch, RepeatFileCommand, ResetGitPaths, ResolveGitRevision, RestoreGitPaths, RestoreGitTag,
    RevertGitCommits, RewordGitCommit, RewriteGitCommits, RollBackGitChanges, RunGitOperation, RunLanguageServer, SaveFiles,
    SaveGitStagedFile, Sessions, ShowGitLog, ShowTerminal, SourceFolder, StartTerminal, StashGitChanges, StopTerminal, StopWorker,
    TagGitCommit, TellGitOfFiles, TerminalInfo, TerminalOutput, TerminalStarted, TextFound, ToggleFilesReadOnly, TrustFolders,
    UndoGitRewriting, UnstashGitChanges, UpdateFromGit, UpdateGitBranch, Updates, UsagesFound, WatchDiskChanges, WatchFolders,
    WatchGitConsole, WatchGitLog, WorkerPath,
};
use jolt_vcs_log::{CommitPlace, HistoryError, KeptRows, NotLinear};
pub use trust::trust_nothing_untold;

/// A path as this computer has it. One of another system is none here.
fn path_buf(path: &WorkerPath) -> PathBuf {
    path.to_path_buf().unwrap_or_default()
}

fn path_bufs(paths: &[WorkerPath]) -> Vec<PathBuf> {
    paths.iter().map(path_buf).collect()
}

/// Whether a command that ran in `folder` is one of the project's repositories'.
fn is_of_project(folder: &Path, project: &Path) -> bool {
    project.starts_with(folder) || folder.starts_with(project)
}

/// What a worker counts from. One that takes the place of another so gives numbers that the other didn't.
fn first_number() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64
}

/// What depends on the program that a worker is in.
#[derive(Clone, Default)]
pub struct Settings {
    pub changes_on_disk: ChangesOnDisk,
    /// How long terminals run without a worker.
    pub terminal_limit: Option<Duration>,
    /// How long language servers run after the Jolt that used them has left.
    pub language_servers_kept_for: Duration,
    /// Called after a client has stopped the worker.
    pub stopped: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// The sessions of the Jolts that connect. Each has a worker, which answers it until the session ends.
pub fn sessions<C: Clock>(
    clock: C,
    settings: Settings,
    spawn: impl Fn(BoxFuture<'static, ()>) + Clone + Send + Sync + 'static,
) -> Arc<Sessions<C>> {
    if settings.terminal_limit.is_some() {
        thread::spawn(terminals::hold_all);
    }
    let of_session = spawn.clone();
    let language_servers = language_servers::Running::new(settings.language_servers_kept_for);
    Sessions::new(clock, spawn, move |pipe| Box::pin(serve(pipe, settings.clone(), language_servers.clone(), of_session.clone())))
}

/// Answers requests until the connection ends, as `jolt_protocol::serve` does.
async fn serve(pipe: Pipe, settings: Settings, language_servers: language_servers::Running, spawn: impl Fn(BoxFuture<'static, ()>)) {
    let projects = folders::Projects::new(settings.changes_on_disk);
    jolt_protocol::serve(pipe, Arc::new(Worker { projects, settings, language_servers, ..Default::default() }), spawn).await;
}

#[derive(Default)]
struct Worker {
    file_commands: file_commands::FileCommands,
    git_logs: git_log::GitLogs,
    language_servers: language_servers::Running,
    projects: folders::Projects,
    searched: search::scopes::Listings,
    settings: Settings,
    stashed_for_rebase: operations::StashedForRebase,
    trust: trust::Trust,
}

#[allow(non_snake_case)]
impl Answers for Worker {
    fn ListLanguageServers(&self, _: ListLanguageServers, _: &Progress) -> Vec<LanguageServer> {
        language_servers::list()
    }

    fn RunLanguageServer(&self, request: RunLanguageServer, updates: Updates<LanguageServerOutput>, heard: Heard<RunLanguageServer>) {
        self.language_servers.run(request, updates, heard, &self.projects);
    }

    fn InstallLanguageServer(&self, request: InstallLanguageServer, progress: &Progress) -> LanguageServerInstallation {
        language_servers::install(request, progress)
    }

    fn TrustFolders(&self, told: TrustFolders, _: &Progress) {
        self.trust.set(told);
    }

    fn StartTerminal(&self, request: StartTerminal, _: &Progress) -> TerminalStarted {
        terminals::start(request, self.settings.terminal_limit)
    }

    fn ListTerminals(&self, request: ListTerminals, _: &Progress) -> Vec<TerminalInfo> {
        terminals::list(request.project.as_ref())
    }

    fn ShowTerminal(&self, request: ShowTerminal, updates: Updates<TerminalOutput>, heard: Heard<ShowTerminal>) {
        terminals::show(&request.id, updates, heard);
    }

    fn StopTerminal(&self, request: StopTerminal, _: &Progress) {
        terminals::stop(&request.id);
    }

    fn StopWorker(&self, _: StopWorker, _: &Progress) {
        terminals::stop_all();
        self.language_servers.stop_all();
        if let Some(stopped) = &self.settings.stopped {
            stopped();
        }
    }

    fn DescribeMachine(&self, _: DescribeMachine, _: &Progress) -> MachineDescription {
        browsing::describe()
    }

    fn BrowseFolders(&self, request: BrowseFolders, _: &Progress) -> Vec<BrowsedFolder> {
        request.folders.iter().map(browsing::list).collect()
    }

    fn FindRepositoryFolders(&self, _: FindRepositoryFolders, _: &Progress) -> Vec<WorkerPath> {
        browsing::with_repositories()
    }

    fn MakeFolder(&self, request: MakeFolder, _: &Progress) -> Result<(), jolt_git::Error> {
        browsing::make(&request.folder)
    }

    fn ReadMachineUsage(&self, request: ReadMachineUsage, _: &Progress) -> MachineUsage {
        machine::usage(&request, &self.language_servers)
    }

    fn FindText(&self, request: FindText, updates: Updates<TextFound>) {
        search::text::find(request, &self.searched, &updates);
    }

    fn FindFiles(&self, request: FindFiles, progress: &Progress) -> FoundFiles {
        search::files::find(&request, &self.searched, progress)
    }

    fn FindUsagesAt(&self, request: FindUsagesAt, updates: Updates<UsagesFound>) {
        search::usages::find(request, &self.searched, &updates);
    }

    fn PlanReplacements(&self, request: PlanReplacements, progress: &Progress) -> PlannedReplacements {
        search::replacements::plan(request, progress)
    }

    fn ListSearchedFiles(&self, request: ListSearchedFiles, _: &Progress) -> Vec<WorkerPath> {
        self.searched.list(&request.scope)
    }

    fn CheckSearchScope(&self, request: CheckSearchScope, _: &Progress) -> Vec<bool> {
        self.searched.check(&request)
    }

    fn FindSharedNames(&self, request: FindSharedNames, _: &Progress) -> Vec<String> {
        self.searched.shared_names(&request)
    }

    fn ReadFile(&self, request: ReadFile, _: &Progress) -> FileOnDisk {
        files::read(&request)
    }

    fn ReadChangedFiles(&self, request: ReadChangedFiles, _: &Progress) -> Vec<FileChange> {
        files::read_changed(&request)
    }

    fn SaveFiles(&self, request: SaveFiles, _: &Progress) -> Vec<FileSaved> {
        files::save(&request)
    }

    fn ToggleFilesReadOnly(&self, request: ToggleFilesReadOnly, _: &Progress) -> Vec<FileToggled> {
        files::toggle_read_only(&request)
    }

    fn ChangeFiles(&self, request: ChangeFiles, _: &Progress) -> FilesChanged {
        self.file_commands.change(&request)
    }

    fn CheckFileCommand(&self, request: CheckFileCommand, _: &Progress) -> Option<FileObstacles> {
        self.file_commands.check(&request)
    }

    fn RepeatFileCommand(&self, request: RepeatFileCommand, _: &Progress) -> FileCommandRepeated {
        self.file_commands.repeat(&request)
    }

    fn ForgetFileCommands(&self, request: ForgetFileCommands, _: &Progress) {
        self.file_commands.forget(&request);
    }

    fn PlanFileCopy(&self, request: PlanFileCopy, _: &Progress) -> Result<Vec<WorkerPath>, Error> {
        file_copies::plan(&request)
    }

    fn CopyFiles(&self, request: CopyFiles, progress: &Progress) -> FilesCopied {
        file_copies::copy(&request, &self.file_commands, progress)
    }

    fn ReadPathKinds(&self, request: ReadPathKinds, _: &Progress) -> Vec<PathKind> {
        request.paths.iter().map(file_commands::kind).collect()
    }

    fn CheckTrash(&self, request: CheckTrash, _: &Progress) -> bool {
        trash::can_move_to_trash(&path_bufs(&request.paths))
    }

    fn CompareFolders(&self, request: CompareFolders, _: &Progress) -> Result<Vec<FolderDifference>, Error> {
        file_copies::compare(&request)
    }

    fn WatchFolders(&self, request: WatchFolders, updates: Updates<Vec<FolderListing>>) {
        self.projects.watch_folders(request, updates);
    }

    fn RefreshFolders(&self, request: RefreshFolders, _: &Progress) -> Vec<FolderListing> {
        self.projects.refresh(&request)
    }

    fn WatchDiskChanges(&self, request: WatchDiskChanges, updates: Updates<DiskChanges>) {
        self.projects.watch_changes(request, updates);
    }

    fn FindExclusion(&self, request: FindExclusion, _: &Progress) -> Option<FileExclusion> {
        let (path, exclusions) =
            (path_buf(&request.path), folders::read_exclusions(&path_buf(&request.project), request.default_exclusions));
        Some(match exclusions.cancel(&path, path.is_dir())? {
            Cancel::Module => FileExclusion::Module,
            Cancel::Line(file, line) => FileExclusion::Line { file: WorkerPath::of_this_computer(&file), line },
            Cancel::Default(line) => FileExclusion::Default(line),
        })
    }

    fn CheckTextFiles(&self, request: CheckTextFiles, _: &Progress) -> Vec<bool> {
        request.paths.iter().map(file_info::holds_text).collect()
    }

    fn InspectFolders(&self, request: InspectFolders, _: &Progress) -> Vec<InspectedFolder> {
        request.folders.iter().map(file_info::inspect).collect()
    }

    fn DescribeFile(&self, request: DescribeFile, _: &Progress) -> Option<FileDescription> {
        file_info::describe(&request.path)
    }

    fn ReadFilesAbove(&self, request: ReadFilesAbove, _: &Progress) -> Vec<FileAbove> {
        file_info::read_above(&request)
    }

    fn LookAroundPath(&self, request: LookAroundPath, _: &Progress) -> PathSurroundings {
        file_info::look_around(&request.path)
    }

    fn FindReferencedFiles(&self, request: FindReferencedFiles, _: &Progress) -> Vec<ReferencedFile> {
        file_info::referenced(&request)
    }

    fn MeasurePictures(&self, request: MeasurePictures, _: &Progress) -> Vec<MeasuredPicture> {
        request.paths.iter().map(file_info::measure).collect()
    }

    fn OverwriteFile(&self, request: OverwriteFile, _: &Progress) -> Result<(), Error> {
        files::write(&request).map_err(|error| Error(error.to_string()))
    }

    fn PlanExclusions(&self, request: PlanExclusions, _: &Progress) -> Vec<PlannedExclusions> {
        let exclusions = folders::read_exclusions(&path_buf(&request.project), request.default_exclusions);
        let mut files: Vec<PlannedExclusions> = Vec::new();
        for path in path_bufs(&request.paths) {
            let Some((file, line)) = exclusions.line_for(&path, path.is_dir()) else {
                log::warn!("{} can't be named in {}", path.display(), exclusions::FILE_NAME);
                continue;
            };
            let on_worker = WorkerPath::of_this_computer(&file);
            match files.iter_mut().find(|other| other.file == on_worker) {
                Some(other) => other.lines.push(line),
                None => {
                    files.push(PlannedExclusions { file: on_worker, lines: vec![line], new_file: exclusions.lines_of_new(&file).to_vec() })
                }
            }
        }
        files
    }

    fn IncludeModuleFolder(&self, request: IncludeModuleFolder, _: &Progress) -> Result<(), Error> {
        let included = module_files::remove_exclude_folder(&path_buf(&request.project), &path_buf(&request.folder));
        included.map_err(|error| Error(error.to_string()))
    }

    fn ReadSourceFolders(&self, request: ReadSourceFolders, _: &Progress) -> Vec<SourceFolder> {
        let sources = module_files::read(&path_buf(&request.project)).sources;
        sources.into_iter().map(|(folder, is_test)| SourceFolder { folder: WorkerPath::of_this_computer(&folder), is_test }).collect()
    }

    fn ReadGitCheckedOut(&self, request: ReadGitCheckedOut, _: &Progress) -> Option<CheckedOut> {
        Some(git::repository(&request.folder)?.checked_out())
    }

    fn ReadGitChanges(&self, request: ReadGitChanges, _: &Progress) -> Option<GitChanges> {
        git::changes(request)
    }

    fn ReadGitCurrentBranches(&self, request: ReadGitCurrentBranches, _: &Progress) -> Vec<Option<String>> {
        request.folders.iter().map(git::branch).collect()
    }

    fn ReadGitPending(&self, request: ReadGitPending, _: &Progress) -> Option<Pending> {
        git::repository(&request.folder)?.pending().ok()
    }

    fn ReadGitRepositories(&self, request: ReadGitRepositories, _: &Progress) -> Vec<Option<GitRepository>> {
        request.folders.iter().map(|folder| repositories::read(folder, request.with_commits)).collect()
    }

    fn ReadGitOrigin(&self, request: ReadGitOrigin, _: &Progress) -> GitOrigin {
        repositories::origin(&request.folder)
    }

    fn FindGitRepositories(&self, _: FindGitRepositories, _: &Progress) -> Vec<GitRepositoryAtHome> {
        std::env::home_dir().map(|home| repositories::find(&home)).unwrap_or_default()
    }

    fn ReadGitWorktreePending(&self, request: ReadGitWorktreePending, _: &Progress) -> Option<Pending> {
        worktrees::pending(&request)
    }

    fn MeasureGitWorktree(&self, request: MeasureGitWorktree, progress: &Progress) -> Option<u64> {
        worktrees::size(&request.folder, progress)
    }

    fn ReadGitRefs(&self, request: ReadGitRefs, _: &Progress) -> Option<GitRefs> {
        git::refs(&request.folder)
    }

    fn AddGitWorktree(&self, request: AddGitWorktree, progress: &Progress) -> AddedGitWorktree {
        worktrees::add(request, progress)
    }

    fn ReadGitWorktreeLoss(&self, request: ReadGitWorktreeLoss, _: &Progress) -> Option<GitWorktreeLoss> {
        worktrees::loss(&request)
    }

    fn DeleteGitWorktree(&self, request: DeleteGitWorktree, _: &Progress) -> Result<(), Error> {
        worktrees::delete(&request)
    }

    fn DeleteUnchangedGitWorktree(&self, request: DeleteUnchangedGitWorktree, _: &Progress) -> GitWorktreeDeletion {
        worktrees::delete_unchanged(&request)
    }

    fn ReadGitFileState(&self, request: ReadGitFileState, _: &Progress) -> GitFileState {
        file_state::read(&request)
    }

    fn FindGitRoots(&self, request: FindGitRoots, _: &Progress) -> Vec<Option<WorkerPath>> {
        let root = |path| Some(WorkerPath::of_this_computer(git::repository(path)?.root()));
        request.paths.iter().map(root).collect()
    }

    fn WatchGitLog(&self, request: WatchGitLog, updates: Updates<Option<GitLogState>>) {
        self.git_logs.watch(request, updates);
    }

    fn RefreshGitLog(&self, request: RefreshGitLog, _: &Progress) -> u64 {
        self.git_logs.refresh(&request)
    }

    fn ShowGitLog(&self, request: ShowGitLog, progress: &Progress) -> Option<GitLogView> {
        self.git_logs.show(request, progress)
    }

    fn ReadGitLogRows(&self, request: ReadGitLogRows, _: &Progress) -> Option<GitLogRows> {
        self.git_logs.rows(&request)
    }

    fn ChangeGitLogView(&self, request: ChangeGitLogView, _: &Progress) -> ChangedGitLogView {
        self.git_logs.change(&request)
    }

    fn FindGitLogFragment(&self, request: FindGitLogFragment, _: &Progress) -> Vec<Range<usize>> {
        self.git_logs.fragment(&request)
    }

    fn FindGitLogCommit(&self, request: FindGitLogCommit, _: &Progress) -> Option<CommitPlace> {
        self.git_logs.find(&request)
    }

    fn ReadGitLogHashes(&self, request: ReadGitLogHashes, _: &Progress) -> Option<Vec<CommitHash>> {
        self.git_logs.hashes(&request)
    }

    fn FollowGitLogRows(&self, request: FollowGitLogRows, _: &Progress) -> Option<KeptRows> {
        self.git_logs.follow(&request)
    }

    fn ReadGitLogUsers(&self, request: ReadGitLogUsers, _: &Progress) -> Vec<String> {
        self.git_logs.users(&request)
    }

    fn ReadGitCommits(&self, request: ReadGitCommits, _: &Progress) -> Vec<Commit> {
        self.git_logs.commits(&request)
    }

    fn ReadGitContainingBranches(&self, request: ReadGitContainingBranches, _: &Progress) -> Vec<Vec<String>> {
        self.git_logs.containing_branches(&request)
    }

    fn CheckGitLinearHistory(&self, request: CheckGitLinearHistory, _: &Progress) -> Option<NotLinear> {
        self.git_logs.why_not_linear(&request)
    }

    fn ReadGitFileHistory(&self, request: ReadGitFileHistory, _: &Progress) -> Result<GitFileHistory, HistoryError> {
        self.git_logs.history(request)
    }

    fn ReadGitFileContent(&self, request: ReadGitFileContent, _: &Progress) -> Result<Vec<u8>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.file_content(&request.revision, &path_buf(&request.path))
    }

    fn ReadGitStagedFile(&self, request: ReadGitStagedFile, _: &Progress) -> Result<Option<StagedFile>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.staged_file(&path_buf(&request.path))
    }

    fn SaveGitStagedFile(&self, request: SaveGitStagedFile, _: &Progress) -> Result<GitStagedSaved, Error> {
        git::save_staged(&request)
    }

    fn FindGitCommittedPath(&self, request: FindGitCommittedPath, _: &Progress) -> PathBuf {
        let Some(repository) = git::repository(&request.folder) else { return PathBuf::default() };
        repository.last_commit_path(&path_buf(&request.path))
    }

    fn FindGitLastRevision(&self, request: FindGitLastRevision, _: &Progress) -> Option<String> {
        let repository = git::repository(&request.folder)?;
        repository.last_revision(&path_buf(&request.path))
    }

    fn CheckGitTracked(&self, request: CheckGitTracked, _: &Progress) -> bool {
        let Some(repository) = git::repository(&request.folder) else { return bool::default() };
        repository.is_tracked(&path_buf(&request.path))
    }

    fn ReadGitFileModes(&self, request: ReadGitFileModes, _: &Progress) -> Result<HashMap<PathBuf, String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.file_modes(&request.revision, &path_bufs(&request.paths))
    }

    fn HashGitContent(&self, request: HashGitContent, _: &Progress) -> Result<String, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.blob_hash(&request.content)
    }

    fn ListGitTrackedFiles(&self, request: ListGitTrackedFiles, _: &Progress) -> Result<Vec<PathBuf>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.tracked_files(&path_buf(&request.path))
    }

    fn ListGitIgnoredPaths(&self, request: ListGitIgnoredPaths, _: &Progress) -> Result<Vec<PathBuf>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.ignored_paths()
    }

    fn ListGitFolder(&self, request: ListGitFolder, _: &Progress) -> Result<Vec<FolderEntry>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.list_folder(&request.revision, &path_buf(&request.at))
    }

    fn AnnotateGitFile(&self, request: AnnotateGitFile, _: &Progress) -> Result<Vec<Option<BlameLine>>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.blame(&path_buf(&request.path), request.revision.as_deref(), request.options)
    }

    fn ReadGitFileRevisions(&self, request: ReadGitFileRevisions, _: &Progress) -> Result<Vec<FileRevision>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.file_history(&request.path, &request.revision)
    }

    fn ReadGitCommitChanges(&self, request: ReadGitCommitChanges, _: &Progress) -> Result<Vec<Change>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commit_changes(&request.hash)
    }

    fn ReadGitChangesToParents(&self, request: ReadGitChangesToParents, _: &Progress) -> Result<Vec<Vec<Change>>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.changes_to_parents(&request.hash, &request.parents)
    }

    fn CompareGitRevisions(&self, request: CompareGitRevisions, _: &Progress) -> Result<Vec<Change>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.differences(&request.from, request.to.as_deref(), &request.paths)
    }

    fn ReadGitCommit(&self, request: ReadGitCommit, _: &Progress) -> Result<Option<Commit>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commit_with(&request.revision)
    }

    fn ReadGitCommitDetails(&self, request: ReadGitCommitDetails, _: &Progress) -> Result<CommitDetails, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commit_details(&request.hash)
    }

    fn ReadGitCommitsBetween(&self, request: ReadGitCommitsBetween, _: &Progress) -> Result<Vec<Commit>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commits_between(&request.from, &request.to)
    }

    fn ReadGitOutgoingCommits(&self, request: ReadGitOutgoingCommits, _: &Progress) -> Result<Vec<Commit>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.outgoing_commits(&request.source, &request.target, &request.remote, request.new_branch)
    }

    fn FindGitCommits(&self, request: FindGitCommits, _: &Progress) -> Result<HashMap<String, String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commits_by_hash(&request.hashes)
    }

    fn ReadGitCommitMessages(&self, request: ReadGitCommitMessages, _: &Progress) -> Result<HashMap<String, String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.messages(&request.commits)
    }

    fn ReadGitCommitSubjects(&self, request: ReadGitCommitSubjects, _: &Progress) -> Result<Vec<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.subjects(&request.commits)
    }

    fn ReadGitLastMessage(&self, request: ReadGitLastMessage, _: &Progress) -> Result<String, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.last_commit_message()
    }

    fn ReadGitSignatures(&self, request: ReadGitSignatures, progress: &Progress) -> Result<HashMap<String, Signature>, Error> {
        let repository = git::changeable(&request.folder)?;
        Ok(repository.signatures(&request.hashes, progress)?.unwrap_or_default())
    }

    fn ResolveGitRevision(&self, request: ResolveGitRevision, _: &Progress) -> Option<String> {
        let repository = git::repository(&request.folder)?;
        repository.resolve(&request.revision)
    }

    fn CountGitCommits(&self, request: CountGitCommits, _: &Progress) -> Option<usize> {
        let repository = git::repository(&request.folder)?;
        repository.count_commits(&request.range)
    }

    fn CountGitDivergence(&self, request: CountGitDivergence, _: &Progress) -> Option<(usize, usize)> {
        let repository = git::repository(&request.folder)?;
        repository.left_right_count(&request.left, &request.right)
    }

    fn FindGitRemoteBranches(&self, request: FindGitRemoteBranches, _: &Progress) -> Vec<String> {
        git::repository(&request.folder).map(|repository| repository.remote_branches_with(&request.hash)).unwrap_or_default()
    }

    fn ReadGitInfo(&self, request: ReadGitInfo, _: &Progress) -> GitInfo {
        let Some(repository) = git::repository(&request.folder) else { return GitInfo::default() };
        let (refs, remotes) = (repository.refs().unwrap_or_default(), repository.remotes_with_urls().unwrap_or_default());
        GitInfo { head: git::head(&repository), refs, remotes }
    }

    fn ReadGitHead(&self, request: ReadGitHead, _: &Progress) -> GitHead {
        let Some(repository) = git::repository(&request.folder) else { return GitHead::default() };
        git::head(&repository)
    }

    fn ListGitRefs(&self, request: ListGitRefs, _: &Progress) -> Result<Vec<Ref>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.refs()
    }

    fn ListGitRemotes(&self, request: ListGitRemotes, _: &Progress) -> Result<Vec<(String, Vec<String>)>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.remotes_with_urls()
    }

    fn ListGitUnmergedBranches(&self, request: ListGitUnmergedBranches, _: &Progress) -> Result<HashSet<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.unmerged_branches()
    }

    fn ListGitStashes(&self, request: ListGitStashes, _: &Progress) -> Result<Vec<StashInfo>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.stash_list()
    }

    fn ReadGitStatus(&self, request: ReadGitStatus, _: &Progress) -> Result<Status, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.status(request.with_ignored)
    }

    fn CheckGitRemote(&self, request: CheckGitRemote, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.ls_remote(&request.url)
    }

    fn AddToGit(&self, request: AddToGit, _: &Progress) -> Result<(), Error> {
        git::changeable(&request.folder)
            .and_then(|repository| if request.as_empty { repository.add_as_empty(&request.paths) } else { repository.add(&request.paths) })
    }

    fn ResetGitPaths(&self, request: ResetGitPaths, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.reset(&request.paths)
    }

    fn RestoreGitPaths(&self, request: RestoreGitPaths, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.revert_unstaged(&request.paths)
    }

    fn RemoveFromGit(&self, request: RemoveFromGit, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.remove_from_index(&request.paths, request.recursive)
    }

    fn RollBackGitChanges(&self, request: RollBackGitChanges, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.rollback(&request.changes, request.delete_added)
    }

    fn CommitToGit(&self, request: CommitToGit, _: &Progress) -> Result<Option<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::commit(&repository, &request)
    }

    fn CommitGitMerge(&self, request: CommitGitMerge, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.merge_commit()
    }

    fn ReadGitSigning(&self, request: ReadGitSigning, _: &Progress) -> Option<GitSigning> {
        let repository = git::repository(&request.folder)?;
        let is_on = repository.config("commit.gpgsign").is_some_and(|value| is_true(&value));
        Some(GitSigning { is_on, key: repository.config("user.signingkey") })
    }

    fn FindGitExcludeFile(&self, request: FindGitExcludeFile, _: &Progress) -> Option<PathBuf> {
        let repository = git::repository(&request.folder)?;
        repository.exclude_file()
    }

    fn StashGitChanges(&self, request: StashGitChanges, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.stash_push(request.keep_index, request.include_untracked, &request.message)
    }

    fn UnstashGitChanges(&self, request: UnstashGitChanges, _: &Progress) -> Result<(), StashPopFailure> {
        let repository = git::changeable(&request.folder).map_err(|error| StashPopFailure::Error(error.0))?;
        repository.unstash(Some(&request.stash), request.pop, request.reinstate_index)
    }

    fn BranchFromGitStash(&self, request: BranchFromGitStash, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.stash_branch(&request.branch, &request.stash)
    }

    fn DropGitStash(&self, request: DropGitStash, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.stash_drop(&request.stash)
    }

    fn ClearGitStashes(&self, request: ClearGitStashes, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.stash_clear()
    }

    fn CreateGitBranch(&self, request: CreateGitBranch, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.create_branch(&request.name, &request.start_point, request.force)
    }

    fn DeleteGitBranch(&self, request: DeleteGitBranch, _: &Progress) -> Result<bool, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::delete_branch(&repository, &request.name)
    }

    fn DeleteGitRemoteBranch(&self, request: DeleteGitRemoteBranch, _: &Progress) -> Result<Vec<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::delete_remote_branch(&repository, &request)
    }

    fn RenameGitBranch(&self, request: RenameGitBranch, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        operations::rename_branch(&repository, &request)
    }

    fn UpdateGitBranch(&self, request: UpdateGitBranch, _: &Progress) -> Result<GitBranchUpdate, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::update_branch(&repository, &request)
    }

    fn CheckGitCommitsBeyond(&self, request: CheckGitCommitsBeyond, _: &Progress) -> bool {
        let Some(repository) = git::repository(&request.folder) else { return bool::default() };
        repository.has_commits_beyond(&request.start_point, &request.branch)
    }

    fn RebaseGitBranch(&self, request: RebaseGitBranch, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.rebase(&request.upstream, &request.branch)
    }

    fn CreateGitTag(&self, request: CreateGitTag, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.create_tag(&request.name, request.force, &request.message, &request.object)
    }

    fn TagGitCommit(&self, request: TagGitCommit, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.create_tag_on(&request.name, &request.commit)
    }

    fn DeleteGitTag(&self, request: DeleteGitTag, _: &Progress) -> Result<Option<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::delete_tag(&repository, &request.name)
    }

    fn RestoreGitTag(&self, request: RestoreGitTag, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.restore_tag(&request.name, &request.target)
    }

    fn DeleteGitRemoteTag(&self, request: DeleteGitRemoteTag, _: &Progress) -> Result<RemoteTagDeletion, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.delete_remote_tag(&request.name, &request.target)
    }

    fn DefineGitRemote(&self, request: DefineGitRemote, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        operations::define_remote(&repository, &request)
    }

    fn RemoveGitRemote(&self, request: RemoveGitRemote, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.remove_remote(&request.name)
    }

    fn FetchFromGit(&self, request: FetchFromGit, progress: &Progress) -> Option<Vec<FetchResult>> {
        let repository = git::repository(&request.folder)?;
        request.remotes.iter().map(|remote| repository.fetch_with(remote, request.tags, progress)).collect()
    }

    fn FetchGitBranch(&self, request: FetchGitBranch, progress: &Progress) -> Option<Result<(), Error>> {
        let repository = match git::changeable(&request.folder) {
            Ok(repository) => repository,
            Err(error) => return Some(Err(error)),
        };
        repository.fetch_branch(&request.remote, &request.branch, progress)
    }

    fn FindGitRemoteCommit(&self, request: FindGitRemoteCommit, progress: &Progress) -> Option<Result<Option<String>, Error>> {
        let repository = match git::changeable(&request.folder) {
            Ok(repository) => repository,
            Err(error) => return Some(Err(error)),
        };
        repository.remote_branch_commit(&request.remote, &request.branch, progress)
    }

    fn PushToGit(&self, request: PushToGit, progress: &Progress) -> Option<GitPushed> {
        let repository = git::repository(&request.folder)?;
        operations::push(&repository, &request.options, progress)
    }

    fn RunGitOperation(&self, request: RunGitOperation, _: &Progress) -> GitOperationDone {
        operations::run(&request)
    }

    fn UpdateFromGit(&self, request: UpdateFromGit, _: &Progress) -> GitUpdate {
        operations::update(&request)
    }

    fn MergeInGit(&self, request: MergeInGit, _: &Progress) -> GitMerge {
        operations::merge(&request)
    }

    fn RebaseGit(&self, request: RebaseGit, _: &Progress) -> GitRebase {
        operations::rebase(&request, &self.stashed_for_rebase)
    }

    fn AbortGitOperation(&self, request: AbortGitOperation, _: &Progress) -> Result<GitStashedChanges, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::abort(&repository, request.state, &self.stashed_for_rebase)
    }

    fn CherryPickGitCommits(&self, request: CherryPickGitCommits, _: &Progress) -> GitAppliedCommits {
        operations::cherry_pick(&request)
    }

    fn RevertGitCommits(&self, request: RevertGitCommits, _: &Progress) -> GitAppliedCommits {
        operations::revert(&request)
    }

    fn ListGitCommitsAfter(&self, request: ListGitCommitsAfter, _: &Progress) -> Result<Vec<String>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.commits_after(request.base.as_deref())
    }

    fn ReadGitCommitsToRebase(&self, request: ReadGitCommitsToRebase, _: &Progress) -> Result<GitCommitsToRebase, Error> {
        let repository = git::changeable(&request.folder)?;
        operations::commits_to_rebase(&repository, request.base.as_deref())
    }

    fn RewriteGitCommits(&self, request: RewriteGitCommits, _: &Progress) -> Result<Option<Rewritten>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.rewrite(request.base.as_deref(), &request.entries)
    }

    fn RewordGitCommit(&self, request: RewordGitCommit, _: &Progress) -> Result<Rewritten, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.reword(&request.commit, &request.message)
    }

    fn UndoGitRewriting(&self, request: UndoGitRewriting, _: &Progress) -> Result<(), Error> {
        let repository = git::changeable(&request.folder)?;
        repository.undo_rewriting(&request.rewritten)
    }

    fn FindGitFileChanges(&self, request: FindGitFileChanges, _: &Progress) -> GitFileChanges {
        file_changes::find(&request)
    }

    fn TellGitOfFiles(&self, request: TellGitOfFiles, _: &Progress) -> bool {
        file_changes::tell(&request)
    }

    fn CloneGitRepository(&self, request: CloneGitRepository, progress: &Progress) -> Option<Result<(), Error>> {
        jolt_git::clone(&request.url, &path_buf(&request.folder), progress)
    }

    fn WatchGitConsole(&self, request: WatchGitConsole, updates: Updates<Vec<ConsoleLine>>) {
        let project = path_buf(&request.folder);
        jolt_git::listen_to_console(move |line| {
            if is_of_project(&line.folder, &project) {
                updates.tell(vec![line.clone()]);
            }
            updates.are_wanted()
        });
    }

    fn CheckGitMergeConflicts(&self, request: CheckGitMergeConflicts, _: &Progress) -> bool {
        let Some(repository) = git::repository(&request.folder) else { return bool::default() };
        repository.has_merges_with_conflicts(&request.base, &request.current)
    }

    fn ReadGitReceivedCommits(&self, request: ReadGitReceivedCommits, _: &Progress) -> Option<GitReceivedCommits> {
        let repository = git::repository(&request.folder)?;
        operations::received(&repository, &request)
    }
}

/// `GitConfigUtil.getBooleanValue`.
fn is_true(value: &str) -> bool {
    matches!(value.to_lowercase().as_str(), "true" | "yes" | "on" | "1")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_git::{FileStatus, RepositoryState};
    use jolt_protocol::{Client, ContentHash, FileToSave, GitChangesByKind, GitRepositoryStatus, GitWorktreeOf, MachinePath, pipe};

    use super::*;

    /// Asks a worker with a repository in which `edited` and `typed` are committed.
    pub(crate) fn with_worker(test: impl FnOnce(&Client, &Path)) {
        let folder = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(folder.path()).unwrap();
        for name in ["edited", "typed"] {
            std::fs::write(root.join(name), "text").unwrap();
        }
        for args in [&["init", "-q", "-b", "main"][..], &["add", "-A"], &["commit", "-q", "-m", "first"]] {
            let settings = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            assert!(Command::new("git").current_dir(&root).args(settings).args(args).status().unwrap().success());
        }
        let (here, there) = pipe();
        let (client, read_answers) = Client::over(here);
        let worker = std::thread::spawn(|| {
            block_on(serve(there, Settings::default(), Default::default(), |task| _ = std::thread::spawn(|| block_on(task))))
        });
        let answers = std::thread::spawn(|| block_on(read_answers));
        test(&client, &root);
        // Both end with the last client.
        drop(client);
        worker.join().unwrap();
        answers.join().unwrap();
    }

    pub(crate) fn on_worker(path: &Path) -> WorkerPath {
        MachinePath::new(path).on_machine()
    }

    #[test]
    fn only_the_project_s_commands() {
        let is_of = |folder: &str| super::is_of_project(Path::new(folder), Path::new("/a/project"));
        assert!(is_of("/a/project") && is_of("/a/project/sub") && is_of("/a"));
        assert!(!is_of("/a/other") && !is_of("/a/project2"));
    }

    #[test]
    fn reads_what_is_checked_out() {
        with_worker(|client, root| {
            let checked_out = block_on(client.ask(ReadGitCheckedOut { folder: on_worker(root) })).unwrap().unwrap();
            assert_eq!((checked_out.state, checked_out.branch.as_deref()), (RepositoryState::Normal, Some("main")));
            assert!(client.supports::<ReadGitCheckedOut>());
            assert_eq!(block_on(client.ask(ReadGitCheckedOut { folder: on_worker(Path::new("/")) })), Ok(None));
        });
    }

    #[test]
    fn what_is_asked_after_a_save_sees_it() {
        with_worker(|client, root| {
            let (path, large) = (on_worker(&root.join("edited")), "a line\n".repeat(200_000));
            for text in [large.as_str(), "short"] {
                let before = std::fs::read(root.join("edited")).unwrap();
                let file = FileToSave { path: path.clone(), expected: Some(ContentHash::of(&before)), content: text.into() };
                let saved = client.ask(SaveFiles { files: vec![file], most: 0 });
                let read = client.ask(ReadFile { path: path.clone(), most: u64::MAX });
                let pending = client.ask(ReadGitPending { folder: on_worker(root) });
                let FileOnDisk::Content { content, .. } = block_on(read).unwrap() else { panic!("no content") };
                assert_eq!(content, text.as_bytes());
                assert_eq!(block_on(pending).unwrap().unwrap().changed, 1);
                assert!(matches!(block_on(saved).unwrap()[..], [FileSaved::Saved(_)]));
            }
        });
    }

    #[test]
    fn reads_what_lists_of_projects_show() {
        with_worker(|client, root| {
            let folders = vec![on_worker(Path::new("/")), on_worker(root)];
            assert_eq!(block_on(client.ask(ReadGitCurrentBranches { folders })), Ok(vec![None, Some("main".into())]));
            std::fs::write(root.join("edited"), "other text").unwrap();
            let pending = block_on(client.ask(ReadGitPending { folder: on_worker(root) })).unwrap();
            assert_eq!(pending, Some(Pending { changed: 1, to_push: 0 }));
        });
    }

    #[test]
    fn reads_worktrees() {
        with_worker(|client, root| {
            let beside = tempfile::tempdir().unwrap();
            let side = dunce::canonicalize(beside.path()).unwrap().join("side");
            let added = Command::new("git").current_dir(root).args(["worktree", "add", "-q", "-b", "side"]).arg(&side).status().unwrap();
            assert!(added.success());
            std::fs::write(side.join("new"), vec![1; 300_000]).unwrap();
            let read = |folder: &Path, with_commits| {
                let mut read = block_on(client.ask(ReadGitRepositories { folders: vec![on_worker(folder)], with_commits })).unwrap();
                read.pop().unwrap()
            };
            assert_eq!(read(Path::new("/"), true), None);
            for with_commits in [false, true] {
                let repository = read(root, with_commits).unwrap();
                assert_eq!((repository.root, repository.branch.as_deref()), (on_worker(root), Some("main")));
                assert!(repository.has_commits && !repository.is_worktree);
                assert_eq!(repository.main_branch.as_deref(), with_commits.then_some("main"));
                let told =
                    |worktree: &jolt_protocol::GitWorktree| (worktree.folder.clone(), worktree.branch.clone().unwrap(), worktree.is_main);
                let expected = [(on_worker(root), "main".into(), true), (on_worker(&side), "side".into(), false)];
                assert_eq!(repository.worktrees.iter().map(told).collect::<Vec<_>>(), expected);
                assert_eq!(repository.worktrees[1].is_merged, with_commits);
                assert_eq!(repository.worktrees[0].message.as_deref(), Some("first"));
            }
            assert!(read(&side, false).unwrap().is_worktree);

            let pending = |worktree| block_on(client.ask(ReadGitWorktreePending { folder: on_worker(root), worktree })).unwrap();
            assert_eq!(pending(on_worker(&side)), Some(Pending { changed: 1, to_push: 0 }));
            assert_eq!(pending(on_worker(beside.path())), None);
            assert!(block_on(client.ask(MeasureGitWorktree { folder: on_worker(&side) })).unwrap().unwrap() >= 300_000);

            let origin = |folder| block_on(client.ask(ReadGitOrigin { folder: on_worker(folder) })).unwrap();
            assert_eq!(origin(root), GitOrigin { branch: Some("main".into()), ..GitOrigin::default() });
            let worktree_of = GitWorktreeOf { shared: Some(on_worker(&root.join(".git"))), main: Some(on_worker(root)) };
            assert_eq!(origin(&side).worktree_of, Some(worktree_of));
        });
    }

    #[test]
    fn reads_what_git_has_of_a_file() {
        with_worker(|client, root| {
            let read = |path: &str, known: bool| {
                let known = known.then(|| on_worker(root));
                block_on(client.ask(ReadGitFileState { path: on_worker(&root.join(path)), known })).unwrap()
            };
            let in_repository = |path: &str| read(path, false).in_repository.unwrap();
            let edited = in_repository("edited");
            assert_eq!((edited.root.clone(), edited.path.clone()), (on_worker(root), "edited".into()));
            assert!(edited.is_tracked && !edited.is_untracked && !edited.is_ignored && edited.statuses.is_empty());
            let state = GitRepositoryStatus {
                state: RepositoryState::Normal,
                has_changes: false,
                has_conflicts: false,
                has_stashes: false,
                has_commits: true,
                has_remotes: false,
            };
            assert_eq!(edited.repository, Some(state));

            std::fs::create_dir(root.join("folder")).unwrap();
            std::fs::write(root.join("folder/new"), "text").unwrap();
            std::fs::write(root.join("folder/left out"), "text").unwrap();
            std::fs::write(root.join(".git/info/exclude"), "left out").unwrap();
            std::fs::write(root.join("edited"), "other text").unwrap();
            assert_eq!(in_repository("edited").statuses, [FileStatus::Modified]);
            assert_eq!(in_repository("typed").repository, Some(GitRepositoryStatus { has_changes: true, ..state }));
            // What is known isn't read again.
            assert_eq!(read("typed", true).in_repository.unwrap().repository, None);
            let new = in_repository("folder/new");
            assert!(new.is_untracked && !new.is_tracked && new.path == Path::new("folder/new"));
            let left_out = in_repository("folder/left out");
            assert!(left_out.is_ignored && !left_out.is_untracked);
            let (folder, all) = (read("folder", false), read("", false));
            assert!(folder.is_folder && folder.in_repository.unwrap().is_tracked);
            assert!(
                all.is_folder && all.in_repository.is_some_and(|all| all.path == Path::new("") && all.statuses == [FileStatus::Modified])
            );

            // Asked for a renamed file alone, git has it as added.
            let git = |args: &[&str]| assert!(Command::new("git").current_dir(root).args(args).status().unwrap().success());
            git(&["mv", "typed", "renamed"]);
            for known in [false, true] {
                assert_eq!(read("renamed", known).in_repository.unwrap().statuses, [FileStatus::Modified]);
            }
            assert_eq!(
                block_on(client.ask(ReadGitFileState { path: on_worker(Path::new("/")), known: None })).unwrap().in_repository,
                None
            );
            let paths = vec![on_worker(&root.join("folder/new")), on_worker(Path::new("/"))];
            assert_eq!(block_on(client.ask(FindGitRoots { paths })), Ok(vec![Some(on_worker(root)), None]));
        });
    }

    #[test]
    fn makes_and_deletes_worktrees() {
        with_worker(|client, root| {
            let beside = tempfile::tempdir().unwrap();
            let beside = dunce::canonicalize(beside.path()).unwrap();
            let folder = on_worker(root);
            let add = |name: &str, branch: Option<&str>, progress: &Progress| {
                let (from, branch) = (if branch.is_some() { "main" } else { "side" }.to_owned(), branch.map(str::to_owned));
                let worktree = on_worker(&beside.join(name));
                let add = AddGitWorktree { folder: folder.clone(), worktree, from, branch, is_trusted: true, shares_branch: false };
                block_on(client.ask_with_progress(add, progress)).unwrap()
            };
            let progress = Progress::default();
            let side = on_worker(&beside.join("side"));
            assert_eq!(add("side", Some("side"), &progress), AddedGitWorktree::Made(side.clone()));
            // What git says.
            assert_eq!(progress.line(), "Preparing worktree (new branch 'side')");
            let AddedGitWorktree::InUse(in_use) = add("other", None, &Progress::default()) else { panic!("it was made") };
            assert_eq!((in_use.branch.as_str(), in_use.folder), ("side", side.clone()));
            let cancelled = Progress::default();
            cancelled.cancel();
            assert_eq!(add("cancelled", Some("cancelled"), &cancelled), AddedGitWorktree::Cancelled);
            assert!(!beside.join("cancelled").exists());

            let refs = block_on(client.ask(ReadGitRefs { folder: folder.clone() })).unwrap().unwrap();
            assert_eq!((refs.current.as_deref(), refs.head.is_some(), refs.has_remotes), (Some("main"), true, false));
            let locals: Vec<_> = refs.locals.iter().map(|local| (local.name.as_str(), local.worktree.clone())).collect();
            assert_eq!(locals, [("main", None), ("side", Some(side.clone()))]);

            let read = ReadGitRepositories { folders: vec![folder.clone()], with_commits: true };
            let commit = block_on(client.ask(read)).unwrap().pop().unwrap().unwrap().worktrees[1].commit.clone().unwrap();
            let delete_unchanged = || {
                let (folder, worktree, commit) = (folder.clone(), side.clone(), commit.clone());
                block_on(client.ask(DeleteUnchangedGitWorktree { folder, worktree, commit, with_branch: true })).unwrap()
            };
            std::fs::write(beside.join("side/new"), "text").unwrap();
            assert_eq!(delete_unchanged(), GitWorktreeDeletion { is_gone: false, error: None });
            let loss = block_on(client.ask(ReadGitWorktreeLoss { folder: folder.clone(), worktree: side.clone() })).unwrap();
            assert_eq!(loss, Some(GitWorktreeLoss { files: 1, branch: Some("side".into()), ..Default::default() }));
            std::fs::remove_file(beside.join("side/new")).unwrap();
            assert_eq!(delete_unchanged(), GitWorktreeDeletion { is_gone: true, error: None });
            assert_eq!(block_on(client.ask(ReadGitRefs { folder: folder.clone() })).unwrap().unwrap().locals.len(), 1);

            assert_eq!(add("side", Some("side"), &Progress::default()), AddedGitWorktree::Made(side.clone()));
            let delete = |worktree| DeleteGitWorktree { folder: folder.clone(), worktree, files_first: false };
            assert_eq!(block_on(client.ask(delete(side))).unwrap(), Ok(()));
            assert!(!beside.join("side").exists());
            // Not the repository's own folder.
            assert!(block_on(client.ask(delete(folder.clone()))).unwrap().is_err() && root.join("edited").exists());
        });
    }

    #[test]
    fn reads_changes_with_those_of_the_editor() {
        with_worker(|client, root| {
            std::fs::write(root.join("edited"), "other text").unwrap();
            std::fs::write(root.join("new"), "text").unwrap();
            let folder = on_worker(root);
            let request =
                ReadGitChanges { folder, by_stage: false, unsaved: vec![on_worker(&root.join("typed"))], unsaved_staged: Vec::new() };
            let read = block_on(client.ask(request.clone())).unwrap().unwrap();
            let Ok(GitChangesByKind::Status(status)) = read.changes else { panic!("{read:?}") };
            assert_eq!(status.changes.iter().map(|change| change.path.to_str().unwrap()).collect::<Vec<_>>(), ["edited", "typed"]);
            assert_eq!(status.unversioned, [Path::new("new")]);
            let read = block_on(client.ask(ReadGitChanges { by_stage: true, ..request })).unwrap().unwrap();
            let Ok(GitChangesByKind::Records(records)) = read.changes else { panic!("{read:?}") };
            assert_eq!(records.len(), 3);
        });
    }
}
