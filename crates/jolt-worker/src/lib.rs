//! The side of Jolt that is where a project is: it has the project's files and runs its programs, and answers the requests of
//! `jolt-protocol`. For a local project it runs in Jolt.

mod disk_usage;
mod git;
mod repositories;
mod unsaved;

use std::sync::Arc;

use futures::future::BoxFuture;
use jolt_git::{CheckedOut, Pending, Progress};
use jolt_protocol::{
    Answers, Changes, FindRepositories, MeasureWorktree, Origin, Pipe, ReadBranches, ReadChanges, ReadCheckedOut, ReadOrigin, ReadPending,
    ReadRepositories, ReadWorktreePending, Repository, RepositoryAtHome,
};

/// Answers requests until the connection ends, as `jolt_protocol::serve` does.
pub async fn serve(pipe: Pipe, spawn: impl Fn(BoxFuture<'static, ()>)) {
    jolt_protocol::serve(pipe, Arc::new(Worker), spawn).await;
}

struct Worker;

#[allow(non_snake_case)]
impl Answers for Worker {
    fn ReadCheckedOut(&self, request: ReadCheckedOut, _: &Progress) -> Option<CheckedOut> {
        Some(git::repository(&request.folder)?.checked_out())
    }

    fn ReadChanges(&self, request: ReadChanges, _: &Progress) -> Option<Changes> {
        git::changes(request)
    }

    fn ReadBranches(&self, request: ReadBranches, _: &Progress) -> Vec<Option<String>> {
        request.folders.iter().map(git::branch).collect()
    }

    fn ReadPending(&self, request: ReadPending, _: &Progress) -> Option<Pending> {
        git::repository(&request.folder)?.pending().ok()
    }

    fn ReadRepositories(&self, request: ReadRepositories, _: &Progress) -> Vec<Option<Repository>> {
        request.folders.iter().map(|folder| repositories::read(folder, request.with_commits)).collect()
    }

    fn ReadOrigin(&self, request: ReadOrigin, _: &Progress) -> Origin {
        repositories::origin(&request.folder)
    }

    fn FindRepositories(&self, _: FindRepositories, _: &Progress) -> Vec<RepositoryAtHome> {
        std::env::home_dir().map(|home| repositories::find(&home)).unwrap_or_default()
    }

    fn ReadWorktreePending(&self, request: ReadWorktreePending, _: &Progress) -> Option<Pending> {
        repositories::pending(&request)
    }

    fn MeasureWorktree(&self, request: MeasureWorktree, progress: &Progress) -> Option<u64> {
        repositories::size(&request.folder, progress)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_git::RepositoryState;
    use jolt_protocol::{ChangesByKind, Client, MachinePath, WorkerPath, WorktreeOf, pipe};

    use super::*;

    /// Asks a worker with a repository in which `edited` and `typed` are committed.
    fn with_worker(test: impl FnOnce(&Client, &Path)) {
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

    fn on_worker(path: &Path) -> WorkerPath {
        MachinePath::local(path).on_machine().clone()
    }

    #[test]
    fn reads_what_is_checked_out() {
        with_worker(|client, root| {
            let checked_out = block_on(client.ask(ReadCheckedOut { folder: on_worker(root) })).unwrap().unwrap();
            assert_eq!((checked_out.state, checked_out.branch.as_deref()), (RepositoryState::Normal, Some("main")));
            assert!(client.supports::<ReadCheckedOut>());
            assert_eq!(block_on(client.ask(ReadCheckedOut { folder: on_worker(Path::new("/")) })), Ok(None));
        });
    }

    #[test]
    fn reads_what_lists_of_projects_show() {
        with_worker(|client, root| {
            let folders = vec![on_worker(Path::new("/")), on_worker(root)];
            assert_eq!(block_on(client.ask(ReadBranches { folders })), Ok(vec![None, Some("main".into())]));
            std::fs::write(root.join("edited"), "other text").unwrap();
            let pending = block_on(client.ask(ReadPending { folder: on_worker(root) })).unwrap();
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
                let mut read = block_on(client.ask(ReadRepositories { folders: vec![on_worker(folder)], with_commits })).unwrap();
                read.pop().unwrap()
            };
            assert_eq!(read(Path::new("/"), true), None);
            for with_commits in [false, true] {
                let repository = read(root, with_commits).unwrap();
                assert_eq!((repository.root, repository.branch.as_deref()), (on_worker(root), Some("main")));
                assert!(repository.has_commits && !repository.is_worktree);
                assert_eq!(repository.main_branch.as_deref(), with_commits.then_some("main"));
                let told =
                    |worktree: &jolt_protocol::Worktree| (worktree.folder.clone(), worktree.branch.clone().unwrap(), worktree.is_main);
                let expected = [(on_worker(root), "main".into(), true), (on_worker(&side), "side".into(), false)];
                assert_eq!(repository.worktrees.iter().map(told).collect::<Vec<_>>(), expected);
                assert_eq!(repository.worktrees[1].is_merged, with_commits);
                assert_eq!(repository.worktrees[0].message.as_deref(), Some("first"));
            }
            assert!(read(&side, false).unwrap().is_worktree);

            let pending = |worktree| block_on(client.ask(ReadWorktreePending { folder: on_worker(root), worktree })).unwrap();
            assert_eq!(pending(on_worker(&side)), Some(Pending { changed: 1, to_push: 0 }));
            assert_eq!(pending(on_worker(beside.path())), None);
            assert!(block_on(client.ask(MeasureWorktree { folder: on_worker(&side) })).unwrap().unwrap() >= 300_000);

            let origin = |folder| block_on(client.ask(ReadOrigin { folder: on_worker(folder) })).unwrap();
            assert_eq!(origin(root), Origin { branch: Some("main".into()), ..Origin::default() });
            let worktree_of = WorktreeOf { shared: Some(on_worker(&root.join(".git"))), main: Some(on_worker(root)) };
            assert_eq!(origin(&side).worktree_of, Some(worktree_of));
        });
    }

    #[test]
    fn reads_changes_with_those_of_the_editor() {
        with_worker(|client, root| {
            std::fs::write(root.join("edited"), "other text").unwrap();
            std::fs::write(root.join("new"), "text").unwrap();
            let folder = on_worker(root);
            let request =
                ReadChanges { folder, by_stage: false, unsaved: vec![on_worker(&root.join("typed"))], unsaved_staged: Vec::new() };
            let read = block_on(client.ask(request.clone())).unwrap().unwrap();
            let Ok(ChangesByKind::Status(status)) = read.changes else { panic!("{read:?}") };
            assert_eq!(status.changes.iter().map(|change| change.path.to_str().unwrap()).collect::<Vec<_>>(), ["edited", "typed"]);
            assert_eq!(status.unversioned, [Path::new("new")]);
            let read = block_on(client.ask(ReadChanges { by_stage: true, ..request })).unwrap().unwrap();
            let Ok(ChangesByKind::Records(records)) = read.changes else { panic!("{read:?}") };
            assert_eq!(records.len(), 3);
        });
    }
}
