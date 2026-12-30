//! The side of Jolt that is where a project is: it has the project's files and runs its programs, and answers the requests of
//! `jolt-protocol`. For a local project it runs in Jolt.

mod git;
mod unsaved;

use std::sync::Arc;

use futures::future::BoxFuture;
use jolt_protocol::{Answers, Branches, Changes, Pipe, ReadBranches, ReadChanges, ReadCheckedOut, ReadPending};

/// Answers requests until the connection ends, as `jolt_protocol::serve` does.
pub async fn serve(pipe: Pipe, spawn: impl Fn(BoxFuture<'static, ()>)) {
    jolt_protocol::serve(pipe, Arc::new(Worker), spawn).await;
}

struct Worker;

#[allow(non_snake_case)]
impl Answers for Worker {
    fn ReadCheckedOut(&self, request: ReadCheckedOut) -> Option<jolt_git::CheckedOut> {
        Some(git::repository(&request.folder)?.checked_out())
    }

    fn ReadChanges(&self, request: ReadChanges) -> Option<Changes> {
        git::changes(request)
    }

    fn ReadBranches(&self, request: ReadBranches) -> Branches {
        Branches(request.folders.iter().map(git::branch).collect())
    }

    fn ReadPending(&self, request: ReadPending) -> Option<jolt_git::Pending> {
        git::repository(&request.folder)?.pending().ok()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use futures::executor::block_on;
    use jolt_git::RepositoryState;
    use jolt_protocol::{ChangesByKind, Client, MachinePath, WorkerPath, pipe};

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
            assert_eq!(block_on(client.ask(ReadBranches { folders })), Ok(Branches(vec![None, Some("main".into())])));
            std::fs::write(root.join("edited"), "other text").unwrap();
            let pending = block_on(client.ask(ReadPending { folder: on_worker(root) })).unwrap();
            assert_eq!(pending, Some(jolt_git::Pending { changed: 1, to_push: 0 }));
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
