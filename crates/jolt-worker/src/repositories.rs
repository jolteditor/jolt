//! What the files of repositories tell, for projects that may be closed or not trusted, and the repositories on this computer.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jolt_git::{LinkedWorktree, Pending, Progress};
use jolt_protocol::{Origin, ReadWorktreePending, Repository, RepositoryAtHome, WorkerPath, Worktree, WorktreeOf};

use crate::{disk_usage, git};

/// The repository that `folder` is in. Git runs `with_commits` if the folder is trusted.
pub(crate) fn read(folder: &WorkerPath, with_commits: bool) -> Option<Repository> {
    let folder = folder.to_path_buf()?;
    let repository = jolt_git::Repository::locate(&folder)?;
    let all = repository.worktrees();
    let commits = with_commits.then(|| jolt_git::Repository::discover(&folder)).flatten().map(|repository| {
        repository.worktree_commits(&all).unwrap_or_else(|error| {
            log::warn!("cannot read the commits of worktrees: {error}");
            Default::default()
        })
    });
    let commits = commits.unwrap_or_default();
    let worktree = |worktree: jolt_git::Worktree| {
        let commit = commits.last.get(&worktree.path);
        let there = jolt_git::Repository::locate(&worktree.path).filter(|there| there.root() == worktree.path);
        Worktree {
            folder: WorkerPath::of_this_computer(&worktree.path),
            branch: worktree.branch,
            detached_hash: worktree.detached_at,
            is_main: worktree.is_main,
            is_locked: worktree.is_locked,
            is_there: there.is_some(),
            message: commit.map(|commit| commit.subject.clone()).or_else(|| there.as_ref()?.last_committed()),
            last_used: there.and_then(|there| there.last_used()),
            is_merged: commit.is_some_and(|commit| commit.is_merged),
        }
    };
    Some(Repository {
        root: WorkerPath::of_this_computer(repository.root()),
        branch: repository.current_branch(),
        is_worktree: LinkedWorktree::at(repository.root()).is_some(),
        has_commits: repository.has_commits(),
        shared: WorkerPath::of_this_computer(&repository.shared_dir()),
        worktrees: all.into_iter().map(worktree).collect(),
        main_branch: commits.main,
    })
}

/// Another worktree in `folder`, if the repository knows it.
fn worktree_in(repository: &jolt_git::Repository, folder: &WorkerPath) -> Option<jolt_git::Worktree> {
    let folder = folder.to_path_buf()?;
    repository.worktrees().into_iter().find(|worktree| worktree.path == folder)
}

pub(crate) fn pending(request: &ReadWorktreePending) -> Option<Pending> {
    let repository = git::repository(&request.folder)?;
    let worktree = worktree_in(&repository, &request.worktree)?;
    repository.pending_in(&worktree, jolt_git::is_trusted(&worktree.path)).ok()
}

pub(crate) fn size(folder: &WorkerPath, progress: &Progress) -> Option<u64> {
    let folder = folder.to_path_buf()?;
    let others = jolt_git::Repository::locate(&folder).map(|repository| repository.worktrees_inside(&folder)).unwrap_or_default();
    disk_usage::size_of(&folder, &others, progress)
}

pub(crate) fn origin(folder: &WorkerPath) -> Origin {
    let Some(folder) = folder.to_path_buf() else { return Origin::default() };
    let repository = jolt_git::Repository::locate(&folder);
    let worktree_of = LinkedWorktree::at(&folder).map(|worktree| WorktreeOf {
        main: worktree.main_folder().as_deref().map(WorkerPath::of_this_computer),
        shared: worktree.shared.as_deref().map(WorkerPath::of_this_computer),
    });
    Origin {
        branch: repository.as_ref().and_then(|repository| repository.current_branch()),
        remote: repository.and_then(|repository| repository.written_remote()),
        worktree_of,
    }
}

/// How far below the home folder to look.
const DEPTH: usize = 4;
/// How long to look at most: what is found by then has to do.
const TIME: Duration = Duration::from_secs(5);
/// How many to list.
const MOST: usize = 50;

/// macOS asks the user before a program may look into the first three. The others have no projects either.
const SKIPPED_AT_HOME: [&str; 9] =
    ["Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public", "Applications"];
/// What tools fill with folders.
const SKIPPED: [&str; 6] = ["node_modules", "target", "vendor", "build", "dist", "venv"];

/// The repositories below `home`, the last changed first. It takes a while.
pub(crate) fn find(home: &Path) -> Vec<RepositoryAtHome> {
    let end = Instant::now() + TIME;
    let mut found = Vec::new();
    // Level by level, so that the near ones are there if the time isn't enough.
    let mut level = vec![home.to_owned()];
    for depth in 0..DEPTH {
        let mut next = Vec::new();
        for folder in &level {
            if Instant::now() > end {
                log::info!("not all folders were searched for repositories");
                break;
            }
            let Ok(entries) = std::fs::read_dir(folder) else { continue };
            for entry in entries.flatten() {
                // Links could lead anywhere, also back.
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || is_skipped(&entry.file_name().to_string_lossy(), depth == 0) {
                    continue;
                }
                match repository_at(entry.path()) {
                    Ok(repository) => found.push(repository),
                    Err(folder) => next.push(folder),
                }
            }
        }
        level = next;
    }
    found.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.folder.cmp(&b.folder)));
    found.truncate(MOST);
    found
}

fn is_skipped(name: &str, at_home: bool) -> bool {
    let documents = cfg!(any(target_os = "macos", target_os = "windows"));
    name.starts_with('.') || SKIPPED.contains(&name) || (at_home && documents && SKIPPED_AT_HOME.contains(&name))
}

/// The repository in `folder`, or the folder again.
fn repository_at(folder: PathBuf) -> Result<RepositoryAtHome, PathBuf> {
    if !folder.join(".git").exists() {
        return Err(folder);
    }
    let Some(repository) = jolt_git::Repository::locate(&folder) else { return Err(folder) };
    Ok(RepositoryAtHome {
        branch: repository.current_branch(),
        last_used: repository.last_used(),
        folder: WorkerPath::of_this_computer(&folder),
    })
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    #[test]
    fn repositories_are_found_below_the_home_folder() {
        let home = tempfile::tempdir().expect("a folder");
        let repository = |path: &str, branch: &str, changed: u64| {
            let git = home.path().join(path).join(".git");
            std::fs::create_dir_all(&git).expect("a folder");
            let head = std::fs::File::create(git.join("HEAD")).expect("a file");
            std::io::Write::write_all(&mut &head, format!("ref: refs/heads/{branch}\n").as_bytes()).expect("it is written");
            head.set_modified(UNIX_EPOCH + Duration::from_secs(changed)).expect("the time is set");
        };
        repository("Projects/older", "main", 1_000);
        repository("Projects/newer", "a/b", 2_000);
        repository("one", "main", 1_500);
        for skipped in ["Projects/newer/inner", "node_modules/package", ".cache/clone", "a/b/c/d/too-deep"] {
            repository(skipped, "main", 3_000);
        }
        std::fs::create_dir_all(home.path().join("Projects/no repository")).expect("a folder");
        let found = find(home.path());
        let found: Vec<_> = found
            .iter()
            .map(|found| {
                let folder = found.folder.to_path_buf().expect("a path of this computer");
                let folder = folder.strip_prefix(home.path()).expect("it is in there").to_owned();
                (folder, found.branch.as_deref(), found.last_used.expect("a time"))
            })
            .collect();
        let expected = [("Projects/newer", "a/b", 2_000), ("one", "main", 1_500), ("Projects/older", "main", 1_000)];
        let expected = expected.map(|(path, branch, used)| (PathBuf::from(path), Some(branch), UNIX_EPOCH + Duration::from_secs(used)));
        assert_eq!(found, expected);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn folders_that_the_system_guards_are_left_alone() {
        assert!(is_skipped("Documents", true) && !is_skipped("Documents", false));
    }
}
