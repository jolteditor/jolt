//! The repositories of the projects as the user interface has them: their operations are requests to the project's worker.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::App;
use jolt_git::{
    BlameLine, BlameOptions, Change, Commit, CommitDetails, Error, FileRevision, FolderEntry, Ref, Result, Signature, StagedFile,
    StashInfo, Status,
};
use jolt_protocol::{
    AnnotateGitFile, Ask, CheckGitRemote, CheckGitTracked, CompareGitRevisions, CountGitCommits, CountGitDivergence, FindGitCommits,
    FindGitCommittedPath, FindGitLastRevision, FindGitMergeBase, GitHead, GitInfo, HashGitContent, ListGitFolder, ListGitRefs,
    ListGitRemotes, ListGitStashes, ListGitUnmergedBranches, ReadGitChangesToParents, ReadGitCommit, ReadGitCommitChanges,
    ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommitsBetween, ReadGitFileContent, ReadGitFileModes,
    ReadGitFileRevisions, ReadGitHead, ReadGitInfo, ReadGitLastMessage, ReadGitOutgoingCommits, ReadGitSignatures, ReadGitStagedFile,
    ReadGitStatus, ResolveGitRevision, WorkerPath,
};

use crate::workers::{self, ProjectWorker};

/// A repository of a project. Its worker does what this is asked for. There is none in a project that isn't trusted.
#[derive(Clone)]
pub(crate) struct Repository {
    worker: ProjectWorker,
    here: jolt_git::Repository,
}

impl PartialEq for Repository {
    fn eq(&self, other: &Self) -> bool {
        self.here == other.here
    }
}

impl std::fmt::Debug for Repository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Repository").field(&self.root()).finish()
    }
}

impl Repository {
    /// The repository that a file or folder is in. This is the one place where the user interface looks for one on the disk.
    pub fn discover(path: &Path, cx: &mut App) -> Option<Self> {
        let here = jolt_git::Repository::discover(path)?;
        Some(Self { worker: workers::of_project(here.root(), cx), here })
    }

    pub fn root(&self) -> &Path {
        self.here.root()
    }

    /// For what isn't a request yet: git started by the user interface.
    pub fn here(&self) -> &jolt_git::Repository {
        &self.here
    }

    /// A path in full for the worker. It may be given from the repository's root.
    fn at(&self, path: &Path) -> WorkerPath {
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
    pub async fn file_content(&self, revision: &str, path: &Path) -> Result<Vec<u8>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileContent { folder, revision: revision.to_owned(), path: self.at(path) }).await
    }

    /// What the index has of a file, if it has it and without conflicts.
    pub async fn staged_file(&self, path: &Path) -> Result<Option<StagedFile>> {
        let folder = self.worker.folder();
        self.read(ReadGitStagedFile { folder, path: self.at(path) }).await
    }

    /// The path that a file has in the last commit, from the repository's root: its old one if it was renamed since.
    pub async fn last_commit_path(&self, path: &Path) -> PathBuf {
        let folder = self.worker.folder();
        self.ask(FindGitCommittedPath { folder, path: self.at(path) }).await
    }

    /// The last commit that changed a file.
    pub async fn last_revision(&self, path: &Path) -> Option<String> {
        let folder = self.worker.folder();
        self.ask(FindGitLastRevision { folder, path: self.at(path) }).await
    }

    /// Whether git tracks a file.
    pub async fn is_tracked(&self, path: &Path) -> bool {
        let folder = self.worker.folder();
        self.ask(CheckGitTracked { folder, path: self.at(path) }).await
    }

    /// The modes that files have at a revision, as the index writes them: `100755` for one that can be run, `120000` for a link.
    pub async fn file_modes(&self, revision: &str, paths: &[PathBuf]) -> Result<HashMap<PathBuf, String>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileModes { folder, revision: revision.to_owned(), paths: paths.iter().map(|path| self.at(path)).collect() }).await
    }

    /// The hash that git has for a file with a content.
    pub async fn blob_hash(&self, content: &[u8]) -> Result<String> {
        let folder = self.worker.folder();
        self.read(HashGitContent { folder, content: content.to_vec() }).await
    }

    /// What a folder holds at a revision.
    pub async fn list_folder(&self, revision: &str, at: &Path) -> Result<Vec<FolderEntry>> {
        let folder = self.worker.folder();
        self.read(ListGitFolder { folder, revision: revision.to_owned(), at: self.at(at) }).await
    }

    /// Which commit each line of a file comes from, as the file is in a revision, or in the last commit without one.
    pub async fn blame(&self, path: &Path, revision: Option<&str>, options: BlameOptions) -> Result<Vec<Option<BlameLine>>> {
        let folder = self.worker.folder();
        self.read(AnnotateGitFile { folder, path: self.at(path), revision: revision.map(str::to_owned), options }).await
    }

    /// The commits that changed the file at a path in a revision, the newest first, also under its older names.
    pub async fn file_history(&self, path: &Path, revision: &str) -> Result<Vec<FileRevision>> {
        let folder = self.worker.folder();
        self.read(ReadGitFileRevisions { folder, path: path.to_owned(), revision: revision.to_owned() }).await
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

    /// The last commit that two revisions have in common.
    pub async fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        let folder = self.worker.folder();
        self.ask(FindGitMergeBase { folder, a: a.to_owned(), b: b.to_owned() }).await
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
}
