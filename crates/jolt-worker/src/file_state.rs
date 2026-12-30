//! What git has of a file, for the actions on it.

use std::path::{Path, PathBuf};
use std::thread;

use jolt_git::{FileStatus, Repository, StatusRecord, with_slashes};
use jolt_protocol::{FileInGitRepository, GitFileState, GitRepositoryStatus, ReadGitFileState, WorkerPath};

/// The whole work tree, as a path from its root.
const ALL: &str = ".";

pub(crate) fn read(request: &ReadGitFileState) -> GitFileState {
    let Some(path) = request.path.to_path_buf() else { return GitFileState::default() };
    let is_folder = path.is_dir();
    let known = request.known.as_ref().and_then(WorkerPath::to_path_buf);
    GitFileState {
        is_folder,
        in_repository: Repository::discover(&path).map(|repository| in_repository(&repository, &path, is_folder, known)),
    }
}

/// Git is asked for all at the same time, since a menu waits for it.
fn in_repository(repository: &Repository, file: &Path, is_folder: bool, known: Option<PathBuf>) -> FileInGitRepository {
    let path = file.strip_prefix(repository.root()).map(Path::to_path_buf).unwrap_or_default();
    let is_root = path.as_os_str().is_empty();
    let status_of = |path: &Path| repository.status_of(path).unwrap_or_default();
    let is_known = known.is_some_and(|known| known == repository.root());
    thread::scope(|scope| {
        let own = (!is_root).then(|| scope.spawn(|| status_of(&path)));
        let is_tracked = (!is_folder).then(|| scope.spawn(|| repository.is_tracked(&path)));
        let is_ignored = (!is_root).then(|| scope.spawn(|| repository.is_ignored(&path)));
        let has_commits = (!is_known).then(|| scope.spawn(|| repository.head().is_some()));
        let mut all = (is_root || !is_known).then(|| status_of(Path::new(ALL)));
        let done = |asked: Option<thread::ScopedJoinHandle<'_, bool>>| asked.is_some_and(|asked| asked.join().unwrap_or_default());

        let mut records = match own {
            Some(own) => own.join().unwrap_or_default(),
            None => all.clone().unwrap_or_default(),
        };
        // Asked for a renamed file alone, git has it as added.
        if let [record] = records.as_mut_slice()
            && !is_folder
            && record.staged_status() == Some(FileStatus::Added)
            && let Some(renamed) = all
                .get_or_insert_with(|| status_of(Path::new(ALL)))
                .iter()
                .find(|other| other.orig_path.is_some() && other.path == record.path)
        {
            *record = renamed.clone();
        }
        let is_changed = |record: &StatusRecord| !record.is_untracked() && !record.is_ignored();
        FileInGitRepository {
            root: WorkerPath::of_this_computer(repository.root()),
            is_tracked: is_folder || done(is_tracked),
            is_untracked: !is_folder && records.iter().any(StatusRecord::is_untracked),
            is_ignored: done(is_ignored),
            is_conflicted: records.iter().any(StatusRecord::is_conflicted),
            statuses: records.iter().filter_map(|record| record.unstaged_status().or(record.staged_status())).collect(),
            repository: all.filter(|_| !is_known).map(|all| GitRepositoryStatus {
                state: repository.state(),
                has_changes: all.iter().any(is_changed),
                has_conflicts: all.iter().any(StatusRecord::is_conflicted),
                has_stashes: repository.has_stashes(),
                has_commits: done(has_commits),
                has_remotes: repository.has_remotes(),
            }),
            path: if cfg!(windows) { with_slashes(&path).into() } else { path.clone() },
        }
    })
}
