//! The repositories of the projects as the user interface has them: their operations are requests to the project's worker.

use std::collections::{HashMap, HashSet};

use futures::future::BoxFuture;
use gpui::App;
use jolt_git::{
    BlameLine, BlameOptions, Change, Commit, CommitDetails, Error, FetchResult, FetchTagsMode, FileRevision, FolderEntry, Progress,
    PushOptions, RebaseEntry, Ref, RemoteTagDeletion, RepositoryState, Result, Rewritten, Signature, StagedFile, StashInfo,
    StashPopFailure, Status,
};
use jolt_protocol::{
    AbortGitOperation, AddToGit, AnnotateGitFile, Ask, BranchFromGitStash, CheckGitCommitsBeyond, CheckGitMergeConflicts, CheckGitRemote,
    CheckGitTracked, CherryPickGitCommits, ClearGitStashes, CommitGitMerge, CommitToGit, CompareGitRevisions, CountGitCommits,
    CountGitDivergence, CreateGitBranch, CreateGitTag, DefineGitRemote, DeleteGitBranch, DeleteGitRemoteBranch, DeleteGitRemoteTag,
    DeleteGitTag, DropGitStash, FetchFromGit, FetchGitBranch, FileOnDisk, FindGitCommits, FindGitCommittedPath, FindGitExcludeFile,
    FindGitLastRevision, FindGitRemoteBranches, FindGitRemoteCommit, FindGitRoots, GitAppliedCommits, GitBranchUpdate, GitCommitsToRebase,
    GitCommitted, GitHead, GitInfo, GitLocalChanges, GitMerge, GitMergeOption, GitMerged, GitOperation, GitOperationDone, GitPushed,
    GitRebase, GitRebaseStep, GitReceivedCommits, GitRemoteBranch, GitStagedSaved, GitStashedChanges, GitUpdate, GitUpdateMethod,
    HashGitContent, InspectFolders, ListGitCommitsAfter, ListGitFolder, ListGitIgnoredPaths, ListGitRefs, ListGitRemotes, ListGitStashes,
    ListGitTrackedFiles, ListGitUnmergedBranches, MergeInGit, PushToGit, ReadFile, ReadGitChangesToParents, ReadGitCommit,
    ReadGitCommitChanges, ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommitsBetween,
    ReadGitCommitsToRebase, ReadGitFileContent, ReadGitFileModes, ReadGitFileRevisions, ReadGitHead, ReadGitInfo, ReadGitLastMessage,
    ReadGitOutgoingCommits, ReadGitReceivedCommits, ReadGitSignatures, ReadGitStagedFile, ReadGitStatus, RebaseGit, RebaseGitBranch,
    RemoveFromGit, RemoveGitRemote, RenameGitBranch, ResetGitPaths, ResolveGitRevision, RestoreGitPaths, RestoreGitTag, RevertGitCommits,
    RewordGitCommit, RewriteGitCommits, RollBackGitChanges, RunGitOperation, SaveGitStagedFile, StashGitChanges, TagGitCommit,
    UndoGitRewriting, UnstashGitChanges, UpdateFromGit, UpdateGitBranch, WorkerPath,
};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::editor_area::Kinds;
use crate::project_files::ProjectFiles;
use crate::workers::{self, ProjectWorker};

/// A repository of a project. Its worker does what this is asked for. There is none in a project that isn't trusted.
#[derive(Clone)]
pub(crate) struct Repository {
    worker: ProjectWorker,
    root: MachinePathBuf,
}

impl PartialEq for Repository {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl std::fmt::Debug for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Repository").field(&self.root()).finish()
    }
}

/// Whether git may run in `path`, whose configuration can name programs.
pub(crate) fn is_trusted(path: &MachinePath) -> bool {
    jolt_settings::trusted_projects::is_trusted(path) && !crate::scratches::is_scratch(path)
}

/// The own folder of the repository that the project in `folder` is another worktree of. It is looked for on this computer only.
pub(crate) fn main_of(folder: &MachinePath) -> Option<MachinePathBuf> {
    folder.as_local().and_then(jolt_git::LinkedWorktree::main_of).map(Into::into)
}

/// A path as the repository's machine has it, which is how git's requests and answers have them.
pub(crate) fn plain(path: &MachinePath) -> std::path::PathBuf {
    path.on_machine().to_path_buf().unwrap_or_default()
}

pub(crate) fn all_plain(paths: &[MachinePathBuf]) -> Vec<std::path::PathBuf> {
    paths.iter().map(|path| plain(path)).collect()
}

/// The paths that git told, relative to the repository.
pub(crate) fn known_here(paths: impl IntoIterator<Item = std::path::PathBuf>) -> Vec<MachinePathBuf> {
    paths.into_iter().map(Into::into).collect()
}

impl Repository {
    /// The repository that a file or folder is in, as far as that is known. If the worker doesn't answer in time, it is taken to be the
    /// one of the closest folder that is known.
    pub fn discover(path: &MachinePath, cx: &mut App) -> Option<Self> {
        if !is_trusted(path) {
            return None;
        }
        let known = |path: &MachinePath, cx: &App| ProjectFiles::find(cx, |folders| folders.repository(path));
        let root = known(path, cx).or_else(|| {
            let asked = workers::ask(path, |path| FindGitRoots { paths: vec![path] }, cx);
            let found = workers::in_time(asked, cx).ok()?;
            Some(found?.pop()?.map(|root| path.machine().path(&root)))
        });
        let root = root.or_else(|| path.ancestors().skip(1).find_map(|folder| known(folder, cx)))??;
        Some(Self { worker: workers::of_project(&root, cx), root })
    }

    pub fn root(&self) -> &MachinePath {
        &self.root
    }

    /// The one in a folder, which isn't asked for.
    #[cfg(test)]
    pub fn in_folder(root: &MachinePath, cx: &mut App) -> Self {
        Self { worker: workers::of_project(root, cx), root: root.to_owned() }
    }

    #[cfg(test)]
    pub fn here(&self) -> jolt_git::Repository {
        jolt_git::Repository::locate(self.root.as_local().unwrap()).expect("the repository")
    }

    pub(crate) async fn local_file(&self, path: &MachinePath) -> Option<FileOnDisk> {
        self.worker.ask(ReadFile { path: workers::folder(path), most: u64::MAX }).await
    }

    /// What a file has on disk.
    pub(crate) async fn local_content(&self, path: &MachinePath) -> std::result::Result<Vec<u8>, String> {
        match self.local_file(path).await {
            Some(FileOnDisk::Content { content, .. }) => Ok(content),
            Some(FileOnDisk::Missing) => Err("The file does not exist".into()),
            Some(FileOnDisk::TooLarge(_)) => Err("The file is too large".into()),
            Some(FileOnDisk::Failed(error)) => Err(error),
            None => Err("No answer from the project's worker".into()),
        }
    }

    pub(crate) async fn kinds(&self, paths: Vec<MachinePathBuf>) -> Kinds {
        Kinds::ask(&self.worker, paths).await
    }

    /// The path of a folder without links, if it is there.
    pub(crate) async fn real_path(&self, folder: &MachinePath) -> Option<MachinePathBuf> {
        let folders = self.worker.ask(InspectFolders { folders: vec![workers::folder(folder)] }).await?;
        folders.first()?.real_path.as_ref().map(|real| folder.machine().path(real))
    }

    /// A path in full for the worker. It may be given from the repository's root.
    fn at(&self, path: &MachinePath) -> WorkerPath {
        let is_root = path.as_os_str().is_empty();
        workers::folder(&if is_root { self.root().to_owned() } else { self.root().join(path) })
    }

    /// What can't be read if the connection ends is as if there was nothing.
    async fn ask<R: Ask<Answer: Default>>(&self, request: R) -> R::Answer {
        self.worker.ask(request).await.unwrap_or_default()
    }

    async fn read<T, R: Ask<Answer = Result<T>>>(&self, request: R) -> Result<T> {
        self.worker.ask(request).await.unwrap_or_else(|| Err(Error("No answer from the project's worker".to_owned())))
    }

    /// What changes something goes on to its end even if nobody waits for the answer.
    async fn change<R: Ask>(&self, request: R, progress: &Progress) -> Result<R::Answer> {
        self.worker.change(request, progress).await
    }

    /// What it has checked out, its branches, its tags and its remotes, all read together (`GitRepoInfo`).
    pub async fn info(&self) -> GitInfo {
        self.ask(ReadGitInfo { folder: self.worker.folder() }).await
    }

    /// The hash of the commit that is checked out.
    pub async fn head(&self) -> Option<String> {
        self.head_state().await.commit
    }

    /// Whether a revision names a commit.
    pub async fn resolves(&self, revision: &str) -> bool {
        self.resolve(revision).await.is_some()
    }

    /// The names of the remotes.
    pub async fn remotes(&self) -> Result<Vec<String>> {
        Ok(self.remotes_with_urls().await?.into_iter().map(|(name, _)| name).collect())
    }

    /// A file as a revision has it, or the index without one.
    pub async fn file_content(&self, revision: &str, path: &MachinePath) -> Result<Vec<u8>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileContent { folder, revision: revision.to_owned(), path: self.at(path) }).await
    }

    /// What the index has of a file, if it has it and without conflicts.
    pub async fn staged_file(&self, path: &MachinePath) -> Result<Option<StagedFile>> {
        let folder = self.worker.folder();
        self.read(ReadGitStagedFile { folder, path: self.at(path) }).await
    }

    /// Replaces the text that the index has of a file, unless it has another one by now than `expected`. It is asked for at once.
    pub fn save_staged(
        &self,
        path: &MachinePath,
        expected: StagedFile,
        content: Vec<u8>,
        cx: &mut App,
    ) -> BoxFuture<'static, Result<GitStagedSaved>> {
        let path = self.at(path);
        let request = |folder| SaveGitStagedFile { folder, path, expected, content };
        let saved = workers::change(self.root(), request, &Progress::default(), cx);
        Box::pin(async move { saved.await? })
    }

    /// The path that a file has in the last commit, from the repository's root: its old one if it was renamed since.
    pub async fn last_commit_path(&self, path: &MachinePath) -> MachinePathBuf {
        let folder = self.worker.folder();
        self.ask(FindGitCommittedPath { folder, path: self.at(path) }).await.into()
    }

    /// The last commit that changed a file.
    pub async fn last_revision(&self, path: &MachinePath) -> Option<String> {
        let folder = self.worker.folder();
        self.ask(FindGitLastRevision { folder, path: self.at(path) }).await
    }

    /// Whether git tracks a file.
    pub async fn is_tracked(&self, path: &MachinePath) -> bool {
        let folder = self.worker.folder();
        self.ask(CheckGitTracked { folder, path: self.at(path) }).await
    }

    /// The modes that files have at a revision, as the index writes them: `100755` for one that can be run, `120000` for a link.
    pub async fn file_modes(&self, revision: &str, paths: &[MachinePathBuf]) -> Result<HashMap<MachinePathBuf, String>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileModes { folder, revision: revision.to_owned(), paths: paths.iter().map(|path| self.at(path)).collect() })
            .await
            .map(|modes| modes.into_iter().map(|(path, mode)| (path.into(), mode)).collect())
    }

    /// The hash that git has for a file with a content.
    pub async fn blob_hash(&self, content: &[u8]) -> Result<String> {
        let folder = self.worker.folder();
        self.read(HashGitContent { folder, content: content.to_vec() }).await
    }

    /// What a folder holds at a revision.
    pub async fn list_folder(&self, revision: &str, at: &MachinePath) -> Result<Vec<FolderEntry>> {
        let folder = self.worker.folder();
        self.read(ListGitFolder { folder, revision: revision.to_owned(), at: self.at(at) }).await
    }

    /// Which commit each line of a file comes from, as the file is in a revision, or in the last commit without one.
    pub async fn blame(&self, path: &MachinePath, revision: Option<&str>, options: BlameOptions) -> Result<Vec<Option<BlameLine>>> {
        let folder = self.worker.folder();
        self.read(AnnotateGitFile { folder, path: self.at(path), revision: revision.map(str::to_owned), options }).await
    }

    /// The commits that changed the file at a path in a revision, the newest first, also under its older names.
    pub async fn file_history(&self, path: &MachinePath, revision: &str) -> Result<Vec<FileRevision>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileRevisions { folder, path: plain(path), revision: revision.to_owned() }).await
    }

    /// What a commit changed as against its first parent.
    pub async fn commit_changes(&self, hash: &str) -> Result<Vec<Change>> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitChanges { folder, hash: hash.to_owned() }).await
    }

    /// What a commit changed as against each of its parents.
    pub async fn changes_to_parents(&self, hash: &str, parents: &[String]) -> Result<Vec<Vec<Change>>> {
        let folder = self.worker.folder();
        self.read(ReadGitChangesToParents { folder, hash: hash.to_owned(), parents: parents.to_vec() }).await
    }

    /// The files that differ between two revisions, or between one and the files on the disk; only those at or under the paths, if there are any.
    pub async fn differences(&self, from: &str, to: Option<&str>, paths: &[String]) -> Result<Vec<Change>> {
        let folder = self.worker.folder();
        self.read(CompareGitRevisions { folder, from: from.to_owned(), to: to.map(str::to_owned), paths: paths.to_vec() }).await
    }

    /// The commit that a revision stands for.
    pub async fn commit_with(&self, revision: &str) -> Result<Option<Commit>> {
        let folder = self.worker.folder();
        self.read(ReadGitCommit { folder, revision: revision.to_owned() }).await
    }

    /// Who committed something and when, and the whole message.
    pub async fn commit_details(&self, hash: &str) -> Result<CommitDetails> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitDetails { folder, hash: hash.to_owned() }).await
    }

    /// The commits of one revision that another one lacks.
    pub async fn commits_between(&self, from: &str, to: &str) -> Result<Vec<Commit>> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitsBetween { folder, from: from.to_owned(), to: to.to_owned() }).await
    }

    /// The commits that a push from a branch would send to a remote's branch, or as a new one.
    pub async fn outgoing_commits(&self, source: &str, target: &str, remote: &str, new_branch: bool) -> Result<Vec<Commit>> {
        let folder = self.worker.folder();
        self.read(ReadGitOutgoingCommits {
            folder,
            source: source.to_owned(),
            target: target.to_owned(),
            remote: remote.to_owned(),
            new_branch,
        })
        .await
    }

    /// The full hashes of the commits that are there, by what stands for them.
    pub async fn commits_by_hash(&self, hashes: &[String]) -> Result<HashMap<String, String>> {
        let folder = self.worker.folder();
        self.read(FindGitCommits { folder, hashes: hashes.to_vec() }).await
    }

    /// The messages of commits by their hashes.
    pub async fn messages(&self, commits: &[String]) -> Result<HashMap<String, String>> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitMessages { folder, commits: commits.to_vec() }).await
    }

    /// The first lines of commits' messages, in the same order.
    pub async fn subjects(&self, commits: &[String]) -> Result<Vec<String>> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitSubjects { folder, commits: commits.to_vec() }).await
    }

    /// The message of the commit that is checked out.
    pub async fn last_commit_message(&self) -> Result<String> {
        let folder = self.worker.folder();
        self.read(ReadGitLastMessage { folder }).await
    }

    /// Whether commits are signed, by their hashes. Those without a signature are left out.
    pub async fn signatures(&self, hashes: &[String]) -> Result<HashMap<String, Signature>> {
        let folder = self.worker.folder();
        self.read(ReadGitSignatures { folder, hashes: hashes.to_vec() }).await
    }

    /// The commit that a revision names.
    pub async fn resolve(&self, revision: &str) -> Option<String> {
        let folder = self.worker.folder();
        self.ask(ResolveGitRevision { folder, revision: revision.to_owned() }).await
    }

    /// How many commits a range has.
    pub async fn count_commits(&self, range: &str) -> Option<usize> {
        let folder = self.worker.folder();
        self.ask(CountGitCommits { folder, range: range.to_owned() }).await
    }

    /// How many commits each of two revisions has that the other lacks.
    pub async fn left_right_count(&self, left: &str, right: &str) -> Option<(usize, usize)> {
        let folder = self.worker.folder();
        self.ask(CountGitDivergence { folder, left: left.to_owned(), right: right.to_owned() }).await
    }

    /// What a repository has checked out. This only reads files.
    pub async fn head_state(&self) -> GitHead {
        let folder = self.worker.folder();
        self.ask(ReadGitHead { folder }).await
    }

    /// All branches and tags.
    pub async fn refs(&self) -> Result<Vec<Ref>> {
        let folder = self.worker.folder();
        self.read(ListGitRefs { folder }).await
    }

    /// The remotes with their URLs, in the order of the configuration.
    pub async fn remotes_with_urls(&self) -> Result<Vec<(String, Vec<String>)>> {
        let folder = self.worker.folder();
        self.read(ListGitRemotes { folder }).await
    }

    /// The branches that have commits which the current one lacks.
    pub async fn unmerged_branches(&self) -> Result<HashSet<String>> {
        let folder = self.worker.folder();
        self.read(ListGitUnmergedBranches { folder }).await
    }

    /// The stashes, the last one first.
    pub async fn stash_list(&self) -> Result<Vec<StashInfo>> {
        let folder = self.worker.folder();
        self.read(ListGitStashes { folder }).await
    }

    /// The changed, unversioned and, if wanted, ignored files.
    pub async fn status(&self, with_ignored: bool) -> Result<Status> {
        let folder = self.worker.folder();
        self.read(ReadGitStatus { folder, with_ignored }).await
    }

    /// Whether a remote repository answers.
    pub async fn ls_remote(&self, url: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.read(CheckGitRemote { folder, url: url.to_owned() }).await
    }

    /// Adds files to the index, or only that they are there, with their text left to be staged.
    pub async fn add(&self, paths: &[MachinePathBuf], as_empty: bool) -> Result<()> {
        let folder = self.worker.folder();
        self.change(AddToGit { folder, paths: all_plain(paths), as_empty }, &Progress::default()).await?
    }

    /// Takes files out of the index: they are there as the last commit has them.
    pub async fn reset(&self, paths: &[MachinePathBuf]) -> Result<()> {
        let folder = self.worker.folder();
        self.change(ResetGitPaths { folder, paths: all_plain(paths) }, &Progress::default()).await?
    }

    /// Gives files the text that the index has.
    pub async fn revert_unstaged(&self, paths: &[MachinePathBuf]) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RestoreGitPaths { folder, paths: all_plain(paths) }, &Progress::default()).await?
    }

    /// Takes files out of the index and leaves them on the disk.
    pub async fn remove_from_index(&self, paths: &[MachinePathBuf], recursive: bool) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RemoveFromGit { folder, paths: all_plain(paths), recursive }, &Progress::default()).await?
    }

    /// Undoes local changes; those that added files delete them too if asked to.
    pub async fn rollback(&self, changes: &[Change], delete_added: bool) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RollBackGitChanges { folder, changes: changes.to_vec(), delete_added }, &Progress::default()).await?
    }

    /// Commits, and answers with the new commit.
    pub async fn commit(&self, message: &str, content: GitCommitted, amend: bool) -> Result<Option<String>> {
        let folder = self.worker.folder();
        self.change(CommitToGit { folder, message: message.to_owned(), content, amend }, &Progress::default()).await?
    }

    /// Commits a merge whose conflicts are resolved, with git's message.
    pub async fn merge_commit(&self) -> Result<()> {
        let folder = self.worker.folder();
        self.change(CommitGitMerge { folder }, &Progress::default()).await?
    }

    /// The file that says what to ignore in this clone only.
    /// The tracked files, from the repository's root.
    pub async fn tracked_files(&self) -> Result<Vec<MachinePathBuf>> {
        let folder = self.worker.folder();
        self.read(ListGitTrackedFiles { folder, path: workers::folder(MachinePath::new(".")) }).await.map(known_here)
    }

    /// The files and folders that git ignores, from the repository's root.
    pub async fn ignored_paths(&self) -> Result<Vec<MachinePathBuf>> {
        let folder = self.worker.folder();
        self.read(ListGitIgnoredPaths { folder }).await.map(known_here)
    }

    pub async fn exclude_file(&self) -> Option<MachinePathBuf> {
        let folder = self.worker.folder();
        self.ask(FindGitExcludeFile { folder }).await.map(Into::into)
    }

    /// Stashes the local changes; without a message git makes one.
    pub async fn stash_push(&self, keep_index: bool, include_untracked: bool, message: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(StashGitChanges { folder, keep_index, include_untracked, message: message.to_owned() }, &Progress::default()).await?
    }

    /// Brings the changes of a stash back.
    pub async fn unstash(&self, stash: &str, pop: bool, reinstate_index: bool) -> std::result::Result<(), StashPopFailure> {
        let folder = self.worker.folder();
        self.change(UnstashGitChanges { folder, stash: stash.to_owned(), pop, reinstate_index }, &Progress::default())
            .await
            .unwrap_or_else(|error| Err(StashPopFailure::Error(error.0)))
    }

    /// Checks out a new branch with the changes of a stash.
    pub async fn stash_branch(&self, branch: &str, stash: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(BranchFromGitStash { folder, branch: branch.to_owned(), stash: stash.to_owned() }, &Progress::default()).await?
    }

    /// Deletes a stash.
    pub async fn stash_drop(&self, stash: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(DropGitStash { folder, stash: stash.to_owned() }, &Progress::default()).await?
    }

    /// Deletes every stash.
    pub async fn stash_clear(&self) -> Result<()> {
        let folder = self.worker.folder();
        self.change(ClearGitStashes { folder }, &Progress::default()).await?
    }

    /// Makes a branch without checking it out.
    pub async fn create_branch(&self, name: &str, start_point: &str, force: bool) -> Result<()> {
        let folder = self.worker.folder();
        self.change(CreateGitBranch { folder, name: name.to_owned(), start_point: start_point.to_owned(), force }, &Progress::default())
            .await?
    }

    /// Deletes a local branch, and answers whether it had commits that no other branch has.
    pub async fn delete_branch(&self, name: &str) -> Result<bool> {
        let folder = self.worker.folder();
        self.change(DeleteGitBranch { folder, name: name.to_owned() }, &Progress::default()).await?
    }

    /// Deletes a branch of a remote and the local ones that track it, and answers with those of them that are gone.
    pub async fn delete_remote_branch(&self, remote: &str, branch: &str, tracking: &[String]) -> Result<Vec<String>> {
        let folder = self.worker.folder();
        self.change(
            DeleteGitRemoteBranch { folder, remote: remote.to_owned(), branch: branch.to_owned(), tracking: tracking.to_vec() },
            &Progress::default(),
        )
        .await?
    }

    /// Renames a local branch, which stops tracking its remote one if asked to.
    pub async fn rename_branch(&self, old: &str, new: &str, unset_upstream: bool) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RenameGitBranch { folder, old: old.to_owned(), new: new.to_owned(), unset_upstream }, &Progress::default()).await?
    }

    /// Fast-forwards a branch that isn't checked out here to its remote one.
    pub async fn update_branch(&self, branch: &str, remote: &str, remote_branch: &str) -> Result<GitBranchUpdate> {
        let folder = self.worker.folder();
        self.change(
            UpdateGitBranch { folder, branch: branch.to_owned(), remote: remote.to_owned(), remote_branch: remote_branch.to_owned() },
            &Progress::default(),
        )
        .await?
    }

    /// Whether a branch has commits that another revision lacks.
    pub async fn has_commits_beyond(&self, start_point: &str, branch: &str) -> bool {
        let folder = self.worker.folder();
        self.ask(CheckGitCommitsBeyond { folder, start_point: start_point.to_owned(), branch: branch.to_owned() }).await
    }

    /// Checks a branch out and rebases it.
    pub async fn rebase(&self, upstream: &str, branch: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RebaseGitBranch { folder, upstream: upstream.to_owned(), branch: branch.to_owned() }, &Progress::default()).await?
    }

    /// Makes a tag, one with a message if there is any, of a revision or of what is checked out.
    pub async fn create_tag(&self, name: &str, force: bool, message: &str, object: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(
            CreateGitTag { folder, name: name.to_owned(), force, message: message.to_owned(), object: object.to_owned() },
            &Progress::default(),
        )
        .await?
    }

    /// Tags a commit without a message, unless git's settings have tags signed.
    pub async fn create_tag_on(&self, name: &str, commit: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(TagGitCommit { folder, name: name.to_owned(), commit: commit.to_owned() }, &Progress::default()).await?
    }

    /// Deletes a tag, and answers with what it was of; nothing if there is no such tag.
    pub async fn delete_tag(&self, name: &str) -> Result<Option<String>> {
        let folder = self.worker.folder();
        self.change(DeleteGitTag { folder, name: name.to_owned() }, &Progress::default()).await?
    }

    /// Makes a deleted tag again.
    pub async fn restore_tag(&self, name: &str, target: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RestoreGitTag { folder, name: name.to_owned(), target: target.to_owned() }, &Progress::default()).await?
    }

    /// Deletes a tag from every remote that has it as it was here.
    pub async fn delete_remote_tag(&self, name: &str, target: &str) -> Result<RemoteTagDeletion> {
        let folder = self.worker.folder();
        self.change(DeleteGitRemoteTag { folder, name: name.to_owned(), target: target.to_owned() }, &Progress::default()).await?
    }

    /// Adds a remote, or gives the one with the old name another name or address.
    pub async fn define_remote(&self, old_name: Option<&str>, name: &str, url: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(
            DefineGitRemote { folder, old_name: old_name.map(str::to_owned), name: name.to_owned(), url: url.to_owned() },
            &Progress::default(),
        )
        .await?
    }

    /// Removes a remote.
    pub async fn remove_remote(&self, name: &str) -> Result<()> {
        let folder = self.worker.folder();
        self.change(RemoveGitRemote { folder, name: name.to_owned() }, &Progress::default()).await?
    }

    /// Fetches from remotes; nothing if it was cancelled.
    pub async fn fetch(&self, remotes: &[String], tags: FetchTagsMode, progress: &Progress) -> Option<Vec<FetchResult>> {
        let folder = self.worker.folder();
        self.change(FetchFromGit { folder, remotes: remotes.to_vec(), tags }, progress).await.unwrap_or_default()
    }

    /// Fetches one branch; nothing if it was cancelled.
    pub async fn fetch_branch(&self, remote: &str, branch: &str, progress: &Progress) -> Option<Result<()>> {
        let folder = self.worker.folder();
        self.change(FetchGitBranch { folder, remote: remote.to_owned(), branch: branch.to_owned() }, progress)
            .await
            .unwrap_or_else(|error| Some(Err(error)))
    }

    /// Asks a remote for the commit that a branch of it is at; nothing if it was cancelled.
    pub async fn remote_branch_commit(&self, remote: &str, branch: &str, progress: &Progress) -> Option<Result<Option<String>>> {
        let folder = self.worker.folder();
        self.change(FindGitRemoteCommit { folder, remote: remote.to_owned(), branch: branch.to_owned() }, progress)
            .await
            .unwrap_or_else(|error| Some(Err(error)))
    }

    /// Pushes; nothing if it was cancelled.
    pub async fn push(&self, options: PushOptions, progress: &Progress) -> Option<GitPushed> {
        let folder = self.worker.folder();
        self.change(PushToGit { folder, options }, progress).await.unwrap_or_default()
    }

    /// Does something that can run into local changes.
    pub async fn run_operation(&self, operation: GitOperation, local_changes: GitLocalChanges) -> GitOperationDone {
        let folder = self.worker.folder();
        self.change(RunGitOperation { folder, operation, local_changes }, &Progress::default())
            .await
            .unwrap_or_else(|error| GitOperationDone::failed(error))
    }

    /// Fetches and updates the current branch from its upstream, or from another branch.
    pub async fn update(
        &self,
        method: GitUpdateMethod,
        tags: FetchTagsMode,
        upstream: Option<GitRemoteBranch>,
        saved_as: &str,
    ) -> GitUpdate {
        let folder = self.worker.folder();
        self.change(UpdateFromGit { folder, method, tags, upstream, saved_as: saved_as.to_owned() }, &Progress::default())
            .await
            .unwrap_or_else(|error| GitUpdate::failed(error))
    }

    /// Merges something into the current branch.
    pub async fn merge(&self, merged: GitMerged, options: Vec<GitMergeOption>) -> GitMerge {
        let folder = self.worker.folder();
        self.change(MergeInGit { folder, merged, options }, &Progress::default()).await.unwrap_or_else(|error| GitMerge::failed(error))
    }

    /// Starts a rebase or goes on with one. Local changes are stashed before it and come back once it is done, however many steps that takes.
    pub async fn run_rebase(&self, step: GitRebaseStep) -> GitRebase {
        let folder = self.worker.folder();
        self.change(RebaseGit { folder, step }, &Progress::default()).await.unwrap_or_else(|error| GitRebase::failed(error))
    }

    /// Aborts the merge, rebase, cherry-pick or revert that is under way.
    pub async fn abort(&self, state: RepositoryState) -> Result<GitStashedChanges> {
        let folder = self.worker.folder();
        self.change(AbortGitOperation { folder, state }, &Progress::default()).await?
    }

    /// Applies commits one after another until one fails, and names them in the messages of the new ones if they were pushed and that is asked for.
    pub async fn cherry_pick(&self, commits: &[String], mark_published: bool) -> GitAppliedCommits {
        let folder = self.worker.folder();
        self.change(CherryPickGitCommits { folder, commits: commits.to_vec(), mark_published }, &Progress::default())
            .await
            .unwrap_or_else(|error| GitAppliedCommits::failed(error))
    }

    /// Reverts commits one after another until one fails.
    pub async fn revert_commits(&self, commits: &[String]) -> GitAppliedCommits {
        let folder = self.worker.folder();
        self.change(RevertGitCommits { folder, commits: commits.to_vec() }, &Progress::default())
            .await
            .unwrap_or_else(|error| GitAppliedCommits::failed(error))
    }

    /// The commits after another one up to the current one, the oldest first, or all of them.
    pub async fn commits_after(&self, base: Option<&str>) -> Result<Vec<String>> {
        let folder = self.worker.folder();
        self.read(ListGitCommitsAfter { folder, base: base.map(str::to_owned) }).await
    }

    /// What an interactive rebase starts with.
    pub async fn commits_to_rebase(&self, base: Option<&str>) -> Result<GitCommitsToRebase> {
        let folder = self.worker.folder();
        self.read(ReadGitCommitsToRebase { folder, base: base.map(str::to_owned) }).await
    }

    /// Makes the commits after another one anew without touching the files; nothing if that takes a rebase.
    pub async fn rewrite(&self, base: Option<&str>, entries: &[RebaseEntry]) -> Result<Option<Rewritten>> {
        let folder = self.worker.folder();
        self.change(RewriteGitCommits { folder, base: base.map(str::to_owned), entries: entries.to_vec() }, &Progress::default()).await?
    }

    /// Gives a commit another message.
    pub async fn reword(&self, commit: &str, message: &str) -> Result<Rewritten> {
        let folder = self.worker.folder();
        self.change(RewordGitCommit { folder, commit: commit.to_owned(), message: message.to_owned() }, &Progress::default()).await?
    }

    /// Puts the branches back to where they were before commits were rewritten.
    pub async fn undo_rewriting(&self, rewritten: &Rewritten) -> Result<()> {
        let folder = self.worker.folder();
        self.change(UndoGitRewriting { folder, rewritten: rewritten.clone() }, &Progress::default()).await?
    }

    /// Whether merge commits that a branch has beyond another one had conflicts, which a rebase would bring up again.
    pub async fn has_merges_with_conflicts(&self, base: &str, current: &str) -> bool {
        let folder = self.worker.folder();
        self.ask(CheckGitMergeConflicts { folder, base: base.to_owned(), current: current.to_owned() }).await
    }

    pub async fn state(&self) -> RepositoryState {
        self.head_state().await.state
    }

    /// The remote branches that contain a commit.
    pub async fn remote_branches_with(&self, hash: &str) -> Vec<String> {
        let folder = self.worker.folder();
        self.ask(FindGitRemoteBranches { folder, hash: hash.to_owned() }).await
    }

    /// What came to a branch that moved from one commit to another; nothing without commits.
    pub async fn received(&self, start: &str, end: &str, paths: &[String]) -> Option<GitReceivedCommits> {
        let folder = self.worker.folder();
        self.ask(ReadGitReceivedCommits { folder, start: start.to_owned(), end: end.to_owned(), paths: paths.to_vec() }).await
    }
}
