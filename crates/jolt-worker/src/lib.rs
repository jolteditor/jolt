//! The side of Jolt that is where a project is: it has the project's files and runs its programs, and answers the requests of
//! `jolt-protocol`. For a local project it runs in Jolt.

mod disk_usage;
mod file_state;
mod git;
mod git_log;
mod repositories;
mod unsaved;
mod worktrees;

use std::sync::Arc;

use futures::future::BoxFuture;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use jolt_git::{
    BlameLine, Change, CheckedOut, Commit, CommitDetails, CommitHash, Error, FileRevision, FolderEntry, Pending, Progress, Ref, Signature,
    StagedFile, StashInfo, Status,
};
use jolt_protocol::{
    AddGitWorktree, AddedGitWorktree, AnnotateGitFile, Answers, ChangeGitLogView, ChangedGitLogView, CheckGitIgnored,
    CheckGitLinearHistory, CheckGitRemote, CheckGitTracked, CompareGitRevisions, CountGitCommits, CountGitDivergence, DeleteGitWorktree,
    DeleteUnchangedGitWorktree, FindGitCommits, FindGitCommittedPath, FindGitLastRevision, FindGitLogCommit, FindGitLogFragment,
    FindGitMergeBase, FindGitRemoteBranches, FindGitRepositories, FindGitRoots, FollowGitLogRows, GitChanges, GitFileHistory, GitFileState,
    GitHead, GitInfo, GitLogRows, GitLogState, GitLogView, GitOrigin, GitRefs, GitRepository, GitRepositoryAtHome, GitWorktreeDeletion,
    GitWorktreeLoss, HashGitContent, ListGitFolder, ListGitIgnoredPaths, ListGitRefs, ListGitRemotes, ListGitStashes, ListGitTrackedFiles,
    ListGitUnmergedBranches, ListGitUntrackedFiles, MeasureGitWorktree, Pipe, ReadGitChanges, ReadGitChangesToParents, ReadGitCheckedOut,
    ReadGitCommit, ReadGitCommitChanges, ReadGitCommitDetails, ReadGitCommitMessages, ReadGitCommitSubjects, ReadGitCommits,
    ReadGitCommitsBetween, ReadGitContainingBranches, ReadGitCurrentBranches, ReadGitFileContent, ReadGitFileHistory, ReadGitFileModes,
    ReadGitFileRevisions, ReadGitFileState, ReadGitHead, ReadGitInfo, ReadGitLastMessage, ReadGitLogHashes, ReadGitLogRows,
    ReadGitLogUsers, ReadGitOrigin, ReadGitOutgoingCommits, ReadGitPending, ReadGitRefs, ReadGitRepositories, ReadGitSignatures,
    ReadGitStagedFile, ReadGitStatus, ReadGitWorktreeLoss, ReadGitWorktreePending, RefreshGitLog, ResolveGitRevision, ShowGitLog, Updates,
    WatchGitLog, WorkerPath,
};
use jolt_vcs_log::{CommitPlace, HistoryError, KeptRows, NotLinear};

/// A path as this computer has it. One of another system is none here.
fn path_buf(path: &WorkerPath) -> PathBuf {
    path.to_path_buf().unwrap_or_default()
}

fn path_bufs(paths: &[WorkerPath]) -> Vec<PathBuf> {
    paths.iter().map(path_buf).collect()
}

/// Answers requests until the connection ends, as `jolt_protocol::serve` does.
pub async fn serve(pipe: Pipe, spawn: impl Fn(BoxFuture<'static, ()>)) {
    jolt_protocol::serve(pipe, Arc::new(Worker::default()), spawn).await;
}

#[derive(Default)]
struct Worker {
    git_logs: git_log::GitLogs,
}

#[allow(non_snake_case)]
impl Answers for Worker {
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

    fn CheckGitIgnored(&self, request: CheckGitIgnored, _: &Progress) -> bool {
        let Some(repository) = git::repository(&request.folder) else { return bool::default() };
        repository.is_ignored(&path_buf(&request.path))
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

    fn ListGitUntrackedFiles(&self, request: ListGitUntrackedFiles, _: &Progress) -> Result<HashSet<PathBuf>, Error> {
        let repository = git::changeable(&request.folder)?;
        repository.untracked_files(&path_bufs(&request.paths))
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

    fn FindGitMergeBase(&self, request: FindGitMergeBase, _: &Progress) -> Option<String> {
        let repository = git::repository(&request.folder)?;
        repository.merge_base(&request.a, &request.b)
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
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_git::{FileStatus, RepositoryState};
    use jolt_protocol::{Client, GitChangesByKind, GitRepositoryStatus, GitWorktreeOf, MachinePath, pipe};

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
        let (client, read_answers) = Client::new(here);
        let worker = std::thread::spawn(|| block_on(serve(there, |task| _ = std::thread::spawn(|| block_on(task)))));
        let answers = std::thread::spawn(|| block_on(read_answers));
        test(&client, &root);
        // Both end with the last client.
        drop(client);
        worker.join().unwrap();
        answers.join().unwrap();
    }

    pub(crate) fn on_worker(path: &Path) -> WorkerPath {
        MachinePath::local(path).on_machine().clone()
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
