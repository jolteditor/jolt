// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/status/GitChangesCollector.java
// - plugins/git4idea/backend/src/index/GitIndexStatusUtil.kt
// - plugins/git4idea/backend/src/repo/GitRepositoryReader.kt
// - plugins/git4idea/backend/src/checkin/GitRepositoryCommitter.kt
// - plugins/git4idea/backend/src/checkin/GitCheckinEnvironment.kt
// - plugins/git4idea/backend/src/index/GitFileStatus.kt
// - plugins/git4idea/backend/src/index/GitIndexUtil.java
// - plugins/git4idea/backend/src/util/GitFileUtils.kt
// - plugins/git4idea/backend/src/annotate/GitAnnotationProvider.java
// - plugins/git4idea/backend/src/commands/GitImpl.java (push)
// - plugins/git4idea/backend/src/push/GitPushNativeResult.java
// - plugins/git4idea/backend/src/push/GitPushNativeResultParser.java
// - plugins/git4idea/backend/src/push/GitOutgoingCommitsProvider.java
// - plugins/git4idea/backend/src/actions/GitPull.java
// - plugins/git4idea/backend/src/actions/GitMerge.java
// - plugins/git4idea/backend/src/merge/GitMergeDialog.kt (loadUnmergedBranchesForRoot)
// - plugins/git4idea/backend/src/update/GitMergeUpdater.java
// - plugins/git4idea/backend/src/update/GitRebaseUpdater.java
// - plugins/git4idea/backend/src/update/GitRebaseOverMergeProblem.java
// - plugins/git4idea/backend/src/rebase/GitRebaser.java
// - plugins/git4idea/backend/src/rebase/GitRebaseProblemDetector.java
// - plugins/git4idea/backend/src/stash/GitStashChangesSaver.java
// - plugins/git4idea/backend/src/stash/GitStashUtils.kt
// - platform/vcs-impl/src/com/intellij/vcs/VcsLocaleHelper.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/impl/VcsStatusMerger.kt
// - plugins/git4idea/backend/src/repo/GitRecentCheckoutBranches.kt
// - plugins/git4idea/backend/src/commands/GitImplBase.java (looksLikeProgress)
// - plugins/git4idea/backend/src/config/GitExecutableManager.java

//! Git support, as git4idea gives it: a repository's state read from its `.git` directory, and
//! the rest from the `git` executable (`git status --porcelain -z`, `git commit -F`).

pub mod ref_name;

mod all_commits;
mod ansi_escapes;
mod checkout;
mod cloning;
mod console;
mod file_history;
mod hashes;
mod pending;
mod progress;
#[cfg(test)]
mod random_changes;
#[cfg(test)]
mod random_rewriting;
mod remote_commits;
mod rewriting;
mod signatures;
mod tags;
mod worktree_commits;
mod worktrees;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, RwLock};

pub use all_commits::{CommitHash, LogQuery, QueryText, RecentCommits, TimedCommit};
pub use checkout::{Checkout, Overwritten, ResetMode};
pub use cloning::{clone, clone_fraction, clone_name, clone_url, is_clone_url};
pub use console::{ConsoleKind, ConsoleLine, listen_to_console, print_to_console};
pub use file_history::FileRevision;
pub use pending::Pending;
pub use progress::{Progress, transferred};
pub use rewriting::{MovedBranch, RebaseAction, RebaseEntry, Rewritten};
pub use signatures::{Signature, Unverified};
pub use tags::RemoteTagDeletion;
pub use worktree_commits::{WorktreeCommit, WorktreeCommits};
pub use worktrees::{LinkedWorktree, NewWorktree, OnlyThere, Worktree, WorktreeFailure};

/// The git executable Settings names (`GitExecutableManager.getPathToGit`); `None` runs `git`
/// from the `PATH`, as the detected default does.
static EXECUTABLE: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Sets the git executable every command runs: the Version Control > Git page's path, or `None`
/// for the one on the `PATH`.
pub fn set_executable(path: Option<PathBuf>) {
    *EXECUTABLE.write().unwrap_or_else(|e| e.into_inner()) = path;
}

/// Whether git may run for a path, see [`set_trust_check`].
static TRUST_CHECK: RwLock<Option<fn(&Path) -> bool>> = RwLock::new(None);

/// Sets which paths [`Repository::discover`] finds a repository for. Git runs programs a
/// repository's configuration names (`core.fsmonitor`, hooks, filters), so it must not run in a
/// project the user doesn't trust (`NewMappings.updateActiveVcses`,
/// `ExecutableValidator.isExecutableValid`). Without a check, every path has one.
pub fn set_trust_check(check: fn(&Path) -> bool) {
    *TRUST_CHECK.write().unwrap_or_else(|e| e.into_inner()) = Some(check);
}

/// Whether git may run programs that what is in `path` names, see [`set_trust_check`].
pub fn is_trusted(path: &Path) -> bool {
    let check = *TRUST_CHECK.read().unwrap_or_else(|e| e.into_inner());
    check.is_none_or(|trusted| trusted(path))
}

/// The git executable commands run (`GitExecutableManager.getPathToGit`).
pub fn executable() -> PathBuf {
    EXECUTABLE.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| PathBuf::from("git"))
}

/// A `git` command run in `folder`, as `GitHandler` sets it up: paths printed as they are, no signatures in logs, and no
/// optional locks so it does not contend with other git processes.
fn git_in(folder: &Path) -> Command {
    let mut command = Command::new(executable());
    command
        .current_dir(folder)
        .args(["-c", "core.quotepath=false", "-c", "log.showSignature=false"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        // `VcsLocaleHelper.getDefaultLocaleEnvironmentVars`: git's messages in English, which
        // the operations read.
        .env("LANGUAGE", "")
        .env("LC_ALL", "en_US.UTF-8");
    jolt_env::without_console(&mut command);
    command
}

/// Runs a command that reads `input`.
fn run_with_input(command: &mut Command, input: impl Into<Vec<u8>>) -> Result<Output> {
    let run = console::Run { input: Some(input.into()), ..console::Run::default() };
    console::run(command, run).map_err(|error| Error(format!("cannot run git: {error}")))
}

/// A Git repository: its working tree root and its `.git` directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    root: PathBuf,
    git_dir: PathBuf,
}

/// Something in a folder of a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderEntry {
    /// From the repository's root.
    pub path: PathBuf,
    pub kind: FolderEntryKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderEntryKind {
    Folder,
    File,
    /// Another repository's commit.
    Submodule,
}

/// The comment character of the interactive rebases that the IDE runs (`GitUtil.COMMENT_CHAR`).
const REBASE_COMMENT_CHAR: char = '\u{1}';

/// A file's status in a change (`FileStatus`), from the status codes git reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    /// Merged with conflicts.
    Conflict,
}

/// A file whose changes a commit takes in part: what it is to be then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialFile {
    pub path: PathBuf,
    /// The path that a rename left.
    pub old_path: Option<PathBuf>,
    pub content: Vec<u8>,
}

/// What a commit takes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitContent {
    /// Files as they are on disk.
    pub files: Vec<PathBuf>,
    /// Where files were that are gone or were moved. What is on disk there by now stays out, unless it is one of the `files`.
    pub removed: Vec<PathBuf>,
    pub parts: Vec<PartialFile>,
}

impl CommitContent {
    /// Takes all of a change (`ChangedPath`).
    pub fn add(&mut self, change: &Change) {
        self.removed.extend(change.old_path.clone());
        if change.status == FileStatus::Deleted { &mut self.removed } else { &mut self.files }.push(change.path.clone());
    }
}

/// What `git log` starts from for the commits of all references (`GitLogUtil.LOG_ALL`).
pub const LOG_ALL: [&str; 4] = ["--branches", "--remotes", "--tags", "HEAD"];

/// A change of a file against `HEAD` (`Change`): its path relative to the root, its status and,
/// for a rename, the path it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub status: FileStatus,
    pub old_path: Option<PathBuf>,
}

/// `Repository.State`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RepositoryState {
    #[default]
    Normal,
    Merging,
    Rebasing,
    Detached,
    /// A cherry-pick in progress.
    Grafting,
    Reverting,
}

/// What a repository has checked out, or what it is in the middle of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedOut {
    pub state: RepositoryState,
    /// During a rebase, the branch that is rebased.
    pub branch: Option<String>,
    /// Without a branch: the start of the commit's hash, and a tag of the commit.
    pub detached_hash: Option<String>,
    pub tag: Option<String>,
}

/// The working tree's state: the changes against `HEAD` and the files git does not track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub changes: Vec<Change>,
    pub unversioned: Vec<PathBuf>,
    /// The ignored files, and the folders that are ignored as a whole, whose paths end with a separator.
    pub ignored: Vec<PathBuf>,
}

/// A commit as the log shows it (`VcsCommitMetadata`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_email: String,
    /// Seconds since the epoch.
    pub author_time: i64,
    pub committer: String,
    pub committer_email: String,
    /// Seconds since the epoch (`VcsShortCommitDetails.getCommitTime`), which the log's date
    /// filter compares.
    pub commit_time: i64,
    pub subject: String,
    /// The whole message (`VcsCommitMetadata.getFullMessage`), which the log's text filter
    /// searches.
    pub message: String,
}

impl Commit {
    /// The commits in what a [`Repository::log_command`] prints.
    fn parse_all(records: &str) -> Vec<Self> {
        records.split('\0').filter_map(|record| Self::parse(record.trim_start_matches('\n'))).collect()
    }

    /// A commit in the format of `Repository::log_records`.
    fn parse(record: &str) -> Option<Self> {
        let fields: Vec<&str> = record.split('\x1f').collect();
        let [hash, parents, author, email, time, committer, committer_email, commit_time, subject, message] = fields[..] else {
            return None;
        };
        Some(Self {
            hash: hash.to_owned(),
            parents: parents.split_whitespace().map(str::to_owned).collect(),
            author: author.to_owned(),
            author_email: email.to_owned(),
            author_time: time.parse().unwrap_or(0),
            committer: committer.to_owned(),
            committer_email: committer_email.to_owned(),
            commit_time: commit_time.parse().unwrap_or(0),
            subject: subject.to_owned(),
            message: message.trim_end_matches('\n').to_owned(),
        })
    }
}

/// What the log's details show of a commit besides its row (`VcsCommitMetadata`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    pub committer: String,
    pub committer_email: String,
    /// Seconds since the epoch.
    pub commit_time: i64,
    pub message: String,
}

/// A commit that lines of a file come from, as `git blame --porcelain` reports it (`GitFileAnnotation.CommitInfo`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlameCommit {
    pub hash: String,
    pub author: String,
    pub author_mail: String,
    /// Seconds since the epoch.
    pub author_time: i64,
    pub committer_time: i64,
    pub summary: String,
    /// The file's path in it, from the repository's root.
    pub path: PathBuf,
    /// The commit that the file had before, and its path in that one.
    pub previous: Option<(String, PathBuf)>,
}

/// Where a line comes from (`GitFileAnnotation.LineInfo`): its commit, and its index in the file there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    pub commit: Arc<BlameCommit>,
    pub original_line: usize,
}

/// `GitVcsApplicationSettings.AnnotateDetectMovementsOption`: whose lines are followed where they were moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetectMovements {
    #[default]
    None,
    /// Within the file.
    Inner,
    /// Across the files of a commit.
    Outer,
}

/// How lines are followed to their commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlameOptions {
    /// `ANNOTATE_IGNORE_SPACES`.
    pub ignore_whitespaces: bool,
    pub movements: DetectMovements,
}

impl Default for BlameOptions {
    fn default() -> Self {
        Self { ignore_whitespaces: true, movements: DetectMovements::None }
    }
}

/// The kind of a reference (`GitRefManager`'s types).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefKind {
    LocalBranch,
    RemoteBranch,
    Tag,
}

/// A stash (`StashInfo`): its commit, its name (`stash@{0}`), the branch it was made on as its
/// subject says ("WIP on main"), its message and when it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashInfo {
    pub hash: String,
    pub stash: String,
    pub branch: Option<String>,
    pub message: String,
    pub author_time: i64,
}

/// A branch or tag and the commit it points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub kind: RefKind,
    pub target: String,
    /// A local branch's upstream (`GitBranchTrackInfo`): its remote, and the remote branch's
    /// name as the log shows it (`origin/master`).
    pub upstream: Option<(String, String)>,
}

/// `GitFetchTagsMode`: which tags `git fetch` brings, as the Git settings choose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FetchTagsMode {
    /// Git's own default: tags pointing into the fetched history.
    #[default]
    Default,
    PruneTags,
    AllTags,
    NoTags,
}

impl FetchTagsMode {
    /// The mode by its index in the settings' list.
    pub fn from_index(index: usize) -> Self {
        [Self::Default, Self::PruneTags, Self::AllTags, Self::NoTags].get(index).copied().unwrap_or_default()
    }

    /// The `git fetch` option it adds.
    pub fn param(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::PruneTags => Some("--prune-tags"),
            Self::AllTags => Some("--tags"),
            Self::NoTags => Some("--no-tags"),
        }
    }
}

/// How a push may overwrite the remote branch (`GitPushOperation.ForceMode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Force {
    None,
    Force,
    /// `--force-with-lease`, expecting the remote branch at this commit.
    WithLease {
        branch: String,
        hash: String,
    },
}

/// A push (`GitPushParams`): the remote, the refspec, and its options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushOptions {
    pub remote: String,
    pub spec: String,
    pub set_upstream: bool,
    pub force: Force,
    /// `GitPushTagMode.getArgument`: `--tags` or `--follow-tags`.
    pub tag_mode: Option<String>,
    pub skip_hooks: bool,
}

/// `GitPushNativeResult.Type`: a ref's result, by its porcelain flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushRefType {
    Success,
    ForcedUpdate,
    Deleted,
    NewRef,
    Rejected,
    UpToDate,
}

/// One ref's line of `git push --porcelain` (`GitPushNativeResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushRefResult {
    pub kind: PushRefType,
    /// The source ref.
    pub from: String,
    pub reason: Option<String>,
    /// `old..new` when the summary is one.
    pub range: Option<String>,
}

impl PushRefResult {
    /// `isNonFFUpdate`: rejected as not a fast-forward, for unfetched commits or a failed lock.
    pub fn is_non_ff(&self) -> bool {
        let reason = self.reason.as_deref().unwrap_or("").to_lowercase();
        self.kind == PushRefType::Rejected && ["non-fast-forward", "fetch first", "failed to lock"].iter().any(|r| reason.contains(r))
    }

    /// `isStaleInfo`: a force-with-lease push the remote's moved on from.
    pub fn is_stale_info(&self) -> bool {
        self.kind == PushRefType::Rejected && self.reason.as_deref().unwrap_or("").to_lowercase().contains("stale info")
    }

    pub fn is_fetch_first(&self) -> bool {
        self.reason.as_deref().unwrap_or("").to_lowercase().contains("fetch first")
    }
}

/// What a push reported: its refs' results, or the error when it reported none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PushOutput {
    pub results: Vec<PushRefResult>,
    pub error: Option<String>,
}

/// `GitPushNativeResultParser.parse`: the lines `<flag>\t<from>:<to>\t<summary> (<reason>)`.
pub fn parse_push_output<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<PushRefResult> {
    lines
        .filter_map(|line| {
            // The flag is the character before the first tab.
            let tab = line.find('\t')?;
            let flag = line[..tab].chars().last()?;
            let kind = match flag {
                ' ' => PushRefType::Success,
                '+' => PushRefType::ForcedUpdate,
                '-' => PushRefType::Deleted,
                '*' => PushRefType::NewRef,
                '!' => PushRefType::Rejected,
                '=' => PushRefType::UpToDate,
                _ => return None,
            };
            let mut fields = line[tab + 1..].splitn(2, '\t');
            let refs = fields.next()?;
            let rest = fields.next()?;
            let (from, to) = refs.split_once(':')?;
            if from.is_empty() || to.is_empty() || from.contains(char::is_whitespace) {
                return None;
            }
            let (summary, reason) = match rest.find('(') {
                Some(open) => (&rest[..open], rest[open + 1..].rfind(')').map(|close| rest[open + 1..open + 1 + close].to_owned())),
                None => (rest, None),
            };
            let summary = summary.trim();
            let is_range = summary.split_once("..").is_some_and(|(old, new)| {
                let new = new.trim_start_matches('.');
                !old.is_empty() && !new.is_empty() && old.chars().chain(new.chars()).all(|c| c.is_ascii_hexdigit())
            });
            Some(PushRefResult { kind, from: from.to_owned(), reason, range: is_range.then(|| summary.to_owned()) })
        })
        .collect()
}

/// What stopped a merge or rebase that updates a branch (`GitMergeUpdater`, `GitRebaseUpdater`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateFailure {
    /// It stopped at conflicts.
    Conflicts,
    /// Local changes to these files would be overwritten.
    LocalChangesOverwritten(Overwritten),
    /// These untracked files would be overwritten.
    UntrackedOverwritten(Overwritten),
    /// Conflicts have to be resolved first; only a checkout and a merge tell.
    Unmerged,
    /// Another worktree, in `folder`, has the branch checked out; only a checkout tells.
    InUse {
        branch: String,
        folder: PathBuf,
        message: String,
    },
    Error(String),
}

impl UpdateFailure {
    /// How git put it, to be shown; nothing where Jolt has words of its own.
    pub fn presentable(&self) -> String {
        match self {
            Self::Error(message) | Self::InUse { message, .. } => Error(message.clone()).presentable(),
            Self::LocalChangesOverwritten(blocked) | Self::UntrackedOverwritten(blocked) => Error(blocked.message.clone()).presentable(),
            Self::Conflicts | Self::Unmerged => String::new(),
        }
    }
}

/// Why `git branch -d` failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteFailure {
    NotFullyMerged,
    Error(String),
}

/// What stopped `git stash pop` (`GitStashUtils.unstash`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StashPopFailure {
    IndexConflict(String),
    Conflicts,
    UntrackedOverwritten,
    LocalChangesOverwritten,
    Error(String),
}

/// A rebase's result: `GitRebaseProblemDetector`'s conflict messages.
fn rebase_outcome(output: std::io::Result<Output>) -> std::result::Result<(), UpdateFailure> {
    update_outcome(
        output,
        &[
            "Merge conflict in",
            "after resolving the conflicts, mark the corrected paths",
            "After resolving the conflicts, mark them with",
            "Resolve all conflicts manually, mark them as resolved with",
            "You must edit all merge conflicts",
            "Failed to merge in the changes",
            "could not apply",
        ],
    )
}

/// `GitSimpleEventDetector.Event.matches`: whether git says one of `messages`, in any case.
fn mentions(text: &str, messages: &[&str]) -> bool {
    let text = text.to_lowercase();
    messages.iter().any(|message| text.contains(&message.to_lowercase()))
}

/// A merge's or rebase's outcome from its output: done, or stopped at conflicts (a line with one
/// of `conflicts`), at files it would overwrite, or at an error.
fn update_outcome(output: std::io::Result<Output>, conflicts: &[&str]) -> std::result::Result<(), UpdateFailure> {
    let output = output.map_err(|error| UpdateFailure::Error(format!("cannot run git: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<&str> = stdout.lines().chain(stderr.lines()).collect();
    if lines.iter().any(|line| mentions(line, conflicts)) {
        return Err(UpdateFailure::Conflicts);
    }
    // `getErrorOutput`: the error lines, without progress.
    let errors: Vec<&str> = stderr.lines().map(str::trim_end).filter(|line| !is_progress_line(line)).collect();
    let text = if errors.is_empty() { stdout.trim().to_owned() } else { errors.join("\n") };
    Err(UpdateFailure::Error(checkout::overwritten(&lines, text)?))
}

/// What fetching one remote did (`GitFetchSupportImpl.SingleRemoteResult`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchResult {
    pub remote: String,
    /// The error git reported, when the fetch failed.
    pub error: Option<String>,
    /// The remote branches the fetch deleted.
    pub pruned: Vec<String>,
}

/// `PRUNE_PATTERN` (`\s*x\s*\[deleted\].*->\s*(\S*)`): the branch a "x [deleted] (none) ->
/// origin/branch" line deleted.
fn pruned_ref(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('x')?.trim_start().strip_prefix("[deleted]")?;
    let (_, after) = rest.rsplit_once("->")?;
    after.split_whitespace().next()
}

/// `GitImplBase.looksLikeProgress`: a progress line ("Receiving objects: 50% (1/2)", or one of
/// the indicators, perhaps after "remote: "), which the error output leaves out; also a line git
/// redraws with a carriage return, or an empty one.
pub fn is_progress_line(line: &str) -> bool {
    const INDICATORS: [&str; 11] = [
        "Counting objects: ",
        "Enumerating objects: ",
        "Compressing objects: ",
        "Writing objects: ",
        "Receiving objects: ",
        "Resolving deltas: ",
        "Finding sources: ",
        "Updating files: ",
        "Checking out files: ",
        "Expanding reachable commits in commit graph: ",
        "Delta compression using up to ",
    ];
    if line.contains('\r') || line.trim().is_empty() {
        return true;
    }
    // `PROGRESS_PATTERN`: `.*:\s*\d{1,3}% \(\d+/\d+\).*`.
    static PROGRESS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let progress = PROGRESS.get_or_init(|| regex::Regex::new(r"^.*:\s*\d{1,3}% \(\d+/\d+\).*$").expect("progress pattern"));
    if progress.is_match(line) {
        return true;
    }
    let text = line.strip_prefix("remote: ").unwrap_or(line);
    INDICATORS.iter().any(|prefix| line.starts_with(prefix) || text.starts_with(prefix))
}

/// A failed git command, with what it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl Error {
    /// `GitCommandResult.getPresentableErrorOutput`: the output's lines (split at line feeds and
    /// carriage returns, `BufferingTextSplitter`) less progress (`looksLikeProgress`) and git's
    /// ASCII art banners (`isGitErrorHeaderLine`), each without its `fatal:` or `error:` prefix
    /// (`GitUtil.cleanupErrorPrefixes`).
    pub fn presentable_lines(&self) -> Vec<String> {
        self.0
            .split(['\n', '\r'])
            .filter(|line| line.trim().is_empty() || !is_progress_line(line))
            .filter(|line| !(line.starts_with('@') && line.ends_with('@')))
            .map(cleanup_error_prefixes)
            .collect()
    }

    /// The same as one text, less the empty lines.
    pub fn presentable(&self) -> String {
        self.presentable_lines().into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n")
    }

    /// `getErrorOutputAsHtmlString`: the presentable lines escaped (`XmlStringUtil.escapeString`),
    /// the empty ones left out (`Strings.join` with a function), a line break between them.
    pub fn html(&self) -> String {
        self.presentable_lines()
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| line.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"))
            .collect::<Vec<_>>()
            .join("<br/>")
    }
}

/// `GitUtil.cleanupErrorPrefixes`: a message trimmed, without its `fatal:` and then `error:`
/// prefix.
pub fn cleanup_error_prefixes(message: &str) -> String {
    let mut message = message.trim();
    for prefix in ["fatal:", "error:"] {
        if let Some(rest) = message.strip_prefix(prefix) {
            message = rest.trim();
        }
    }
    message.to_owned()
}

pub type Result<T> = std::result::Result<T, Error>;

/// A path that git doesn't take for a pattern: `[id].tsx` would stand for `d.tsx` too. The option for all paths of a command,
/// `--literal-pathspecs`, would reach the commands of its hooks.
fn literal(path: impl AsRef<Path>) -> std::ffi::OsString {
    let path = path.as_ref().as_os_str();
    let mut spec = std::ffi::OsString::from(if path.is_empty() { "" } else { ":(literal)" });
    spec.push(path);
    spec
}

/// The most characters of paths that one command is given (`VcsFileUtil.FILE_PATH_LIMIT`): all of it has to fit in 32,767 on Windows.
/// Other systems take a megabyte or more, and a command may have to write a large index each time.
const PATHS_LENGTH: usize = if cfg!(windows) { 7600 } else { 200_000 };

/// Splits paths over several commands (`VcsFileUtil.chunkArguments`).
fn chunks<T>(paths: &[T], length: impl Fn(&T) -> usize) -> Vec<&[T]> {
    let mut chunks = Vec::new();
    let (mut start, mut size) = (0, 0);
    for (index, path) in paths.iter().enumerate() {
        let length = length(path);
        if index > start && size + length > PATHS_LENGTH {
            chunks.push(&paths[start..index]);
            (start, size) = (index, 0);
        }
        size += length;
    }
    chunks.extend((start < paths.len()).then(|| &paths[start..]));
    chunks
}

/// The address of `origin` in the settings `text`, or else of the first remote.
fn remote_in(text: &str) -> Option<String> {
    let mut section = None;
    let mut first = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.strip_prefix("[remote \"").and_then(|rest| rest.split_once("\"]")).map(|(name, _)| name);
            continue;
        }
        let (Some(name), Some((key, value))) = (section, line.split_once('=')) else { continue };
        if !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let url = setting_value(value);
        if name == "origin" {
            return Some(url);
        }
        first.get_or_insert(url);
    }
    first
}

/// What git reads from the text after a setting's `=`: without quotes and a comment at its end, and with its escapes undone, as in
/// `C:\\work` for `C:\work`.
fn setting_value(text: &str) -> String {
    let mut value = String::new();
    let mut is_quoted = false;
    // Spaces at the end count only in quotes.
    let mut kept = 0;
    let mut chars = text.trim_start().chars();
    while let Some(char) = chars.next() {
        match char {
            '"' => is_quoted = !is_quoted,
            '#' | ';' if !is_quoted => break,
            '\\' => match chars.next() {
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('b') => _ = value.pop(),
                Some(other) => value.push(other),
                None => break,
            },
            _ => value.push(char),
        }
        if is_quoted || !char.is_whitespace() {
            kept = value.len();
        }
    }
    value.truncate(kept);
    value
}

/// A path as git writes it. Other systems than Windows allow a backslash in a name.
pub fn with_slashes(path: &Path) -> String {
    let path = path.to_string_lossy();
    if cfg!(windows) { path.replace('\\', "/") } else { path.into_owned() }
}

impl Repository {
    /// The repository `path` is in, unless the project isn't trusted ([`set_trust_check`]).
    pub fn discover(path: &Path) -> Option<Self> {
        if is_trusted(path) { Self::locate(path) } else { None }
    }

    /// The repository `path` is in, trusted or not, only for reading its place and its files: run
    /// no git command in it. It is the nearest ancestor with a `.git` directory, or a `.git` file
    /// pointing to one (a worktree or submodule).
    pub fn locate(path: &Path) -> Option<Self> {
        path.ancestors().find_map(Self::at)
    }

    /// The repository with this very folder, only for reading its place and its files.
    pub fn at(folder: &Path) -> Option<Self> {
        let dot_git = folder.join(".git");
        if dot_git.is_dir() {
            return Some(Self { root: folder.to_path_buf(), git_dir: dot_git });
        }
        if !dot_git.is_file() {
            return None;
        }
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let target = Path::new(text.trim().strip_prefix("gitdir:")?.trim());
        let git_dir = if target.is_absolute() { target.to_path_buf() } else { folder.join(target) };
        Some(Self { root: folder.to_path_buf(), git_dir })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The current branch (`GitRepositoryReader.readHead`): the name `HEAD` refers to, or `None`
    /// when `HEAD` is detached.
    pub fn current_branch(&self) -> Option<String> {
        let head = std::fs::read_to_string(self.git_dir.join("HEAD")).ok()?;
        head.trim().strip_prefix("ref: refs/heads/").map(str::to_owned)
    }

    /// The branch being rebased (`GitRepositoryReader.findRebaseBranch`), while a rebase has `HEAD` detached.
    pub fn rebased_branch(&self) -> Option<String> {
        ["rebase-apply", "rebase-merge"].iter().find_map(|folder| {
            let name = std::fs::read_to_string(self.git_dir.join(folder).join("head-name")).ok()?;
            name.trim().strip_prefix("refs/heads/").map(str::to_owned)
        })
    }

    /// The commit of a detached `HEAD`, shortened (`DvcsUtil.getShortHash`).
    pub fn detached_hash(&self) -> Option<String> {
        let head = std::fs::read_to_string(self.git_dir.join("HEAD")).ok()?;
        let hash = head.trim();
        (!hash.is_empty() && !hash.starts_with("ref: ")).then(|| hash.chars().take(8).collect())
    }

    pub fn checked_out(&self) -> CheckedOut {
        let state = self.state();
        let detached = state == RepositoryState::Detached;
        CheckedOut {
            state,
            branch: if state == RepositoryState::Rebasing { self.rebased_branch() } else { self.current_branch() },
            detached_hash: detached.then(|| self.detached_hash()).flatten(),
            tag: detached.then(|| self.tag_at_head()).flatten(),
        }
    }

    /// The first of the tags on the commit that is checked out (`GitRefUtil.getCurrentReference`).
    pub fn tag_at_head(&self) -> Option<String> {
        let output = self.run(self.git().args(["tag", "--points-at", "HEAD"])).ok()?;
        String::from_utf8_lossy(&output.stdout).lines().next().map(str::to_owned)
    }

    /// What the repository is in the middle of (`GitRepositoryReader.readRepositoryState`): a
    /// merge, a rebase, a detached `HEAD`, a cherry-pick or a revert, checked in that order.
    pub fn state(&self) -> RepositoryState {
        let exists = |name: &str| self.git_dir.join(name).exists();
        if exists("MERGE_HEAD") {
            RepositoryState::Merging
        } else if exists("rebase-apply") || exists("rebase-merge") {
            RepositoryState::Rebasing
        } else if self.current_branch().is_none() {
            RepositoryState::Detached
        } else if exists("CHERRY_PICK_HEAD") {
            RepositoryState::Grafting
        } else if exists("REVERT_HEAD") {
            RepositoryState::Reverting
        } else {
            RepositoryState::Normal
        }
    }

    /// Whether the repository has remotes (`GitConfig.parseRemotes`: `[remote "name"]` sections).
    pub fn has_remotes(&self) -> bool {
        std::fs::read_to_string(self.common_dir().join("config"))
            .is_ok_and(|config| config.lines().any(|line| line.trim_start().starts_with("[remote ")))
    }

    /// The address of `origin`, or else of the first remote, as the repository's own settings have it. It is read without git, so
    /// that it can be told of a project that isn't trusted.
    pub fn written_remote(&self) -> Option<String> {
        use std::io::Read as _;
        // Nobody writes one as long by hand.
        const LONGEST: u64 = 1 << 20;
        let mut text = Vec::new();
        std::fs::File::open(self.common_dir().join("config")).ok()?.take(LONGEST).read_to_end(&mut text).ok()?;
        remote_in(&String::from_utf8_lossy(&text))
    }

    /// Whether anything is stashed (`refs/stash`).
    pub fn has_stashes(&self) -> bool {
        ["refs/stash", "logs/refs/stash"].into_iter().any(|name| self.common_dir().join(name).exists())
    }

    /// The status of the files at `path` (a file or a folder, from the root), as `status_records`
    /// reads it for the whole tree.
    pub fn status_of(&self, path: &Path) -> Result<Vec<StatusRecord>> {
        let output =
            self.run(self.git().args(["status", "--porcelain", "-z", "--untracked-files=all", "--ignored=no", "--"]).arg(literal(path)))?;
        let records = parse_status(&String::from_utf8_lossy(&output.stdout))?;
        Ok(self.without_worktrees(records, &self.root, |record| &record.path))
    }

    /// Whether git ignores `path` (`git check-ignore`), as `ChangeListManager.isIgnoredFile` reports.
    pub fn is_ignored(&self, path: &Path) -> bool {
        self.git().args(["check-ignore", "-q", "--"]).arg(path).output().is_ok_and(|output| output.status.success())
    }

    /// Whether git tracks `path` (`git ls-files --error-unmatch`).
    pub fn is_tracked(&self, path: &Path) -> bool {
        self.git().args(["ls-files", "--error-unmatch", "--"]).arg(literal(path)).output().is_ok_and(|output| output.status.success())
    }

    /// [`git_in`] the root.
    fn git(&self) -> Command {
        git_in(&self.root)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = self.git();
        command.args(args);
        command
    }

    fn run(&self, command: &mut Command) -> Result<Output> {
        Self::checked(console::output(command).map_err(|error| Error(format!("cannot run git: {error}")))?)
    }

    /// What a command printed, or its messages if it failed.
    fn checked(output: Output) -> Result<Output> {
        if output.status.success() {
            Ok(output)
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let text = if stderr.trim().is_empty() { stdout } else { stderr };
            Err(Error(text.trim().to_owned()))
        }
    }

    /// Runs a command for the paths, or several if there are too many for one; none without any.
    fn run_for(&self, paths: &[PathBuf], command: impl Fn() -> Command) -> Result<Vec<Output>> {
        // Each is `literal`, which short names are shorter than.
        let chunks = chunks(paths, |path| path.as_os_str().len() + 12);
        chunks.into_iter().map(|paths| self.run(command().args(paths.iter().map(literal)))).collect()
    }

    /// The working tree's changes and unversioned files (`GitChangesCollector`, from
    /// `git status --porcelain -z --untracked-files=all`), and the ignored ones if asked for.
    pub fn status(&self, with_ignored: bool) -> Result<Status> {
        self.collect_changes(self.status_records(with_ignored)?)
    }

    fn collect_changes(&self, records: Vec<StatusRecord>) -> Result<Status> {
        let mut status = Status::default();
        let mut both_modified = Vec::new();
        for record in records {
            if record.index == '?' {
                status.unversioned.push(record.path);
                continue;
            }
            if record.is_ignored() {
                status.ignored.push(record.path);
                continue;
            }
            if record.index == 'M' && record.work_tree == 'M' {
                both_modified.push(record.path);
                continue;
            }
            if let Some(change) = change_of(&record)? {
                status.changes.push(change);
            }
        }
        // Both staged and unstaged: a change only if the work tree differs from HEAD, as a
        // staged change may have been reverted in the work tree.
        for output in self.run_for(&both_modified, || self.command(&["diff", "HEAD", "--name-only", "-z", "--"]))? {
            for path in String::from_utf8_lossy(&output.stdout).split('\0').filter(|path| !path.is_empty()) {
                status.changes.push(Change { path: PathBuf::from(path), status: FileStatus::Modified, old_path: None });
            }
        }
        Ok(status)
    }

    /// The staging area's records (`GitStagingAreaHolder` with the untracked files): every file
    /// whose index or work tree differs, untracked ones included, and the ignored ones if asked for (`GitIndexStatusUtil.getStatus`).
    pub fn status_records(&self, with_ignored: bool) -> Result<Vec<StatusRecord>> {
        let ignored = if with_ignored { "--ignored=matching" } else { "--ignored=no" };
        let output = self.run(self.git().args(["status", "--porcelain", "-z", "--untracked-files=all", ignored]))?;
        let records = parse_status(&String::from_utf8_lossy(&output.stdout))?;
        Ok(self.without_worktrees(records, &self.root, |record| &record.path))
    }

    /// Adds files to the index (`GitFileUtils.addPaths`): their work tree state, deletions
    /// included (`-A`), as staging does and included unversioned files are before a commit.
    pub fn add(&self, paths: &[PathBuf]) -> Result<()> {
        self.run_for(paths, || self.command(&["add", "--ignore-errors", "-A", "--"])).map(|_| ())
    }

    /// Takes files out of the index and leaves them on disk (`GitFileUtils.deleteFilesFromCache`), `recursive` with folders among
    /// them.
    pub fn remove_from_index(&self, paths: &[PathBuf], recursive: bool) -> Result<()> {
        let options: &[&str] = if recursive { &["-r", "--ignore-unmatch"] } else { &[] };
        self.run_for(paths, || self.command(&[&["rm", "--cached"], options, &["--"]].concat())).map(|_| ())
    }

    /// The repository's own list of what to ignore (`GitRepositoryFiles.getExcludeFile`).
    pub fn exclude_file(&self) -> Option<PathBuf> {
        let output = self.run(self.git().args(["rev-parse", "--git-path", "info/exclude"])).ok()?;
        Some(self.root.join(String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n'])))
    }

    /// The paths git ignores, relative to the root, an ignored folder once and not its contents
    /// (`git ls-files --others --ignored --exclude-standard --directory`).
    pub fn ignored_paths(&self) -> Result<Vec<PathBuf>> {
        let output = self.run(self.git().args(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"]))?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .split('\0')
            .filter(|line| !line.is_empty())
            .map(|line| PathBuf::from(line.trim_end_matches('/')))
            .collect())
    }

    /// The tracked files at or under `path`, relative to the root (`git ls-files`).
    pub fn tracked_files(&self, path: &Path) -> Result<Vec<PathBuf>> {
        let output = self.run(self.git().args(["ls-files", "-z", "--"]).arg(literal(path)))?;
        Ok(String::from_utf8_lossy(&output.stdout).split('\0').filter(|line| !line.is_empty()).map(PathBuf::from).collect())
    }

    /// The files at or under `path` that git tracks or doesn't ignore, relative to the root.
    pub fn project_files(&self, path: &Path) -> Result<Vec<PathBuf>> {
        let args = ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--"];
        let output = self.run(self.git().args(args).arg(literal(path)))?;
        // A repository in the project, such as another worktree, is told of as a folder.
        let files = String::from_utf8_lossy(&output.stdout);
        Ok(files.split('\0').filter(|file| !file.is_empty() && !file.ends_with('/')).map(PathBuf::from).collect())
    }

    /// Which of the files on disk at or under the paths git neither tracks nor ignores (`GitUntrackedFilesHelper`).
    pub fn untracked_files(&self, paths: &[PathBuf]) -> Result<HashSet<PathBuf>> {
        let outputs = self.run_for(paths, || self.command(&["ls-files", "--exclude-standard", "--others", "-z", "--"]))?;
        let listed: Vec<_> = outputs.iter().map(|output| String::from_utf8_lossy(&output.stdout)).collect();
        let files = listed.iter().flat_map(|listed| listed.split('\0')).filter(|line| !line.is_empty()).map(PathBuf::from).collect();
        Ok(self.without_worktrees(files, &self.root, |file: &PathBuf| file).into_iter().collect())
    }

    /// Adds files to the index as empty ones, which leaves their texts to be staged (`GitFileUtils.addPathsToIndex`).
    pub fn add_as_empty(&self, paths: &[PathBuf]) -> Result<()> {
        for path in paths {
            let relative = self.relative(path);
            let cacheinfo = format!("100644,{},{relative}", self.hash_object(&relative, b"")?);
            self.run(self.git().args(["update-index", "--add", "--cacheinfo", &cacheinfo]))?;
        }
        Ok(())
    }

    /// Records in the index that only the case of a file's path changed, on disk already (`GitVFSListener.executeForceMove`).
    pub fn record_case_change(&self, old: &Path, new: &Path) -> Result<()> {
        self.run(self.git().args(["mv", "-f", "--"]).arg(old).arg(new)).map(|_| ())
    }

    /// Stages new files that took the place of a removed folder, and new folders that took that of a removed file. `git stash`
    /// brings back what was removed, for which it deletes the new ones, and doesn't have them in the stash unless they are staged.
    fn stage_what_took_a_place(&self) -> Result<()> {
        // It fails without any commit, and so does stashing, which says why.
        let removed = self.run(self.git().args(["diff-index", "--diff-filter=D", "--name-only", "-z", "HEAD", "--"]));
        let Ok(removed) = removed else { return Ok(()) };
        let is_folder = |path: &Path| self.root.join(path).symlink_metadata().ok().map(|file| file.is_dir());
        let took_place = |path: &Path| match is_folder(path) {
            Some(true) => Some(path.to_owned()),
            // It saves a file at the same path.
            Some(false) => None,
            None => path.ancestors().skip(1).find(|folder| is_folder(folder) == Some(false)).map(Path::to_owned),
        };
        let removed = String::from_utf8_lossy(&removed.stdout);
        let new: BTreeSet<PathBuf> =
            removed.split('\0').filter(|path| !path.is_empty()).filter_map(|path| took_place(Path::new(path))).collect();
        self.run_for(&new.into_iter().collect::<Vec<_>>(), || self.command(&["add", "-f", "--"])).map(|_| ())
    }

    /// Stashes the changes (`GitStashSilentlyAction`: `git stash push`).
    pub fn stash(&self) -> Result<()> {
        self.stage_what_took_a_place()?;
        self.run(self.git().args(["stash", "push"])).map(|_| ())
    }

    /// Takes files out of the index back to their `HEAD` state (`GitFileUtils.resetPaths`), as
    /// unstaging does.
    pub fn reset(&self, paths: &[PathBuf]) -> Result<()> {
        self.run_for(paths, || self.command(&["reset", "--"])).map(|_| ())
    }

    /// Rolls changes back to `HEAD` (`GitRollbackEnvironment.rollbackChanges`): an added file leaves
    /// the index (`git rm --cached -f`), and is deleted too with `delete_added`; a moved file's old
    /// path comes back and its new one leaves the index and the disk; other files are checked out
    /// from `HEAD`, index and work tree.
    pub fn rollback(&self, changes: &[Change], delete_added: bool) -> Result<()> {
        let mut unindex = Vec::new();
        let mut unversion = Vec::new();
        let mut revert = Vec::new();
        let mut delete = Vec::new();
        for change in changes {
            match (change.status, &change.old_path) {
                (FileStatus::Added, None) => unversion.push(change.path.clone()),
                (_, Some(old)) => {
                    revert.push(old.clone());
                    unindex.push(change.path.clone());
                    delete.push(change.path.clone());
                }
                _ => revert.push(change.path.clone()),
            }
        }
        for paths in [&unindex, &unversion] {
            self.run_for(paths, || self.command(&["rm", "--cached", "-f", "--"]))?;
        }
        if delete_added {
            delete.extend(unversion);
        }
        for path in delete {
            let path = self.root.join(path);
            if path.exists() {
                std::fs::remove_file(&path).map_err(|error| Error(format!("cannot delete {}: {error}", path.display())))?;
            }
        }
        self.run_for(&revert, || self.command(&["checkout", "HEAD", "--"])).map(|_| ())
    }

    /// Drops the unstaged changes of `paths`, the work tree taking the index's state
    /// (`GitFileUtils.revertUnstagedPaths`: `git checkout -- paths`).
    pub fn revert_unstaged(&self, paths: &[PathBuf]) -> Result<()> {
        self.run_for(paths, || self.command(&["checkout", "--"])).map(|_| ())
    }

    /// Commits `content` with `message` (`GitCheckinEnvironment.commitRepository`), and nothing else that is staged. `amend`
    /// replaces the last commit; without content that one gets another message. One that finishes a merge takes what is staged, too:
    /// git makes no other.
    ///
    /// The commit is made from an index of its own, which starts as `HEAD`. Then the repository's index gets the same for these
    /// files, as IntelliJ's is left (`GitStagingAreaStateManager`), and keeps what else is staged. Files taken in part are written as
    /// blobs through their path's filters with their staged mode (`addPartialChangesToIndex`, `GitIndexUtil.write`).
    pub fn commit(&self, message: &str, content: &CommitContent, amend: bool) -> Result<()> {
        let CommitContent { files, removed, parts } = content;
        let mut infos = Vec::with_capacity(parts.len());
        for PartialFile { path, old_path, content } in parts {
            let staged = match (self.staged_file(path)?, old_path) {
                (None, Some(old)) => self.staged_file(old)?,
                (staged, _) => staged,
            };
            let mode = staged.map_or_else(|| "100644".to_owned(), |staged| staged.mode);
            let relative = self.relative(path);
            infos.push(format!("{mode},{},{relative}", self.hash_object(&relative, content)?));
        }
        // `add` refuses files that are neither on disk nor in the index, which a rename may have taken them out of.
        let (there, gone): (Vec<_>, Vec<_>) = files.iter().cloned().partition(|path| self.root.join(path).symlink_metadata().is_ok());
        // `stageAndCommit`: what the commit has a file at isn't removed.
        let added: HashSet<String> = there.iter().chain(parts.iter().map(|part| &part.path)).map(|path| self.relative(path)).collect();
        let old_paths = parts.iter().filter_map(|part| part.old_path.as_ref());
        let removed = removed.iter().chain(old_paths).chain(&gone).map(|path| self.relative(path));
        let removed: Vec<String> = removed.filter(|path| !added.contains(path)).collect();
        // Puts the files into an index: the repository's, or the one of the commit.
        let update = |index: Option<&Path>| {
            let git = |args: &[&str]| {
                let mut command = self.git();
                command.envs(index.map(|index| ("GIT_INDEX_FILE", index))).args(args);
                command
            };
            for removed in chunks(&removed, String::len) {
                self.run(git(&["update-index", "--force-remove", "--"]).args(removed))?;
            }
            for info in &infos {
                self.run(&mut git(&["update-index", "--add", "--cacheinfo", info]))?;
            }
            // `addPathsForce`: a file can be in version control and ignored.
            self.run_for(&there, || git(&["add", "--ignore-errors", "-A", "-f", "--"])).map(|_| ())
        };
        if self.state() == RepositoryState::Merging {
            update(None)?;
            return self.commit_staged(message, amend);
        }
        static INDEXES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = INDEXES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let index = self.git_dir.join(format!("jolt-commit-index-{}-{n}", std::process::id()));
        let result = (|| {
            let head = self.run(self.git().args(["rev-parse", "--verify", "-q", "HEAD"])).is_ok();
            let mut read = self.git();
            read.env("GIT_INDEX_FILE", &index).arg("read-tree");
            if head {
                // With the times of the files that git knows, or it would read all of them again.
                if copy_index(&self.git_dir.join("index"), &index).is_err() {
                    std::fs::remove_file(&index).ok();
                }
                read.args(["--reset", "HEAD"]);
            } else {
                read.arg("--empty");
            }
            self.run(&mut read)?;
            update(Some(&index))?;
            self.run_commit(message, amend, |command| {
                command.env("GIT_INDEX_FILE", &index).arg("--");
            })
        })();
        std::fs::remove_file(&index).ok();
        result?;
        update(None)
    }

    /// A path as git names it: from the root, with slashes.
    fn relative(&self, path: &Path) -> String {
        with_slashes(path.strip_prefix(&self.root).unwrap_or(path))
    }

    /// What the index holds of a file (`GitIndexUtil.listStaged`): none for one it doesn't have, or has in conflict.
    pub fn staged_file(&self, path: &Path) -> Result<Option<StagedFile>> {
        let output = self.run(self.git().args(["ls-files", "-s", "-z", "--"]).arg(literal(self.relative(path))))?;
        let listed = String::from_utf8_lossy(&output.stdout);
        let staged = listed.split('\0').find_map(|line| {
            let mut parts = line.split('\t').next()?.split(' ');
            let (mode, blob, stage) = (parts.next()?, parts.next()?, parts.next()?);
            (stage == "0").then(|| StagedFile { mode: mode.to_owned(), blob: blob.to_owned() })
        });
        Ok(staged)
    }

    /// Puts a file's text into the index and leaves the file on disk alone (`GitIndexUtil.write`). `staged` is what the index
    /// holds of it; what it holds then is returned.
    pub fn write_staged(&self, path: &Path, staged: &StagedFile, content: &[u8]) -> Result<StagedFile> {
        let relative = self.relative(path);
        let blob = self.hash_object(&relative, content)?;
        let cacheinfo = format!("{},{blob},{relative}", staged.mode);
        self.run(self.git().args(["update-index", "--cacheinfo", &cacheinfo]))?;
        Ok(StagedFile { mode: staged.mode.clone(), blob })
    }

    /// The hash that a text has in the index as the file at `path`.
    pub fn staged_hash(&self, path: &Path, content: &[u8]) -> Result<String> {
        self.hash(&["--path", &self.relative(path)], content)
    }

    /// Stores a text as the file at `relative` would be, through its filters, and returns its hash (`GitIndexUtil.hashObject`).
    fn hash_object(&self, relative: &str, content: &[u8]) -> Result<String> {
        self.hash(&["-w", "--path", relative], content)
    }

    /// The hash that content has as a blob (`BlobIndexUtil.getSha1`), which isn't stored.
    pub fn blob_hash(&self, content: &[u8]) -> Result<String> {
        self.hash(&[], content)
    }

    fn hash(&self, options: &[&str], content: &[u8]) -> Result<String> {
        let output = Self::checked(run_with_input(self.git().args(["hash-object", "--stdin"]).args(options), content)?)?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// Commits what the index holds (`GitRepositoryCommitter.commitStaged`), as the staging area
    /// does.
    pub fn commit_staged(&self, message: &str, amend: bool) -> Result<()> {
        self.run_commit(message, amend, |command| {
            command.arg("--");
        })
    }

    /// `git commit -F file`, the message written to a file (`runWithMessageFile`), with the
    /// options and the paths `finish` adds.
    fn run_commit(&self, message: &str, amend: bool, finish: impl FnOnce(&mut Command)) -> Result<()> {
        // A file of its own per commit: commits can run at once (the Commit view's and a change
        // marker's).
        static COMMITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COMMITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = std::env::temp_dir().join(format!("jolt-commit-message-{}-{n}.txt", std::process::id()));
        std::fs::write(&file, message).map_err(|error| Error(format!("cannot write the commit message: {error}")))?;
        let mut command = self.git();
        command.args(["commit", "-F"]).arg(&file);
        if amend {
            command.arg("--amend");
        }
        // `GitCommitOptions.isCleanupCommitMessage`: a template's comments don't go into the commit.
        if self.commit_template().is_some() {
            command.arg("--cleanup=strip");
        }
        finish(&mut command);
        let result = self.run(&mut command).map(|_| ());
        std::fs::remove_file(&file).ok();
        result
    }

    /// `GitOutgoingCommitsProvider.getOutgoingCommits`: the commits pushing `source` sends,
    /// those not in `target` yet, or for a new branch those on none of the remote's branches.
    pub fn outgoing_commits(&self, source: &str, target: &str, remote: &str, new_branch: bool) -> Result<Vec<Commit>> {
        let mut log = self.log_command();
        match new_branch {
            true => log.args([source, "--not", &format!("--remotes={remote}"), "--max-count=1000"]),
            false => log.arg(format!("{target}..{source}")),
        };
        // A branch that is gone is an error here, not a log without commits.
        Ok(Commit::parse_all(&String::from_utf8_lossy(&self.run(&mut log)?.stdout)))
    }

    /// The commit that `HEAD` is at.
    pub fn head_commit(&self) -> Result<Option<Commit>> {
        Ok(self.log_with(&["--max-count=1", "HEAD"])?.pop())
    }

    /// The commits that `to` reaches and `from` doesn't.
    pub fn commits_between(&self, from: &str, to: &str) -> Result<Vec<Commit>> {
        self.log_with(&[&format!("{from}..{to}")])
    }

    /// The commit that `revision` stands for (`GitLogUtil.collectMetadataForCommit`).
    pub fn commit_with(&self, revision: &str) -> Result<Option<Commit>> {
        Ok(self.log_with(&["--no-walk", revision, "--"])?.into_iter().next())
    }

    /// `git log` with these arguments, read into commits.
    fn log_with(&self, arguments: &[&str]) -> Result<Vec<Commit>> {
        Ok(Commit::parse_all(&self.log_records(arguments)?))
    }

    /// `git log` printing a record for each commit.
    fn log_command(&self) -> Command {
        self.command(&["log", "-z", "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%s%x1f%B"])
    }

    /// What `git log` with these arguments prints, a record for each commit and what is told beside it.
    fn log_records(&self, arguments: &[&str]) -> Result<String> {
        match self.run(self.log_command().args(arguments)) {
            Ok(output) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            // A repository without commits has no log.
            Err(error) if error.0.contains("does not have any commits") || error.0.contains("unknown revision") => Ok(String::new()),
            Err(error) => Err(error),
        }
    }

    /// What the log's details show of a commit besides its row: the committer, when they
    /// committed, and the whole message.
    pub fn commit_details(&self, hash: &str) -> Result<CommitDetails> {
        let output = self.run(self.git().args(["show", "-s", "--format=%cn%x1f%ce%x1f%ct%x1f%B", hash]))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut fields = text.splitn(4, '\x1f');
        let mut next = || fields.next().unwrap_or_default().to_owned();
        let (committer, committer_email, time, message) = (next(), next(), next(), next());
        Ok(CommitDetails {
            committer,
            committer_email,
            commit_time: time.trim().parse().unwrap_or(0),
            message: message.trim_end().to_owned(),
        })
    }

    /// `GitImpl.fetch` of `remote` with `GitFetchSpec.asParams`: no submodules, the tags as the
    /// settings choose, progress, and branches deleted on the remote pruned.
    pub fn fetch(&self, remote: &str, tags: FetchTagsMode) -> FetchResult {
        let cancelled = || FetchResult { remote: remote.to_owned(), error: None, pruned: Vec::new() };
        self.fetch_with(remote, tags, &Progress::default()).unwrap_or_else(cancelled)
    }

    /// The same, telling its progress; none once cancelled.
    pub fn fetch_with(&self, remote: &str, tags: FetchTagsMode, progress: &Progress) -> Option<FetchResult> {
        let mut command = self.git();
        command.args(["fetch", remote, "--recurse-submodules=no"]);
        if let Some(param) = tags.param() {
            command.arg(param);
        }
        command.args(["--progress", "--prune"]);
        let (error, stdout) = match progress.output(&mut command).transpose()? {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                // `errorOutputAsJoinedString`: the error lines, without the progress git reports.
                let error = (!output.status.success()).then(|| {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    let lines: Vec<&str> = stderr.lines().map(str::trim_end).filter(|line| !is_progress_line(line)).collect();
                    lines.join("\n")
                });
                (error, stdout)
            }
            Err(error) => (Some(format!("cannot run git: {error}")), String::new()),
        };
        // `GitFetchSupportImpl.getPrunedRef` reads the command's output (not its error stream).
        let pruned = stdout.lines().filter_map(pruned_ref).map(str::to_owned).collect();
        Some(FetchResult { remote: remote.to_owned(), error, pruned })
    }

    /// `git <command> --abort`: ends the merge, cherry-pick, revert or rebase in progress
    /// (`GitAbortOperationAction.doAbort`, `Git.rebaseAbort`).
    pub fn abort(&self, command: &str) -> Result<()> {
        self.run(self.git().args([command, "--abort"]))?;
        Ok(())
    }

    /// `GitMerger.mergeCommit`: commits the merge in progress with the message git prepared
    /// (`MERGE_MSG`), or one naming the branch when there is none.
    pub fn merge_commit(&self) -> Result<()> {
        let message_file = self.git_dir.join("MERGE_MSG");
        let mut command = self.git();
        command.arg("commit");
        if message_file.exists() {
            command.arg("-F").arg(&message_file);
        } else {
            let branch = self.current_branch().unwrap_or_default();
            command.args(["-m", &format!("Merge branch '{branch}' of {} with conflicts.", self.root.display())]);
        }
        command.arg("--");
        self.run(&mut command)?;
        Ok(())
    }

    /// `GitImpl.branchCreate`: `git branch [--force] <name> <start>`.
    pub fn create_branch(&self, name: &str, start_point: &str, force: bool) -> Result<()> {
        let mut command = self.git();
        command.arg("branch");
        if force {
            command.arg("--force");
        }
        command.args([name, start_point]);
        self.run(&mut command)?;
        Ok(())
    }

    /// Whether the local branch has commits the start point lacks
    /// (`checkCommitsBetweenRefAndBranchName`: `git log <start>..<branch>`).
    pub fn has_commits_beyond(&self, start_point: &str, branch: &str) -> bool {
        // A failed check counts as commits, to ask rather than lose them (`hasCommits`).
        self.run(self.git().args(["rev-list", "--max-count=1", &format!("{start_point}..{branch}"), "--"]))
            .map_or(true, |output| !output.stdout.is_empty())
    }

    /// `git rebase <upstream> <branch>`: checks the branch out and rebases it.
    pub fn rebase(&self, upstream: &str, branch: &str) -> Result<()> {
        self.run(self.git().args(["rebase", upstream, branch]))?;
        Ok(())
    }

    /// `createStashHandler`: `git stash push`, keeping the index and including untracked files
    /// as asked, with the message when there is one.
    pub fn stash_push(&self, keep_index: bool, include_untracked: bool, message: &str) -> Result<()> {
        self.stage_what_took_a_place()?;
        let mut command = self.git();
        command.args(["stash", "push"]);
        if keep_index {
            command.arg("--keep-index");
        }
        if include_untracked {
            command.arg("--include-untracked");
        }
        let message = message.trim();
        if !message.is_empty() {
            command.args(["--message", message]);
        }
        self.run(&mut command)?;
        Ok(())
    }

    /// `GitStashChangesSaver.save`: `git stash push -m`, and whether it saved anything (git says
    /// "No local changes to save" when not).
    pub fn stash_save(&self, message: &str) -> Result<bool> {
        self.stage_what_took_a_place()?;
        let output = self.run(self.git().args(["stash", "push", "-m", message]))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr);
        Ok(!text.contains("No local changes to save"))
    }

    /// `GitStashUtils.unstash`: `git stash pop` of the latest stash, what stopped it read from its
    /// output.
    pub fn stash_pop(&self) -> std::result::Result<(), StashPopFailure> {
        self.unstash(None, true, false)
    }

    /// `GitUnstashDialog.doOKAction`'s command: `git stash pop` or `apply`, with `--index` to
    /// reinstate the index, of `stash` or the latest; what stopped it read from its output.
    pub fn unstash(&self, stash: Option<&str>, pop: bool, reinstate_index: bool) -> std::result::Result<(), StashPopFailure> {
        let mut command = self.git();
        command.args(["stash", if pop { "pop" } else { "apply" }]);
        if reinstate_index {
            command.arg("--index");
        }
        command.args(stash);
        let output = console::output(&mut command).map_err(|error| StashPopFailure::Error(format!("cannot run git: {error}")))?;
        // It lists the changed files, whose names can have any of these words.
        if output.status.success() {
            return Ok(());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = format!("{stdout}{stderr}");
        if mentions(&text, &["conflicts in index"]) {
            return Err(StashPopFailure::IndexConflict(stderr.trim().to_owned()));
        }
        if text.contains("The following untracked working tree files would be overwritten by") {
            return Err(StashPopFailure::UntrackedOverwritten);
        }
        if text.contains("Your local changes to the following files would be overwritten by") {
            return Err(StashPopFailure::LocalChangesOverwritten);
        }
        if mentions(&text, &["conflict"]) {
            return Err(StashPopFailure::Conflicts);
        }
        Err(StashPopFailure::Error(stderr.trim().to_owned()))
    }

    /// `GitStashUtils.loadStashStack`: the stashes, newest first.
    pub fn stash_list(&self) -> Result<Vec<StashInfo>> {
        let output = self.run(self.git().args(["stash", "list", "--pretty=format:%H:%P:%at:%gd:%s"]))?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                // The subject is usually "WIP on <branch>: <message>".
                let parts: Vec<&str> = line.splitn(6, ':').collect();
                if parts.len() < 5 {
                    return None;
                }
                let branch = (parts.len() == 6).then(|| parts[4].trim().to_owned());
                Some(StashInfo {
                    hash: parts[0].to_owned(),
                    stash: parts[3].to_owned(),
                    branch,
                    message: parts[parts.len() - 1].trim().to_owned(),
                    author_time: parts[2].parse().unwrap_or(0),
                })
            })
            .collect())
    }

    /// `GitStashUtils.dropStashWithConfirmation`'s command: `git stash drop <stash>`.
    pub fn stash_drop(&self, stash: &str) -> Result<()> {
        self.run(self.git().args(["stash", "drop", stash]))?;
        Ok(())
    }

    /// `GitStashUtils.clearStashesWithConfirmation`'s command: `git stash clear`.
    pub fn stash_clear(&self) -> Result<()> {
        self.run(self.git().args(["stash", "clear"]))?;
        Ok(())
    }

    /// `GitUnstashDialog`'s branch: `git stash branch <branch> <stash>`.
    pub fn stash_branch(&self, branch: &str, stash: &str) -> Result<()> {
        self.run(self.git().args(["stash", "branch", branch, stash]))?;
        Ok(())
    }

    /// `GitTagDialog.runAction`'s command: `git tag`, annotated with the message where it has one
    /// (read from standard input, where IntelliJ writes a file), forced if asked, on `object` or
    /// HEAD.
    pub fn create_tag(&self, name: &str, force: bool, message: &str, object: &str) -> Result<()> {
        let annotated = !message.trim().is_empty();
        let mut command = self.git();
        command.arg("tag");
        if annotated {
            command.arg("-a");
        }
        if force {
            command.arg("-f");
        }
        if annotated {
            command.args(["-F", "-"]);
        }
        command.arg(name);
        if !object.trim().is_empty() {
            command.arg(object.trim());
        }
        Self::checked(run_with_input(&mut command, message)?).map(|_| ())
    }

    /// Whether tracked files have changes, staged or not (`git status --porcelain
    /// --untracked-files=no`).
    pub fn has_tracked_changes(&self) -> bool {
        self.run(self.git().args(["status", "--porcelain", "--untracked-files=no"])).is_ok_and(|output| !output.stdout.is_empty())
    }

    /// `GitMergeUpdater.isSaveNeeded`: whether anything is staged, or a file the merge of `range`
    /// (`HEAD..origin/main`) changes has local changes; a failed check counts as yes.
    pub fn merge_needs_save(&self, range: &str) -> bool {
        let names = |args: &[&str]| -> Option<std::collections::HashSet<String>> {
            let output = self.run(self.git().args(args)).ok()?;
            Some(
                String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect(),
            )
        };
        let Some(staged) = names(&["diff", "--name-only", "--no-renames", "--cached"]) else { return true };
        if !staged.is_empty() {
            return true;
        }
        let (Some(updated), Some(changed)) =
            (names(&["diff", "--name-only", "--pretty=format:", range]), names(&["diff", "--name-only", "HEAD"]))
        else {
            return true;
        };
        updated.iter().any(|path| changed.contains(path))
    }

    /// `MergeChangeCollector.collect`: the files an update changed since `start`, from
    /// `git diff --name-status` to `HEAD`, and those with conflicts.
    pub fn updated_files(&self, start: &str) -> usize {
        let mut files: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let Ok(output) =
            self.run(self.git().args(["diff", "--name-status", "--diff-filter=ADMRUX", "--no-renames", &format!("{start}..HEAD"), "--"]))
        {
            files.extend(
                String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.split_once('\t')).map(|(_, path)| path.to_owned()),
            );
        }
        if let Ok(output) = self.run(self.git().args(["ls-files", "--unmerged"])) {
            files.extend(
                String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| line.split_once('\t')).map(|(_, path)| path.to_owned()),
            );
        }
        files.len()
    }

    /// `GitBrancher.checkoutNewBranchStartingFrom` overwriting the branch: `git checkout -B`.
    pub fn reset_branch_to(&self, branch: &str, start_point: &str) -> Result<()> {
        self.run(self.git().args(["checkout", "-B", branch, start_point]))?;
        Ok(())
    }

    /// `GitPull.getHandlerProvider`: `git pull --no-stat <options> -v --progress <remote> <branch>`,
    /// stopped at conflicts as `GitSimpleEventDetector.MERGE_CONFLICT` reads them.
    pub fn pull(&self, remote: &str, branch: &str, options: &[&str]) -> std::result::Result<(), UpdateFailure> {
        let mut command = self.git();
        command.args(["pull", "--no-stat"]).args(options).args(["-v", "--progress", remote, branch]);
        update_outcome(console::output(&mut command), &["Automatic merge failed; fix conflicts and then commit the result"])
    }

    /// `GitMergeDialog.loadUnmergedBranchesForRoot`: the branches, local and remote, not merged
    /// into the current one (`git branch --all --no-merged`), by their names as the log shows them.
    pub fn unmerged_branches(&self) -> Result<std::collections::HashSet<String>> {
        let output = self.run(self.git().args(["branch", "--format=%(refname)", "--no-color", "--all", "--no-merged"]))?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim().strip_prefix("refs/heads/").or_else(|| line.trim().strip_prefix("refs/remotes/")))
            .filter(|name| !name.ends_with("/HEAD"))
            .map(str::to_owned)
            .collect())
    }

    /// `GitMerge.getHandlerProvider`: `git merge <options> <branch>`, stopped at conflicts as
    /// `GitSimpleEventDetector.MERGE_CONFLICT` reads them.
    pub fn merge_branch(&self, branch: &str, options: &[String]) -> std::result::Result<(), UpdateFailure> {
        let mut command = self.git();
        command.arg("merge").args(options).arg(branch);
        let conflicts = ["Automatic merge failed; fix conflicts and then commit the result"];
        checkout::or_unmerged(update_outcome(console::output(&mut command), &conflicts))
    }

    /// `CherryPickProcess` through `GitImpl.cherryPick`: `git cherry-pick`, with `-x` for the
    /// "cherry picked from" line the settings ask for. It stops at conflicts
    /// (`GitSimpleEventDetector.Event.CHERRY_PICK_CONFLICT`).
    pub fn cherry_pick(&self, hash: &str, add_suffix: bool) -> std::result::Result<(), UpdateFailure> {
        let mut command = self.git();
        command.arg("cherry-pick");
        if add_suffix {
            command.arg("-x");
        }
        command.arg(hash);
        update_outcome(console::output(&mut command), &["after resolving the conflicts", "CONFLICT ("])
    }

    /// Whether a commit is published (`GitCherryPicker.shouldAddSuffix`'s check): a remote branch
    /// contains it.
    pub fn is_published(&self, hash: &str) -> bool {
        !self.remote_branches_with(hash).is_empty()
    }

    /// The remote branches that have a commit (`GitBranchUtil.getBranches`), as "origin/main".
    pub fn remote_branches_with(&self, hash: &str) -> Vec<String> {
        let output = self.run(self.git().args(["for-each-ref", "--format=%(refname:lstrip=2)", "--contains", hash, "refs/remotes"]));
        output.map(|output| String::from_utf8_lossy(&output.stdout).lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    /// `GitRevertOperation` through `GitImpl.revert`: `git revert --no-edit`, committing the
    /// reverse change with git's message. It stops at conflicts.
    pub fn revert_commit(&self, hash: &str) -> std::result::Result<(), UpdateFailure> {
        let mut command = self.git();
        command.args(["revert", "--no-edit", hash]);
        update_outcome(console::output(&mut command), &["after resolving the conflicts", "CONFLICT ("])
    }

    /// `collectRecentCheckoutBranches`: the branches the last 50 checkouts in the reflog moved to,
    /// newest first, each once, that still exist (`branch` tells which do).
    pub fn recent_checkouts(&self, exists: impl Fn(&str) -> bool) -> Vec<String> {
        let Ok(output) = self.run(self.git().args(["reflog", "--max-count", "50", "--grep-reflog", "checkout:", "--"])) else {
            return Vec::new();
        };
        let mut branches: Vec<String> = Vec::new();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some(index) = line.rfind(" to ").filter(|index| *index > 0) else { continue };
            let name = &line[index + 4..];
            if exists(name) && !branches.iter().any(|known| known == name) {
                branches.push(name.to_owned());
            }
        }
        branches
    }

    /// The commits each local branch and its upstream don't share (`GitInOutStateHolder`'s
    /// counters), by branch: incoming (on the upstream only) and outgoing (on the branch only), as
    /// git tracks them against the remote branches it last fetched.
    pub fn in_out_counts(&self) -> std::collections::HashMap<String, (usize, usize)> {
        let Ok(output) =
            self.run(self.git().args(["for-each-ref", "--format=%(refname:short)%1f%(upstream:track,nobracket)", "refs/heads"]))
        else {
            return Default::default();
        };
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let (name, track) = line.split_once('\u{1f}')?;
                let count = |label: &str| {
                    track.split(", ").find_map(|part| part.strip_prefix(label)).and_then(|count| count.trim().parse().ok()).unwrap_or(0)
                };
                let (incoming, outgoing) = (count("behind "), count("ahead "));
                (incoming + outgoing > 0).then(|| (name.to_owned(), (incoming, outgoing)))
            })
            .collect()
    }

    /// `GitImpl.renameBranch`: `git branch -m <old> <new>`.
    pub fn rename_branch(&self, old: &str, new: &str) -> Result<()> {
        self.run(self.git().args(["branch", "-m", old, new]))?;
        Ok(())
    }

    /// `GitFetchSupport.fetch` with a refspec (`GitFetchSpec`): `git fetch <remote> <refspec>`, as
    /// `updateBranches` fast-forwards a branch that isn't checked out (`<remote branch>:<branch>`).
    pub fn fetch_refspec(&self, remote: &str, refspec: &str) -> Result<()> {
        self.run(self.git().args(["fetch", remote, "--recurse-submodules=no", refspec]))?;
        Ok(())
    }

    /// `GitDeleteRemoteBranchOperation.pushDeletion`: `git push <remote> :<branch>`.
    pub fn delete_remote_branch(&self, remote: &str, branch: &str) -> Result<()> {
        self.run(self.git().args(["push", remote, &format!(":{branch}")]))?;
        Ok(())
    }

    /// `GitImpl.unsetUpstream`: `git branch --unset-upstream <branch>`.
    pub fn unset_upstream(&self, branch: &str) -> Result<()> {
        self.run(self.git().args(["branch", "--unset-upstream", branch]))?;
        Ok(())
    }

    /// `GitImpl.branchDelete`: `git branch -d` (or `-D` when forced); whether git refused because
    /// the branch is not fully merged (`GitSimpleEventDetector.BRANCH_NOT_FULLY_MERGED`).
    pub fn delete_branch(&self, name: &str, force: bool) -> std::result::Result<(), DeleteFailure> {
        let output = console::output(self.git().args(["branch", if force { "-D" } else { "-d" }, name]))
            .map_err(|error| DeleteFailure::Error(format!("cannot run git: {error}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if mentions(&stderr, &["is not fully merged"]) {
            return Err(DeleteFailure::NotFullyMerged);
        }
        Err(DeleteFailure::Error(stderr.lines().filter(|line| !is_progress_line(line)).collect::<Vec<_>>().join("\n")))
    }

    /// `git merge-base`, the commit two revisions share.
    pub fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        let output = self.run(self.git().args(["merge-base", a, b])).ok()?;
        Some(String::from_utf8_lossy(&output.stdout).trim().to_owned()).filter(|hash| !hash.is_empty())
    }

    /// `GitMergeUpdater.doUpdate`: `git merge <upstream> --no-stat -v`.
    pub fn merge_update(&self, upstream: &str) -> std::result::Result<(), UpdateFailure> {
        let output = console::output(self.git().args(["merge", upstream, "--no-stat", "-v"]));
        update_outcome(output, &["Automatic merge failed; fix conflicts and then commit the result"])
    }

    /// `GitMergeUpdater`'s fast-forward attempt before a rebase: `git merge <upstream> --ff-only`.
    pub fn merge_fast_forward(&self, upstream: &str) -> bool {
        self.run(self.git().args(["merge", upstream, "--ff-only"])).is_ok()
    }

    /// `GitRebaser.rebase`: `git rebase <upstream>`, with the comment character no message uses.
    pub fn rebase_update(&self, upstream: &str) -> std::result::Result<(), UpdateFailure> {
        self.run_rebase(&[upstream.to_owned()], true)
    }

    /// `GitImpl.rebase`: `git rebase` with the arguments (`GitRebaseParams.asCommandLineArguments`),
    /// its comment char one no message starts with, and no editor to wait for.
    pub fn rebase_with(&self, args: &[String]) -> std::result::Result<(), UpdateFailure> {
        self.run_rebase(args, false)
    }

    /// `shows_output` is whether the Console has what it prints, too.
    fn run_rebase(&self, args: &[String], shows_output: bool) -> std::result::Result<(), UpdateFailure> {
        let run = console::Run { shows_output, ..console::Run::default() };
        let result = rebase_outcome(console::run(&mut self.rebase_command(args), run));
        self.forget_finished_plan();
        result
    }

    /// `GitImpl.rebaseContinue`: `git rebase --continue`.
    pub fn rebase_continue(&self) -> std::result::Result<(), UpdateFailure> {
        self.rebase_with(&["--continue".to_owned()])
    }

    /// `GitImpl.rebaseSkip`: `git rebase --skip`.
    pub fn rebase_skip(&self) -> std::result::Result<(), UpdateFailure> {
        self.rebase_with(&["--skip".to_owned()])
    }

    /// `GitRevisionNumber.resolve`: whether the revision names a commit.
    pub fn resolves(&self, revision: &str) -> bool {
        self.run(self.git().args(["rev-parse", "--verify", "-q", &format!("{revision}^{{commit}}")])).is_ok()
    }

    /// `GitRebaseOverMergeProblem.hasProblem`: whether `current` has merge commits over `base`
    /// whose combined diff isn't empty, which a rebase would make the user resolve again.
    pub fn has_merges_with_conflicts(&self, base: &str, current: &str) -> bool {
        let Ok(output) =
            self.run(self.git().args(["log", "--merges", "-c", "--name-status", "--format=%H", &format!("{base}..{current}"), "--"]))
        else {
            return false;
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines = text.lines().filter(|line| !line.trim().is_empty());
        // Each commit's hash, then its combined diff's files.
        lines.any(|line| line.contains('\t'))
    }

    /// `GitImpl.push` with `--porcelain` (`GitPushOperation.doPush`): the refs' results git reports,
    /// or, when it reports none, its error output. None once cancelled.
    pub fn push(&self, options: &PushOptions, progress: &Progress) -> Option<PushOutput> {
        let mut command = self.git();
        command.args(["push", "--progress", "--porcelain", &options.remote, &options.spec]);
        if options.set_upstream {
            command.arg("--set-upstream");
        }
        match &options.force {
            Force::None => {}
            Force::Force => {
                command.arg("--force");
            }
            Force::WithLease { branch, hash } => {
                command.arg(format!("--force-with-lease={branch}:{hash}"));
            }
        }
        if let Some(tag_mode) = &options.tag_mode {
            command.arg(tag_mode);
        }
        if options.skip_hooks {
            command.arg("--no-verify");
        }
        Some(match progress.output(&mut command).transpose()? {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let results = parse_push_output(stdout.lines());
                let error = results.is_empty().then(|| {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    stderr.lines().map(str::trim_end).filter(|line| !is_progress_line(line)).collect::<Vec<_>>().join("\n")
                });
                PushOutput { results, error }
            }
            Err(error) => PushOutput { results: Vec::new(), error: Some(format!("cannot run git: {error}")) },
        })
    }

    /// The number of commits in a range (`GitHistoryUtils.history(range).size`).
    pub fn count_commits(&self, range: &str) -> Option<usize> {
        let output = self.run(self.git().args(["rev-list", "--count", range, "--"])).ok()?;
        String::from_utf8_lossy(&output.stdout).trim().parse().ok()
    }

    /// Whether any file has unresolved conflicts (`GitResolveConflictsAction.isEnabled`).
    pub fn has_conflicts(&self) -> bool {
        self.status_of(Path::new(".")).is_ok_and(|records| records.iter().any(|record| record.is_conflicted()))
    }

    /// The configured remotes' names (`GitRepository.getRemotes`), as the configuration has them in order.
    pub fn remotes(&self) -> Result<Vec<String>> {
        let output = self.run(self.git().arg("remote"))?;
        let mut names: Vec<String> =
            String::from_utf8_lossy(&output.stdout).lines().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect();
        if names.len() > 1 {
            // Git sorts them by name.
            let output = self.git().args(["config", "--name-only", "--get-regexp", r"^remote\..*\.url$"]).output();
            let keys = output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
            let remote = |key: &str| key.strip_prefix("remote.").and_then(|key| key.strip_suffix(".url")).map(str::to_owned);
            let order: Vec<String> = keys.lines().filter_map(remote).collect();
            names.sort_by_key(|name| order.iter().position(|remote| remote == name).unwrap_or(usize::MAX));
        }
        Ok(names)
    }

    /// The remotes with their URLs (`GitRepository.getRemotes`, read from the configuration's
    /// `remote.<name>.url` entries), as git lists them.
    pub fn remotes_with_urls(&self) -> Result<Vec<(String, Vec<String>)>> {
        let names = self.remotes()?;
        let output = self.git().args(["config", "--get-regexp", r"^remote\..*\.url$"]).output();
        let text = output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_default();
        let mut urls: Vec<(String, String)> = Vec::new();
        for line in text.lines() {
            let Some((key, url)) = line.split_once(' ') else { continue };
            if let Some(name) = key.strip_prefix("remote.").and_then(|key| key.strip_suffix(".url")) {
                urls.push((name.to_owned(), url.to_owned()));
            }
        }
        Ok(names
            .into_iter()
            .map(|name| {
                let found = urls.iter().filter(|(remote, _)| remote.eq_ignore_ascii_case(&name)).map(|(_, url)| url.clone()).collect();
                (name, found)
            })
            .collect())
    }

    /// `GitImpl.addRemote`: `git remote add <name> <url>`.
    pub fn add_remote(&self, name: &str, url: &str) -> Result<()> {
        self.run(self.git().args(["remote", "add", name, url]))?;
        Ok(())
    }

    /// `GitImpl.removeRemote`: `git remote remove <name>`.
    pub fn remove_remote(&self, name: &str) -> Result<()> {
        self.run(self.git().args(["remote", "remove", name]))?;
        Ok(())
    }

    /// `GitImpl.renameRemote`: `git remote rename <old> <new>`.
    pub fn rename_remote(&self, old: &str, new: &str) -> Result<()> {
        self.run(self.git().args(["remote", "rename", old, new]))?;
        Ok(())
    }

    /// `GitImpl.setRemoteUrl`: `git remote set-url <name> <url>`.
    pub fn set_remote_url(&self, name: &str, url: &str) -> Result<()> {
        self.run(self.git().args(["remote", "set-url", name, url]))?;
        Ok(())
    }

    /// `GitImpl.lsRemote` of a URL: `git ls-remote <url>`, whose failure says the URL can't be
    /// reached.
    pub fn ls_remote(&self, url: &str) -> Result<()> {
        self.run(self.git().args(["ls-remote", url]))?;
        Ok(())
    }

    /// The branches and tags, with the commits they point to (a tag's own commit, not the tag
    /// object).
    pub fn refs(&self) -> Result<Vec<Ref>> {
        let output = self.run(self.git().args([
            "for-each-ref",
            "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(upstream:remotename)%1f%(upstream:short)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ]))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let refs = text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\x1f');
                let (name, object, peeled) = (fields.next()?, fields.next()?, fields.next().unwrap_or(""));
                let (remote, upstream) = (fields.next().unwrap_or(""), fields.next().unwrap_or(""));
                let target = if peeled.is_empty() { object } else { peeled }.to_owned();
                let (kind, short) = if let Some(short) = name.strip_prefix("refs/heads/") {
                    (RefKind::LocalBranch, short)
                } else if let Some(short) = name.strip_prefix("refs/remotes/") {
                    // `GitRepositoryReader.createBranchesFromData` leaves out only this one, not other remotes' heads.
                    if short == "origin/HEAD" {
                        return None;
                    }
                    (RefKind::RemoteBranch, short)
                } else {
                    (RefKind::Tag, name.strip_prefix("refs/tags/")?)
                };
                let upstream = (kind == RefKind::LocalBranch && !remote.is_empty() && !upstream.is_empty())
                    .then(|| (remote.to_owned(), upstream.to_owned()));
                Some(Ref { name: short.to_owned(), kind, target, upstream })
            })
            .collect();
        Ok(refs)
    }

    /// The files a commit changed against its first parent (`GitCommittedChangeList`), from
    /// `git show --name-status`.
    pub fn commit_changes(&self, hash: &str) -> Result<Vec<Change>> {
        self.name_status(&["show", "--format=", "--name-status", "-z", "-M", "--first-parent", "-m", hash])
    }

    /// The files a commit changed as against each of its parents (`VcsFullCommitDetails.getChanges(int)`). A commit without
    /// parents has added them.
    pub fn changes_to_parents(&self, hash: &str, parents: &[String]) -> Result<Vec<Vec<Change>>> {
        if parents.len() < 2 {
            return Ok(vec![self.commit_changes(hash)?]);
        }
        parents.iter().map(|parent| self.name_status(&["diff", "--name-status", "-z", "-M", parent, hash])).collect()
    }

    /// The files that differ between two commits, or between a commit and the work tree (`GitChangeUtils.getDiff`,
    /// `getDiffWithWorkingDir`): those at or under `paths`, or all if there are none.
    pub fn differences(&self, from: &str, to: Option<&str>, paths: &[String]) -> Result<Vec<Change>> {
        let revisions = to.map_or_else(|| from.to_owned(), |to| format!("{from}..{to}"));
        let mut command = self.git();
        command.args(["diff", "--name-status", "--diff-filter=ADCMRUXT", "-z", "-M", &revisions, "--"]).args(paths.iter().map(literal));
        self.read_name_status(&mut command)
    }

    /// The commits' subjects, in their order.
    pub fn subjects(&self, commits: &[String]) -> Result<Vec<String>> {
        let output = self.run(self.git().args(["show", "-s", "-z", "--format=%H %s"]).args(commits))?;
        let text = String::from_utf8_lossy(&output.stdout);
        let subjects: HashMap<&str, &str> = text.split('\0').filter_map(|commit| commit.split_once(' ')).collect();
        Ok(commits.iter().map(|commit| subjects.get(commit.as_str()).copied().unwrap_or_default().to_owned()).collect())
    }

    fn name_status(&self, args: &[&str]) -> Result<Vec<Change>> {
        self.read_name_status(self.git().args(args))
    }

    fn read_name_status(&self, command: &mut Command) -> Result<Vec<Change>> {
        let output = self.run(command)?;
        let text = String::from_utf8_lossy(&output.stdout);
        let mut parts = text.split('\0').filter(|part| !part.is_empty());
        let mut changes = Vec::new();
        while let Some(code) = parts.next() {
            let code = code.trim_start_matches('\n');
            let status = match code.chars().next() {
                Some('A') => FileStatus::Added,
                Some('D') => FileStatus::Deleted,
                Some('U') => FileStatus::Conflict,
                Some(_) => FileStatus::Modified,
                None => continue,
            };
            let renamed = code.starts_with('R') || code.starts_with('C');
            let first = parts.next().unwrap_or_default();
            let (path, old_path) =
                if renamed { (parts.next().unwrap_or_default().to_owned(), Some(PathBuf::from(first))) } else { (first.to_owned(), None) };
            changes.push(Change { path: PathBuf::from(path), status, old_path });
        }
        Ok(changes)
    }

    /// The origin of each line that a file has in `HEAD` (`GitAnnotationProvider`: `git blame --porcelain -l -t`).
    /// For a file that `HEAD` has under another name, those of its lines in the work tree, the ones not committed yet having
    /// none.
    /// With a `revision` those of the lines that it has there (`GitAnnotationProvider.annotate`).
    pub fn blame(&self, path: &Path, revision: Option<&str>, options: BlameOptions) -> Result<Vec<Option<BlameLine>>> {
        match revision {
            Some(revision) => self.blame_with(&[revision], path, options),
            None => self.blame_with(&["HEAD"], path, options).or_else(|_| self.blame_with(&[], path, options)),
        }
    }

    fn blame_with(&self, revision: &[&str], path: &Path, options: BlameOptions) -> Result<Vec<Option<BlameLine>>> {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let mut command = self.git();
        command.args(["blame", "--porcelain", "-l", "-t", "--encoding=UTF-8"]);
        command.args(options.ignore_whitespaces.then_some("-w"));
        command.args(match options.movements {
            DetectMovements::None => None,
            DetectMovements::Inner => Some("-M"),
            DetectMovements::Outer => Some("-C"),
        });
        command.args(revision).arg("--").arg(relative);
        let output = self.run(&mut command)?;
        Ok(parse_blame(&String::from_utf8_lossy(&output.stdout)))
    }

    /// The whole messages of some commits (`IndexDataGetter.getFullMessage`), by their hashes.
    pub fn messages(&self, commits: &[String]) -> Result<HashMap<String, String>> {
        let mut messages = HashMap::new();
        for part in commits.chunks(COMMITS_AT_ONCE) {
            let mut command = self.git();
            command.args(["show", "-s", "--encoding=UTF-8", "--format=%H%x00%B%x00"]).args(part);
            let output = self.run(&mut command)?;
            let output = String::from_utf8_lossy(&output.stdout);
            let mut fields = output.split('\0');
            while let (Some(hash), Some(message)) = (fields.next(), fields.next()) {
                messages.insert(hash.trim().to_owned(), message.trim_end().to_owned());
            }
        }
        Ok(messages)
    }

    /// The path a file has in `HEAD` (`VcsUtil.getLastCommitPath`): its old one if it was renamed since.
    pub fn last_commit_path(&self, path: &Path) -> PathBuf {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let spec = format!("HEAD:{}", with_slashes(relative));
        if self.run(self.git().args(["cat-file", "-e"]).arg(spec)).is_ok() {
            return relative.to_path_buf();
        }
        let output = self.run(self.git().args(["status", "--porcelain", "-z", "--untracked-files=no"]));
        let records = output.and_then(|output| parse_status(&String::from_utf8_lossy(&output.stdout))).unwrap_or_default();
        let old = records.into_iter().find(|record| record.path == relative).and_then(|record| record.orig_path);
        old.unwrap_or_else(|| relative.to_path_buf())
    }

    /// The last commit that changed a file (`GitAnnotationProvider.getLastRevision`).
    pub fn last_revision(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let mut command = self.git();
        command.args(["log", "-1", "--format=%H", "--"]).arg(literal(relative));
        let output = self.run(&mut command).ok()?;
        let hash = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!hash.is_empty()).then_some(hash)
    }

    /// A configuration value as git resolves it for the repository (`GitConfigUtil.getValue`).
    pub fn config(&self, key: &str) -> Option<String> {
        let output = self.run(self.git().args(["config", "--get", key])).ok()?;
        let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!value.is_empty()).then_some(value)
    }

    /// The message git has ready for the commit that ends a merge or the like (`GitMergeCommitMessageReader.read`), after a
    /// squash's.
    pub fn prepared_message(&self) -> Option<String> {
        let read = |name: &str| std::fs::read(self.git_dir.join(name)).ok().map(|text| String::from_utf8_lossy(&text).into_owned());
        let merge = read("MERGE_MSG")?;
        let message = read("SQUASH_MSG").into_iter().chain([merge]).collect::<Vec<_>>().join("\n");
        if message.trim().is_empty() {
            return None;
        }
        // `fixCommentCharsIfNeeded`.
        if !message.lines().any(|line| line.starts_with(REBASE_COMMENT_CHAR)) {
            return Some(message);
        }
        let comment = self.config("core.commentChar").unwrap_or_else(|| "#".to_owned());
        let fixed = message.split('\n').map(|line| match line.strip_prefix(REBASE_COMMENT_CHAR) {
            Some(rest) => format!("{comment}{rest}"),
            None => line.to_owned(),
        });
        Some(fixed.collect::<Vec<_>>().join("\n"))
    }

    /// The text of `commit.template`, unless it is blank (`GitCommitTemplateTracker`).
    pub fn commit_template(&self) -> Option<String> {
        let path = self.config("commit.template").filter(|path| !path.ends_with('/'))?;
        let home = || Some(std::env::home_dir()?.join(path.strip_prefix('~')?.trim_start_matches('/')));
        let in_root = || Some(self.git_dir.parent()?.join(&path));
        let file = [Some(self.root.join(&path)), home(), in_root()].into_iter().flatten().find(|file| file.exists())?;
        let text = String::from_utf8_lossy(&std::fs::read(file).ok()?).into_owned();
        (!text.trim().is_empty()).then_some(text)
    }

    /// `git config user.name`: who "me" is, whose commits the log shows in bold.
    /// `git config user.email`.
    pub fn user_email(&self) -> Option<String> {
        let output = self.run(self.git().args(["config", "user.email"])).ok()?;
        let email = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!email.is_empty()).then_some(email)
    }

    pub fn user_name(&self) -> Option<String> {
        let output = self.run(self.git().args(["config", "user.name"])).ok()?;
        let name = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }

    /// A file's content at `revision`, or in the index when `revision` is empty
    /// (`GitFileUtils.getFileContent`). `git.read.content.with` defaults to
    /// `GitTextConvMode.FILTERS`, so the content goes through the work tree's filters and line
    /// endings, as a checkout would write it.
    pub fn file_content(&self, revision: &str, path: &Path) -> Result<Vec<u8>> {
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        let spec = format!("{revision}:{}", with_slashes(relative));
        Ok(self.run(self.git().args(["cat-file", "--filters"]).arg(spec))?.stdout)
    }

    /// The modes that files have at `revision`, as the index writes them: `100755` for one that can be run, `120000` for a link.
    pub fn file_modes(&self, revision: &str, paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>> {
        let mut modes = HashMap::new();
        for paths in paths.chunks(500) {
            // It takes paths as they are.
            let paths = paths.iter().map(|path| self.relative(path));
            let output = self.run(self.git().args(["ls-tree", "-z", "--full-tree", revision, "--"]).args(paths))?;
            for line in String::from_utf8_lossy(&output.stdout).split('\0') {
                if let Some((attributes, path)) = line.split_once('\t') {
                    modes.insert(self.root.join(path), attributes.split(' ').next().unwrap_or_default().to_owned());
                }
            }
        }
        Ok(modes)
    }

    /// What a folder holds at `revision` (`GitIndexUtil.listTree`), its path being empty for the repository's root.
    pub fn list_folder(&self, revision: &str, folder: &Path) -> Result<Vec<FolderEntry>> {
        let mut command = self.git();
        command.args(["ls-tree", "-z", "--full-tree", revision]);
        let folder = self.relative(folder);
        if !folder.is_empty() {
            // It takes paths as they are.
            command.arg("--").arg(format!("{folder}/"));
        }
        let output = self.run(&mut command)?;
        let listed = String::from_utf8_lossy(&output.stdout);
        let entry = |line: &str| {
            let (attributes, path) = line.split_once('\t')?;
            let kind = match attributes.split(' ').nth(1)? {
                "tree" => FolderEntryKind::Folder,
                "commit" => FolderEntryKind::Submodule,
                _ => FolderEntryKind::File,
            };
            Some(FolderEntry { path: path.into(), kind })
        };
        Ok(listed.split('\0').filter_map(entry).collect())
    }

    /// The commit a revision names (`git rev-parse --verify`), if it names one.
    pub fn resolve(&self, revision: &str) -> Option<String> {
        let output = self.run(self.git().args(["rev-parse", "--verify", "-q", &format!("{revision}^{{commit}}")])).ok()?;
        let hash = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!hash.is_empty()).then_some(hash)
    }

    /// The commit `HEAD` points to.
    pub fn head(&self) -> Option<String> {
        let output = self.run(self.git().args(["rev-parse", "--verify", "-q", "HEAD"])).ok()?;
        let hash = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!hash.is_empty()).then_some(hash)
    }

    /// The message of the last commit, for amending (`GitCheckinEnvironment.getLastCommitMessage`).
    pub fn last_commit_message(&self) -> Result<String> {
        let output = self.run(self.git().args(["log", "-1", "--pretty=format:%B"]))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_owned())
    }
}

/// What the index holds of a file (`GitIndexUtil.StagedFile`): its mode and its content's hash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedFile {
    pub mode: String,
    pub blob: String,
}

/// A file's state in the staging area (`GitFileStatus`), a line of `git status --porcelain -z`:
/// the index and work tree status codes, the path and, for a rename or copy, the original path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRecord {
    pub index: char,
    pub work_tree: char,
    pub path: PathBuf,
    pub orig_path: Option<PathBuf>,
}

impl StatusRecord {
    /// `isConflicted`: both sides added or deleted the file, or git reports it unmerged.
    pub fn is_conflicted(&self) -> bool {
        matches!((self.index, self.work_tree), ('D', 'D') | ('A', 'A') | ('T', 'T')) || self.index == 'U' || self.work_tree == 'U'
    }

    pub fn is_untracked(&self) -> bool {
        self.index == '?' || self.work_tree == '?'
    }

    pub fn is_ignored(&self) -> bool {
        self.index == '!' || self.work_tree == '!'
    }

    /// Whether the index holds the file (`isTracked`).
    pub fn is_tracked(&self) -> bool {
        self.index != '!' && self.index != '?'
    }

    /// The change staged in the index (`getStagedStatus`).
    pub fn staged_status(&self) -> Option<FileStatus> {
        if matches!(self.index, '!' | '?') || self.is_conflicted() { None } else { file_status(self.index) }
    }

    /// The change in the work tree that is not staged (`getUnStagedStatus`).
    pub fn unstaged_status(&self) -> Option<FileStatus> {
        if matches!(self.work_tree, '!' | '?') || self.is_conflicted() { None } else { file_status(self.work_tree) }
    }

    /// The path a rename staged in the index came from (`NodeKind.STAGED.origPath`).
    pub fn staged_orig_path(&self) -> Option<&Path> {
        if matches!(self.index, 'R' | 'C') { self.orig_path.as_deref() } else { None }
    }

    /// The path a rename in the work tree came from (`NodeKind.UNSTAGED.origPath`).
    pub fn unstaged_orig_path(&self) -> Option<&Path> {
        if matches!(self.work_tree, 'R' | 'C') { self.orig_path.as_deref() } else { None }
    }
}

/// Where a version of a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentVersion {
    Head,
    Staged,
    Local,
}

impl StatusRecord {
    /// Whether there is such a version of the file.
    pub fn has(&self, version: ContentVersion) -> bool {
        match version {
            // Not one that `git add --intent-to-add` announced either.
            ContentVersion::Head => self.is_tracked() && self.index != 'A' && (self.index, self.work_tree) != (' ', 'A'),
            ContentVersion::Staged => self.is_tracked() && self.index != 'D',
            ContentVersion::Local => self.work_tree != 'D',
        }
    }

    /// The path the file has in that version.
    pub fn path_in(&self, version: ContentVersion) -> &Path {
        let original = self.orig_path.as_deref().unwrap_or(&self.path);
        match version {
            ContentVersion::Head => original,
            ContentVersion::Staged if matches!(self.index, 'R' | 'C') => &self.path,
            ContentVersion::Staged => original,
            ContentVersion::Local => &self.path,
        }
    }
}

/// `getFileStatus`: the status a status code stands for; untracked and ignored files have none
/// here.
fn file_status(code: char) -> Option<FileStatus> {
    match code {
        'M' | 'R' | 'C' | 'T' => Some(FileStatus::Modified),
        'A' => Some(FileStatus::Added),
        'D' => Some(FileStatus::Deleted),
        'U' => Some(FileStatus::Conflict),
        _ => None,
    }
}

/// How many commits one command is given.
const COMMITS_AT_ONCE: usize = 500;

/// `GitAnnotationProvider.parseAnnotations`: a header (`<hash> <original line> <final line>
/// [<lines>]`) for each line, the commit's fields after its first header, and the line's text
/// after a tab. The all-zero hash marks lines not committed yet.
fn parse_blame(output: &str) -> Vec<Option<BlameLine>> {
    let mut commits: HashMap<&str, Arc<BlameCommit>> = HashMap::new();
    let mut lines: Vec<Option<BlameLine>> = Vec::new();
    // The line's commit, its places before and now, and what is told about the commit if it is new.
    let mut current: Option<(&str, usize, usize, Option<BlameCommit>)> = None;
    for line in output.lines() {
        if line.starts_with('\t') {
            let Some((hash, original, number, told)) = current.take() else { continue };
            if let Some(told) = told {
                commits.insert(hash, Arc::new(told));
            }
            let commit = commits.get(hash).filter(|_| hash.chars().any(|ch| ch != '0'));
            if lines.len() < number {
                lines.resize(number, None);
            }
            lines[number - 1] = commit.map(|commit| BlameLine { commit: commit.clone(), original_line: original.saturating_sub(1) });
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let Some((_, _, _, told)) = &mut current else {
            let mut numbers = value.split(' ').map(|number| number.parse().unwrap_or(0));
            let (original, number) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
            let is_hash = key.len() >= 40 && key.chars().all(|ch| ch.is_ascii_hexdigit());
            if is_hash && number > 0 {
                let new = !commits.contains_key(key);
                current = Some((key, original, number, new.then(|| BlameCommit { hash: key.to_owned(), ..Default::default() })));
            }
            continue;
        };
        let Some(commit) = told else { continue };
        match key {
            "author" => commit.author = value.to_owned(),
            "author-mail" => commit.author_mail = value.trim_matches(|ch| ch == '<' || ch == '>').to_owned(),
            "author-time" => commit.author_time = value.parse().unwrap_or(0),
            "committer-time" => commit.committer_time = value.parse().unwrap_or(0),
            "summary" => commit.summary = value.to_owned(),
            "filename" => commit.path = PathBuf::from(value),
            "previous" => commit.previous = value.split_once(' ').map(|(hash, path)| (hash.to_owned(), PathBuf::from(path))),
            _ => {}
        }
    }
    lines
}

/// `parseGitStatusOutput`: NUL-separated `XY path` records, a rename's record followed by the
/// original path.
fn parse_status(output: &str) -> Result<Vec<StatusRecord>> {
    let known = |code: char| matches!(code, ' ' | 'M' | 'A' | 'D' | 'C' | 'R' | 'U' | 'T' | '!' | '?');
    let mut records = Vec::new();
    let mut parts = output.split('\0');
    while let Some(line) = parts.next() {
        if line.trim().is_empty() || line.starts_with("starting fsmonitor-daemon in ") {
            continue;
        }
        let mut chars = line.chars();
        let (Some(x), Some(y), Some(' ')) = (chars.next(), chars.next(), chars.next()) else {
            return Err(Error(format!("unexpected git status line: {line}")));
        };
        if !known(x) || !known(y) {
            return Err(Error(format!("unexpected git status {x}{y}: {line}")));
        }
        let path = PathBuf::from(chars.as_str());
        let orig_path = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') {
            Some(PathBuf::from(parts.next().ok_or_else(|| Error(format!("no original path for {line}")))?))
        } else {
            None
        };
        records.push(StatusRecord { index: x, work_tree: y, path, orig_path });
    }
    Ok(records)
}

/// `GitChangesCollector.collectChanges`: the change a status record stands for, if any.
fn change_of(record: &StatusRecord) -> Result<Option<Change>> {
    use FileStatus::*;
    let change = |status| Ok(Some(Change { path: record.path.clone(), status, old_path: None }));
    let rename = || Ok(Some(Change { path: record.path.clone(), status: Modified, old_path: record.orig_path.clone() }));
    let unexpected = || Err(Error(format!("unexpected git status {}{}", record.index, record.work_tree)));
    match (record.index, record.work_tree) {
        (' ', 'M' | 'T') => change(Modified),
        (' ', 'D') => change(Deleted),
        (' ', 'A' | 'C') => change(Added),
        (' ', 'U') => change(Conflict),
        (' ', 'R') => rename(),
        ('M', ' ' | 'T') => change(Modified),
        ('M', 'D') => change(Deleted),
        ('A' | 'C', 'M' | ' ' | 'T') => change(Added),
        // Added, then deleted: no change.
        ('A' | 'C', 'D') => Ok(None),
        ('A' | 'C', 'U' | 'A') => change(Conflict),
        ('D', 'M' | ' ' | 'T') => change(Deleted),
        ('D', 'U' | 'D') => change(Conflict),
        ('D', 'C' | 'A') => change(Modified),
        ('D', 'R') => rename(),
        ('U', 'U' | 'T' | 'A' | 'D') => change(Conflict),
        ('R', 'D') => {
            Ok(Some(Change { path: record.orig_path.clone().unwrap_or_else(|| record.path.clone()), status: Deleted, old_path: None }))
        }
        ('R', ' ' | 'M' | 'T') => rename(),
        ('T', ' ' | 'M') => change(Modified),
        ('T', 'D') => change(Deleted),
        ('T', 'T') => change(Conflict),
        _ => unexpected(),
    }
}

/// Of the changes to each parent of a commit, those of the files that differ from all of them, each file's together
/// (`VcsStatusMerger.merge`): what a merge only brings together isn't among them.
pub fn own_changes(to_parents: &[Vec<Change>]) -> Vec<Vec<Change>> {
    let Some((first, others)) = to_parents.split_first() else { return Vec::new() };
    let others: Vec<HashMap<&Path, &Change>> =
        others.iter().map(|changes| changes.iter().map(|change| (change.path.as_path(), change)).collect()).collect();
    let of_file = |change: &Change| -> Option<Vec<Change>> {
        let others = others.iter().map(|changes| changes.get(change.path.as_path()).map(|&change| change.clone()));
        std::iter::once(Some(change.clone())).chain(others).collect()
    };
    first.iter().filter_map(of_file).collect()
}

/// Copies an index together with its time, which a copy on Linux doesn't have by itself. Git goes by it: a file with the time and
/// size that the index has for it can still have changed in the second in which the index was written, and only then git reads it.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    std::fs::File::options().write(true).open(to)?.set_modified(std::fs::metadata(from)?.modified()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_is_read_from_the_settings() {
        let other = "[remote \"fork\"]\n\turl = https://example.com/fork.git\n";
        let origin =
            "[core]\n\turl = no\n[remote \"origin\"]\n\tfetch = +refs/heads/*\n\tURL = git@example.com:lab/app.git\n[branch \"main\"]\n";
        assert_eq!(remote_in(&format!("{other}{origin}")).as_deref(), Some("git@example.com:lab/app.git"));
        assert_eq!(remote_in(other).as_deref(), Some("https://example.com/fork.git"));
        assert_eq!(remote_in("[core]\n\tbare = false\n"), None);
        // What git writes for `C:\work\near #1.git`, and what it reads from a line with a comment.
        let folder = "[remote \"near\"]\n\turl = \"C:\\\\work\\\\near #1.git\"\n";
        assert_eq!(remote_in(folder).as_deref(), Some("C:\\work\\near #1.git"));
        assert_eq!(remote_in("[remote \"near\"]\n\turl = ../near.git  # ours\n").as_deref(), Some("../near.git"));
    }

    #[test]
    fn presentable_error_output() {
        let error = Error("fatal: '../nope.git' does not appear to be a git repository\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.".into());
        assert_eq!(
            error.html(),
            "'../nope.git' does not appear to be a git repository<br/>Could not read from remote repository.<br/>Please make sure you have the correct access rights<br/>and the repository exists."
        );
        assert_eq!(Error("error: a <b> & c".into()).html(), "a &lt;b&gt; &amp; c");
    }

    #[test]
    fn parses_porcelain_records() {
        let output = " M README.md\0D  gone.txt\0A  src/new.rs\0R  new.rs\0old.rs\0?? todo.txt\0";
        let records = parse_status(output).unwrap();
        assert_eq!(records.len(), 5);
        assert_eq!(records[3].orig_path.as_deref(), Some(Path::new("old.rs")));
        let changes: Vec<FileStatus> =
            records.iter().filter(|r| r.index != '?').filter_map(|r| change_of(r).unwrap()).map(|c| c.status).collect();
        assert_eq!(changes, [FileStatus::Modified, FileStatus::Deleted, FileStatus::Added, FileStatus::Modified]);
    }

    #[test]
    fn versions_of_a_renamed_file() {
        use ContentVersion::{Head, Local, Staged};
        let records = parse_status("R  new.rs\0old.rs\0 R b.rs\0a.rs\0AD gone.rs\0D  staged.rs\0 A intended.rs\0?? new.txt\0").unwrap();
        let paths = |record: &StatusRecord| [Head, Staged, Local].map(|version| record.path_in(version).display().to_string());
        assert_eq!(paths(&records[0]), ["old.rs", "new.rs", "new.rs"]);
        assert_eq!(paths(&records[1]), ["a.rs", "a.rs", "b.rs"]);
        let has: Vec<_> = records.iter().map(|record| [Head, Staged, Local].map(|version| record.has(version))).collect();
        let [all, no_head] = [[true; 3], [false, true, true]];
        assert_eq!(has, [all, all, [false, true, false], [true, false, true], no_head, [false, false, true]]);
    }

    #[test]
    fn parses_blame_porcelain() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let zero = "0".repeat(40);
        let output = format!(
            "{a} 1 1 2\nauthor Ada Lovelace\nauthor-mail <ada@example.com>\nauthor-time 100\ncommitter-time 101\nsummary First\nprevious {b} old name\nfilename f\n\tone\n\
             {a} 5 2\n\ttwo\n\
             {b} 3 3 1\nauthor Grace\nauthor-mail <g@example.com>\nauthor-time 200\ncommitter-time 201\nsummary Second\nfilename f\n\tthree\n\
             {zero} 4 4 1\nauthor Not Committed Yet\nauthor-time 300\nsummary Version of f from f\nfilename f\n\tfour\n"
        );
        let lines = parse_blame(&output);
        assert_eq!(lines.len(), 4);
        let line = |index: usize| lines[index].as_ref().unwrap();
        assert_eq!(line(0).commit.author, "Ada Lovelace");
        assert_eq!(line(0).commit.author_mail, "ada@example.com");
        assert_eq!(line(0).commit.previous, Some((b.clone(), PathBuf::from("old name"))));
        assert_eq!((line(1).commit.hash.as_str(), line(1).original_line), (a.as_str(), 4));
        assert_eq!((line(2).commit.committer_time, line(2).commit.path.as_path()), (201, Path::new("f")));
        assert!(lines[3].is_none());
    }

    #[test]
    fn reads_a_repository() {
        let dir = std::env::temp_dir().join(format!("jolt-git-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .current_dir(&dir)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("b.txt")).unwrap();
        std::fs::write(dir.join("c.txt"), "c\n").unwrap();

        let repository = Repository::discover(&dir.join("a.txt")).unwrap();
        assert_eq!(repository.current_branch().as_deref(), Some("main"));
        let status = repository.status(false).unwrap();
        let mut changes: Vec<(String, FileStatus)> = status.changes.iter().map(|c| (c.path.display().to_string(), c.status)).collect();
        changes.sort();
        assert_eq!(changes, [("a.txt".into(), FileStatus::Modified), ("b.txt".into(), FileStatus::Deleted)]);
        assert_eq!(status.unversioned, [PathBuf::from("c.txt")]);
        git(&["add", "c.txt"]);
        assert_eq!(repository.file_content("HEAD", &dir.join("a.txt")).unwrap(), b"a\n");
        assert_eq!(repository.file_content("", &dir.join("c.txt")).unwrap(), b"c\n");
        assert!(repository.file_content("HEAD", &dir.join("c.txt")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Git takes a file for unchanged that has the size and the second it had, unless its index is as old as that second.
    #[test]
    fn commits_a_file_that_changed_twice_in_a_second() {
        let next_second = || {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1005 - u64::from(now.subsec_millis())));
        };
        let folder = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(folder.path()).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.org"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            git(&["config", key, value]);
        }
        let repository = Repository::discover(folder.path()).unwrap();
        let file = repository.root().join("a");
        next_second();
        std::fs::write(&file, "one\n").unwrap();
        git(&["add", "a"]);
        git(&["commit", "-q", "-m", "one"]);
        std::fs::write(&file, "two\n").unwrap();
        next_second();
        repository.commit("two", &CommitContent { files: vec![file], ..Default::default() }, false).unwrap();
        assert_eq!(git(&["show", "HEAD:a"]), "two");
    }

    #[test]
    fn commits_one_files_content_alone() {
        let dir = std::env::temp_dir().join(format!("jolt-git-partial-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        for (key, value) in
            [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")]
        {
            git(&["config", key, value]);
        }
        std::fs::write(dir.join("a.txt"), "1\n2\n3\n").unwrap();
        std::fs::write(dir.join("b.txt"), "b\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("a.txt"), "1\nX\n3\nY\n").unwrap();
        std::fs::write(dir.join("b.txt"), "staged\n").unwrap();
        git(&["add", "b.txt"]);

        let repository = Repository::discover(&dir.join("a.txt")).unwrap();
        let part = |content: &str| {
            let part = PartialFile { path: dir.join("a.txt"), old_path: None, content: content.into() };
            CommitContent { parts: vec![part], ..Default::default() }
        };
        repository.commit("part", &part("1\nX\n3\n"), false).unwrap();
        assert_eq!(git(&["show", "HEAD:a.txt"]), "1\nX\n3\n");
        assert_eq!(git(&["show", "HEAD:b.txt"]), "b\n");
        assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "part");
        // The rest of the file's changes stay in the work tree; the other file stays staged.
        assert_eq!(git(&["diff", "--name-only"]).trim(), "a.txt");
        assert_eq!(git(&["diff", "--cached", "--name-only"]).trim(), "b.txt");
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "1\nX\n3\nY\n");

        repository.commit("part, amended", &part("1\nX\n3\nY\n"), true).unwrap();
        assert_eq!(git(&["rev-list", "--count", "HEAD"]).trim(), "2");
        assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "part, amended");
        assert_eq!(git(&["diff", "--name-only"]).trim(), "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn commits_parts_of_files_with_whole_ones() {
        let dir = std::env::temp_dir().join(format!("jolt-git-parts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "commit.gpgsign", "false"]);
        for name in ["whole.txt", "gone.txt", "old.sh", "staged.txt", "from.txt", "a[1].txt", "a1.txt"] {
            std::fs::write(dir.join(name), format!("{name}\n1\n2\n3\n")).unwrap();
        }
        git(&["add", "-A"]);
        git(&["update-index", "--chmod=+x", "old.sh"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("whole.txt"), "changed\n").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        std::fs::rename(dir.join("old.sh"), dir.join("new.sh")).unwrap();
        std::fs::write(dir.join("new.sh"), "old.sh\nX\n2\nY\n").unwrap();
        std::fs::write(dir.join("staged.txt"), "staged\n").unwrap();
        git(&["add", "staged.txt"]);
        // One renamed in the index already, and one whose name is a pattern for another.
        git(&["mv", "from.txt", "to.txt"]);
        std::fs::write(dir.join("a[1].txt"), "changed\n").unwrap();
        std::fs::write(dir.join("a1.txt"), "left out\n").unwrap();

        let repository = Repository::discover(&dir).unwrap();
        let part = PartialFile { path: dir.join("new.sh"), old_path: Some(dir.join("old.sh")), content: b"old.sh\nX\n2\n3\n".into() };
        let all = |names: &[&str]| names.iter().map(|name| dir.join(name)).collect();
        // One of them is known to be gone, the other isn't.
        let (files, removed) = (all(&["whole.txt", "gone.txt", "to.txt", "a[1].txt"]), all(&["from.txt"]));
        repository.commit("parts", &CommitContent { files, removed, parts: vec![part] }, false).unwrap();
        assert_eq!(git(&["ls-tree", "-r", "--name-only", "HEAD"]), "a1.txt\na[1].txt\nnew.sh\nstaged.txt\nto.txt\nwhole.txt\n");
        assert_eq!(git(&["show", "HEAD:a[1].txt"]), "changed\n");
        assert_eq!(git(&["show", "HEAD:a1.txt"]), "a1.txt\n1\n2\n3\n");
        assert_eq!(git(&["show", "HEAD:new.sh"]), "old.sh\nX\n2\n3\n");
        assert!(git(&["ls-tree", "HEAD", "new.sh"]).starts_with("100755"));
        assert_eq!(git(&["show", "HEAD:whole.txt"]), "changed\n");
        // What was staged stays so, and what was left out isn't committed.
        assert_eq!(git(&["diff", "--cached", "--name-only"]), "staged.txt\n");
        assert_eq!(git(&["diff", "--name-only", "--", "whole.txt", "gone.txt", "old.sh"]), "");
        assert_eq!(git(&["diff", "-U0", "--", "new.sh"]).lines().filter(|line| line.starts_with(['+', '-'])).skip(2).count(), 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tells_the_modes_of_files() {
        let dir = std::env::temp_dir().join(format!("jolt-git-modes-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in")).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        for file in ["plain", "in/run", "in/[a]*"].into_iter().filter(|file| cfg!(unix) || !file.contains('*')) {
            std::fs::write(dir.join(file), "text").unwrap();
        }
        git(&["add", "-A"]);
        git(&["update-index", "--chmod=+x", "in/run"]);
        git(&["-c", "user.name=A", "-c", "user.email=a@b", "commit", "-q", "-m", "one"]);
        let repository = Repository::discover(&dir).unwrap();
        let at = |path: &str| repository.root().join(path);
        let modes = repository.file_modes("HEAD", &[at("plain"), PathBuf::from("in/run"), at("none"), at("in/[a]*")]).unwrap();
        let mode = |path: &str| modes.get(&at(path)).map(String::as_str);
        assert_eq!((mode("plain"), mode("in/run"), mode("none")), (Some("100644"), Some("100755"), None));
        assert_eq!(mode("in/[a]*").is_some(), cfg!(unix));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lists_what_a_commit_has_in_a_folder() {
        let dir = std::env::temp_dir().join(format!("jolt-git-folders-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("in/deep")).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        for file in ["a b.txt", "in/ä.txt", "in/deep/c.txt"] {
            std::fs::write(dir.join(file), "text").unwrap();
        }
        git(&["add", "-A"]);
        // A submodule: only its commit counts.
        git(&["update-index", "--add", "--cacheinfo", "160000,0123456789012345678901234567890123456789,module"]);
        let commit = ["-c", "user.name=A", "-c", "user.email=a@b", "-c", "commit.gpgsign=false", "commit", "-q", "-m"];
        git(&[&commit[..], &["one"]].concat());
        std::fs::remove_file(dir.join("a b.txt")).unwrap();
        let repository = Repository::discover(&dir).unwrap();
        let list = |folder: &str| {
            let entries = repository.list_folder("HEAD", Path::new(folder)).unwrap();
            entries.into_iter().map(|entry| (entry.path.to_string_lossy().into_owned(), entry.kind)).collect::<Vec<_>>()
        };
        use FolderEntryKind::*;
        let owned = |entries: &[(&str, FolderEntryKind)]| entries.iter().map(|(path, kind)| (path.to_string(), *kind)).collect::<Vec<_>>();
        assert_eq!(list(""), owned(&[("a b.txt", File), ("in", Folder), ("module", Submodule)]));
        assert_eq!(list("in"), owned(&[("in/deep", Folder), ("in/ä.txt", File)]));
        assert_eq!(list("none"), []);
        assert!(repository.list_folder("no-such-commit", Path::new("")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_that_are_patterns_stand_for_themselves() {
        let dir = std::env::temp_dir().join(format!("jolt-git-patterns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        for (key, value) in [("user.email", "test@example.com"), ("user.name", "Test"), ("commit.gpgsign", "false")] {
            git(&["config", key, value]);
        }
        let write = |text: &str| ["[id].tsx", "d.tsx"].iter().for_each(|name| std::fs::write(dir.join(name), text).unwrap());
        write("1\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);

        let repository = Repository::discover(&dir).unwrap();
        let own = [PathBuf::from("[id].tsx")];
        let staged = || git(&["diff", "--cached", "--name-only"]);
        write("2\n");
        repository.add(&own).unwrap();
        assert_eq!(staged(), "[id].tsx\n");
        git(&["add", "-A"]);
        repository.reset(&own).unwrap();
        assert_eq!(staged(), "d.tsx\n");
        repository.reset(&[PathBuf::from("d.tsx")]).unwrap();
        repository.rollback(&[Change { path: own[0].clone(), status: FileStatus::Modified, old_path: None }], false).unwrap();
        assert_eq!(git(&["diff", "--name-only"]), "d.tsx\n");
        write("3\n");
        repository.commit("own", &CommitContent { files: own.to_vec(), ..Default::default() }, false).unwrap();
        assert_eq!(git(&["show", "--format=", "--name-only", "HEAD"]), "[id].tsx\n");
        assert_eq!(repository.status_of(&own[0]).unwrap(), []);
        assert_eq!(repository.tracked_files(&own[0]).unwrap(), own);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn writes_a_text_into_the_index_alone() {
        let dir = std::env::temp_dir().join(format!("jolt-git-staged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join(".gitattributes"), "*.txt text eol=crlf\n").unwrap();
        // A name that is a pattern too.
        std::fs::write(dir.join("a[1].txt"), "1\r\n2\r\n").unwrap();
        std::fs::write(dir.join("a1.txt"), "other\r\n").unwrap();
        git(&["add", "-A"]);
        git(&["update-index", "--chmod=+x", "a[1].txt"]);

        let repository = Repository::discover(&dir).unwrap();
        let path = dir.join("a[1].txt");
        let staged = repository.staged_file(&path).unwrap().unwrap();
        assert_eq!(staged.mode, "100755");
        assert_eq!(repository.file_content("", &path).unwrap(), b"1\r\n2\r\n");
        let written = repository.write_staged(&path, &staged, b"1\r\nX\r\n").unwrap();
        assert_eq!(repository.staged_file(&path).unwrap(), Some(written.clone()));
        assert_eq!((written.mode.as_str(), written.blob == staged.blob), ("100755", false));
        // As git stores it, and as the file would have it.
        assert_eq!(git(&["cat-file", "blob", &written.blob]), "1\nX\n");
        assert_eq!(repository.file_content("", &path).unwrap(), b"1\r\nX\r\n");
        assert_eq!(std::fs::read(&path).unwrap(), b"1\r\n2\r\n");
        assert_eq!(repository.staged_file(&dir.join("none.txt")).unwrap(), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prepared_messages_and_templates() {
        let dir = std::env::temp_dir().join(format!("jolt-git-message-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = dir.as_path();
        let git = |args: &[&str]| assert!(Command::new("git").current_dir(root).args(args).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        // Whatever the user's own configuration names.
        git(&["config", "commit.template", ""]);
        let repository = Repository::discover(root).unwrap();
        assert_eq!((repository.prepared_message(), repository.commit_template()), (None, None));
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        // A squash alone has none.
        write(".git/SQUASH_MSG", "Squashed\n");
        assert_eq!(repository.prepared_message(), None);
        write(".git/MERGE_MSG", "Merge x\n\n\u{1} Conflicts:\n");
        assert_eq!(repository.prepared_message().as_deref(), Some("Squashed\n\nMerge x\n\n# Conflicts:\n"));
        std::fs::rename(root.join(".git/MERGE_MSG"), root.join("old")).unwrap();
        git(&["config", "commit.template", "template.txt"]);
        assert_eq!(repository.commit_template(), None);
        write("template.txt", " \n");
        assert_eq!(repository.commit_template(), None);
        write("template.txt", "\n# Say why\n");
        assert_eq!(repository.commit_template().as_deref(), Some("\n# Say why\n"));
        repository.add(&["template.txt".into()]).unwrap();
        repository.commit_staged("Add it\n# Say why", false).unwrap();
        assert_eq!(repository.last_commit_message().unwrap(), "Add it");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn commits_renames_and_merges() {
        let dir = std::env::temp_dir().join(format!("jolt-git-commit-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| Command::new("git").current_dir(&dir).args(args).output().unwrap();
        let git = |args: &[&str]| {
            let output = run(args);
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false")] {
            git(&["config", key, value]);
        }
        std::fs::write(dir.join("old.txt"), "1\n2\n3\n").unwrap();
        std::fs::write(dir.join("x.txt"), "x\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        let repository = Repository::discover(&dir).unwrap();

        git(&["mv", "old.txt", "new.txt"]);
        std::fs::write(dir.join("x.txt"), "changed\n").unwrap();
        let change = repository.status(false).unwrap().changes.into_iter().find(|change| change.old_path.is_some()).unwrap();
        let mut content = CommitContent::default();
        content.add(&change);
        repository.commit("renamed", &content, false).unwrap();
        assert_eq!(git(&["show", "--format=", "--name-status", "-M"]), "R100\told.txt\tnew.txt");
        assert_eq!(git(&["status", "--porcelain"]), "M x.txt");
        git(&["commit", "-q", "-a", "-m", "main"]);

        // Without files, the last commit only gets another message, whatever is staged.
        std::fs::write(dir.join("staged.txt"), "s\n").unwrap();
        git(&["add", "staged.txt"]);
        repository.commit("main, amended", &CommitContent::default(), true).unwrap();
        assert_eq!(git(&["log", "-1", "--format=%s"]), "main, amended");
        assert_eq!(git(&["status", "--porcelain"]), "A  staged.txt");
        git(&["rm", "-q", "-f", "staged.txt"]);

        git(&["checkout", "-q", "-b", "side", "HEAD~1"]);
        std::fs::write(dir.join("x.txt"), "side\n").unwrap();
        git(&["commit", "-q", "-a", "-m", "side"]);
        assert!(!run(&["merge", "-q", "main"]).status.success());
        std::fs::write(dir.join("x.txt"), "both\n").unwrap();
        repository.commit("merged", &CommitContent { files: vec!["x.txt".into()], ..Default::default() }, false).unwrap();
        assert_eq!(git(&["log", "-1", "--format=%s|%P"]).split(' ').count(), 2);
        assert_eq!(repository.state(), RepositoryState::Normal);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn compares_a_moved_file_with_its_old_one() {
        let dir = std::env::temp_dir().join(format!("jolt-git-move-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("dir")).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("x.txt"), "x\n").unwrap();
        std::fs::write(dir.join("dir/a.txt"), "a\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(dir.join("dir/untracked.txt"), "u\n").unwrap();

        let repository = Repository::discover(&dir).unwrap();
        std::fs::rename(dir.join("x.txt"), dir.join("y.txt")).unwrap();
        std::fs::rename(dir.join("dir"), dir.join("moved")).unwrap();
        repository.add(&["y.txt".into(), "moved/a.txt".into()]).unwrap();
        repository.remove_from_index(&["x.txt".into(), "dir".into(), "gone.txt".into()], true).unwrap();
        let status = git(&["status", "--porcelain"]);
        let mut lines: Vec<&str> = status.lines().collect();
        lines.sort();
        assert_eq!(lines, ["?? moved/untracked.txt", "R  dir/a.txt -> moved/a.txt", "R  x.txt -> y.txt"]);
        // A renamed file is compared with what it was in the last commit.
        assert_eq!(repository.last_commit_path(&dir.join("y.txt")), Path::new("x.txt"));
        assert_eq!(repository.last_commit_path(&dir.join("moved/a.txt")), Path::new("dir/a.txt"));
        git(&["commit", "-q", "-m", "second"]);
        assert_eq!(repository.last_commit_path(&dir.join("y.txt")), Path::new("y.txt"));

        std::fs::write(dir.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(dir.join("a.log"), "").unwrap();
        let untracked = repository.untracked_files(&["y.txt".into(), "a.log".into(), "moved".into(), "nothing".into()]).unwrap();
        assert_eq!(untracked, HashSet::from([PathBuf::from("moved/untracked.txt")]));
        repository.add_as_empty(&["moved/untracked.txt".into()]).unwrap();
        assert_eq!(git(&["status", "--porcelain"]), "AM moved/untracked.txt\n?? .gitignore\n");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rolls_changes_back_to_head() {
        let dir = std::env::temp_dir().join(format!("jolt-git-rollback-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        std::fs::write(dir.join("gone.txt"), "gone\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);

        // Modified (staged and not), deleted, and added.
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        git(&["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "unstaged\n").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();
        git(&["add", "new.txt"]);

        let repository = Repository::discover(&dir).unwrap();
        let changes = repository.status(false).unwrap().changes;
        assert_eq!(changes.len(), 3);
        repository.rollback(&changes, true).unwrap();
        assert!(repository.status_records(false).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "a\n");
        assert!(dir.join("gone.txt").exists());
        assert!(!dir.join("new.txt").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stages_unstages_and_commits_the_index() {
        let dir = std::env::temp_dir().join(format!("jolt-git-stage-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git").current_dir(&dir).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "T"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "first"]);

        // Staged, then changed again: in both the index and the work tree.
        std::fs::write(dir.join("a.txt"), "staged\n").unwrap();
        git(&["add", "a.txt"]);
        std::fs::write(dir.join("a.txt"), "unstaged\n").unwrap();
        std::fs::write(dir.join("new.txt"), "new\n").unwrap();

        let repository = Repository::discover(&dir).unwrap();
        let records = repository.status_records(false).unwrap();
        let a = records.iter().find(|record| record.path == Path::new("a.txt")).unwrap();
        assert_eq!((a.staged_status(), a.unstaged_status()), (Some(FileStatus::Modified), Some(FileStatus::Modified)));
        let new = records.iter().find(|record| record.path == Path::new("new.txt")).unwrap();
        assert!(new.is_untracked());
        assert_eq!((new.staged_status(), new.unstaged_status()), (None, None));

        repository.add(&[PathBuf::from("new.txt")]).unwrap();
        repository.reset(&[PathBuf::from("a.txt")]).unwrap();
        let records = repository.status_records(false).unwrap();
        let a = records.iter().find(|record| record.path == Path::new("a.txt")).unwrap();
        assert_eq!((a.staged_status(), a.unstaged_status()), (None, Some(FileStatus::Modified)));
        let new = records.iter().find(|record| record.path == Path::new("new.txt")).unwrap();
        assert_eq!(new.staged_status(), Some(FileStatus::Added));

        // Only the index is committed: a.txt stays changed.
        repository.commit_staged("second", false).unwrap();
        let records = repository.status_records(false).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].path, Path::new("a.txt"));
        assert_eq!(repository.last_commit_message().unwrap(), "second");
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod fetch_tests {
    use super::*;

    #[test]
    fn pruned_lines_name_the_deleted_branch() {
        assert_eq!(pruned_ref(" x [deleted]         (none)     -> origin/feature"), Some("origin/feature"));
        assert_eq!(pruned_ref("   abc..def  master -> origin/master"), None);
    }

    #[test]
    fn tags_modes_add_their_option() {
        assert_eq!(FetchTagsMode::from_index(0).param(), None);
        assert_eq!(FetchTagsMode::from_index(3).param(), Some("--no-tags"));
    }
}

#[cfg(test)]
mod push_tests {
    use super::*;

    #[test]
    fn porcelain_lines_parse() {
        let out = "To github.com:a/b.git\n \trefs/heads/master:refs/heads/master\tabc123..def456\n!\trefs/heads/x:refs/heads/x\t[rejected] (fetch first)\n=\trefs/heads/y:refs/heads/y\t[up to date]\nDone";
        let results = parse_push_output(out.lines());
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].kind, PushRefType::Success);
        assert_eq!(results[0].range.as_deref(), Some("abc123..def456"));
        assert_eq!(results[1].kind, PushRefType::Rejected);
        assert!(results[1].is_non_ff());
        assert_eq!(results[1].reason.as_deref(), Some("fetch first"));
        assert_eq!(results[2].kind, PushRefType::UpToDate);
    }
}

#[cfg(test)]
mod difference_tests {
    use super::*;

    #[test]
    fn tells_what_differs() {
        let (folder, repository) = checkout::tests::repository();
        let (root, git) = (folder.path(), |args: &[&str]| checkout::tests::git(folder.path(), args));
        std::fs::create_dir(root.join("[in]")).unwrap();
        for (name, text) in [("[in]/a", "a\n"), ("i", "i\n"), ("moves", "1\n2\n3\n4\n5\n"), ("goes", "goes\n")] {
            std::fs::write(root.join(name), text).unwrap();
        }
        git(&["add", "-A"]);
        git(&["commit", "-qm", "files"]);
        let first = repository.head().unwrap();
        std::fs::write(root.join("[in]/a"), "b\n").unwrap();
        std::fs::write(root.join("i"), "j\n").unwrap();
        git(&["mv", "moves", "moved"]);
        git(&["commit", "-qam", "changes"]);
        let second = repository.head().unwrap();
        std::fs::remove_file(root.join("goes")).unwrap();
        std::fs::write(root.join("new"), "new\n").unwrap();
        let of = |from: &str, to: Option<&str>, paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|path| (*path).to_owned()).collect();
            let changes = repository.differences(from, to, &paths).unwrap();
            let text = |change: Change| {
                let from = change.old_path.map(|path| format!("{}>", path.display())).unwrap_or_default();
                format!("{from}{} {:?}", change.path.display(), change.status)
            };
            changes.into_iter().map(text).collect::<Vec<_>>().join(", ")
        };
        assert_eq!(of(&first, Some(&second), &[]), "[in]/a Modified, i Modified, moves>moved Modified");
        assert_eq!(of(&second, Some(&first), &["moves"]), "moves Added");
        // A path isn't a pattern.
        assert_eq!(of(&first, Some(&second), &["[in]"]), "[in]/a Modified");
        assert_eq!(of(&second, None, &[]), "goes Deleted", "git doesn't know the new one");
        assert_eq!(of(&first, None, &["goes", "i"]), "goes Deleted, i Modified");
        assert!(repository.differences("nothing", None, &[]).is_err());
    }
}
