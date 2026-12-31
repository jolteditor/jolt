// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/configuration-store-impl/src/SaveAndSyncHandlerImpl.kt (when changes count)
// - plugins/git4idea/backend/src/repo/GitRepositoryUpdater.kt (Git's own files)

//! What other programs, and Jolt itself, change in a project's folder, as the operating system reports it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use jolt_protocol::{DiskChange, DiskChangeKind, DiskChanges, WorkerPath};
use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::watched_folders::WatchedFolders;

/// The refresh requests' `debounce`: how long nothing must change before what did is told.
const QUIET: Duration = Duration::from_millis(300);
/// The longest wait while files keep changing.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

enum Event {
    /// With whether the path may be new.
    Seen(PathBuf, bool),
    /// Somebody doesn't want to know any more.
    LookWhoWatches,
    /// Folders are shown, which may be left out otherwise.
    Shown(Vec<PathBuf>),
}

/// Has the thread that watches a folder look whether anybody still does.
#[derive(Clone)]
pub struct Watching(Sender<Event>);

impl Watching {
    pub fn nothing() -> Self {
        Self(channel().0)
    }

    pub fn look_who_watches(&self) {
        // It may have ended.
        drop(self.0.send(Event::LookWhoWatches));
    }

    /// Tells changes in these folders too, if they are excluded.
    pub fn show(&self, folders: Vec<PathBuf>) {
        drop(self.0.send(Event::Shown(folders)));
    }
}

/// Which folders of a project aren't watched where each folder takes a watch, unless they are shown.
pub type LeftOut = Box<dyn Fn(&Path) -> bool>;

/// What watches a project.
enum Watched {
    /// The system watches whole trees. The watches end with this.
    Trees {
        _watcher: Option<RecommendedWatcher>,
    },
    Folders(WatchedFolders),
}

/// Watches the project at `root`. `tell` gets what changed, or nothing after [`Watching::look_who_watches`], and says whether
/// anybody still watches. This ends once nobody does. `left_out` gets whether what is excluded may have changed.
pub fn watch(
    root: PathBuf,
    left_out: impl Fn(bool) -> LeftOut + Send + 'static,
    tell: impl Fn(Option<DiskChanges>) -> bool + Send + 'static,
) -> Watching {
    let (sender, events) = channel();
    let seen = sender.clone();
    let run = move || {
        // The events have the folder's real path.
        let real = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let git = GitFolders::of(&real);
        let in_project = |path: &Path| path.strip_prefix(&real).map_or(path.to_owned(), |inside| root.join(inside));
        let without = |left_out: LeftOut| {
            let (git, in_project) = (git.clone(), &in_project);
            move |folder: &Path| match in_git(folder, git.as_ref()) {
                Some((inside, _)) => is_noisy(inside),
                None => left_out(&in_project(folder)),
            }
        };
        let everything = |watched: &mut WatchedFolders| {
            // Starting takes a while, as each folder has a watch.
            let is_left_out = without(left_out(false));
            for tree in std::iter::once(real.as_path()).chain(git.iter().flat_map(|git| git.outside(&real))) {
                watched.add_tree(tree, &is_left_out, &mut |_| {});
            }
        };
        let watcher = watcher(&real, git.clone(), seen);
        let mut watched = if cfg!(target_os = "linux") {
            let mut watched = WatchedFolders::new(&real, watcher.map(|watcher| Box::new(watcher) as _));
            everything(&mut watched);
            Watched::Folders(watched)
        } else {
            let watcher = watcher.and_then(|watcher| trees(watcher, &real, git.as_ref()));
            if let Err(error) = &watcher {
                log::warn!("cannot watch the project's files: {error}");
            }
            Watched::Trees { _watcher: watcher.ok() }
        };
        loop {
            let next_look = if let Watched::Folders(folders) = &watched { folders.next_look() } else { None };
            let event = match next_look {
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            let mut shown = Vec::new();
            let mut seen = match event {
                Ok(Event::Seen(path, is_new)) => batch(path, is_new, &events, &mut shown),
                Ok(Event::LookWhoWatches) => BTreeMap::new(),
                Ok(Event::Shown(folders)) => {
                    shown = folders;
                    BTreeMap::new()
                }
                Err(RecvTimeoutError::Timeout) => match &mut watched {
                    Watched::Folders(folders) => folders.look(),
                    Watched::Trees { .. } => BTreeMap::new(),
                },
                Err(RecvTimeoutError::Disconnected) => break,
            };
            let is_rule = |path: &PathBuf| *path == real || crate::folders::is_rule(&in_project(path), &root);
            // Some changes were lost, or something else is excluded now.
            let has_other_rules = seen.keys().any(is_rule);
            if let Watched::Folders(folders) = &mut watched {
                // The system has the folders' real paths.
                shown.iter().for_each(|folder| _ = std::fs::canonicalize(folder).is_ok_and(|folder| folders.add(&folder)));
                if !seen.is_empty() {
                    let has_other_worktrees = seen.keys().any(|path| git_part(path, git.as_ref()) == Some(GitPart::Worktrees));
                    folders.follow(&mut seen, &without(left_out(has_other_rules || has_other_worktrees)));
                }
            }
            seen.retain(|path, _| git_part(path, git.as_ref()) != Some(GitPart::Noise));
            let changes = changes(seen, &root, &real, git.as_ref());
            // Somebody may have ended watching while the changes were collected.
            if !tell(Some(changes).filter(|changes| !changes.is_empty())) {
                break;
            }
            if let Watched::Folders(folders) = &mut watched
                && has_other_rules
            {
                everything(folders);
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().name("file watcher".into()).spawn(run) {
        log::error!("cannot watch the project's files: {error}");
    }
    Watching(sender)
}

/// What changes from the first event on until nothing does for a moment.
fn batch(path: PathBuf, is_new: bool, events: &Receiver<Event>, shown: &mut Vec<PathBuf>) -> BTreeMap<PathBuf, bool> {
    let mut batch = BTreeMap::from([(path, is_new)]);
    let start = Instant::now();
    let mut quiet_from = start;
    loop {
        let until = (quiet_from + QUIET).min(start + LONGEST_WAIT);
        match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Event::Seen(path, is_new)) => {
                *batch.entry(path).or_default() |= is_new;
                quiet_from = Instant::now();
            }
            Ok(Event::LookWhoWatches) => {}
            Ok(Event::Shown(folders)) => shown.extend(folders),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return batch,
        }
    }
}

/// Where git keeps the files of the repository that the project is in, as the system has the paths (`GitRepositoryFiles`).
#[derive(Clone, Debug)]
struct GitFolders {
    /// Those of what is checked out in the project's folder.
    own: PathBuf,
    /// Those of all worktrees. The same folder but in a worktree beside the repository's own folder.
    shared: PathBuf,
}

impl GitFolders {
    fn of(root: &Path) -> Option<Self> {
        let repository = jolt_git::Repository::locate(root)?;
        let real = |path: &Path| std::fs::canonicalize(path).ok().filter(|path| path.join("HEAD").is_file());
        Some(Self { own: real(repository.git_dir())?, shared: real(&repository.common_dir())? })
    }

    /// Those that aren't in the project's folder.
    fn outside(&self, root: &Path) -> Vec<&Path> {
        let shared = Some(self.shared.as_path());
        let own = Some(self.own.as_path()).filter(|own| !own.starts_with(&self.shared));
        shared.into_iter().chain(own).filter(|folder| !folder.starts_with(root)).collect()
    }
}

/// What a file in a folder of git says something about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GitPart {
    /// What is staged.
    Index,
    /// The branches, or what is checked out in the project's folder.
    Repository,
    /// The other worktrees.
    Worktrees,
    /// Nothing about the repository's state: git writes these all the time.
    Noise,
}

/// Where in a folder of git `path` is, if it is in one, and whether that is the folder of what is checked out in the project's.
fn in_git<'a>(path: &'a Path, folders: Option<&GitFolders>) -> Option<(&'a Path, bool)> {
    // A worktree's folder is in the shared one.
    let own = folders.and_then(|folders| path.strip_prefix(&folders.own).ok());
    let shared = || folders.and_then(|folders| path.strip_prefix(&folders.shared).ok());
    match own {
        Some(inside) => Some((inside, true)),
        None => shared().map(|inside| (inside, false)).or_else(|| Some((in_git_folder(path)?, true))),
    }
}

/// Whether a folder at `inside` git's has only what says nothing of the repository's state, also in the repositories of submodules.
fn is_noisy(inside: &Path) -> bool {
    let mut names = inside.components().map(|part| part.as_os_str().to_string_lossy());
    // A branch can have any name.
    names.by_ref().take_while(|name| name != "refs").any(|name| matches!(name.as_ref(), "objects" | "logs" | "hooks" | "lfs"))
}

/// What `path` is to git, unless it is one of the project's files.
fn git_part(path: &Path, folders: Option<&GitFolders>) -> Option<GitPart> {
    let (inside, is_own) = in_git(path, folders)?;
    let names: Vec<_> = inside.components().map(|part| part.as_os_str().to_string_lossy()).collect();
    let names: Vec<_> = names.iter().map(|name| name.as_ref()).collect();
    let is_lock = inside.extension().is_some_and(|extension| extension == "lock");
    Some(match names.as_slice() {
        [] => GitPart::Noise,
        ["worktrees", _, rest @ ..] if !matches!(rest, [] | ["HEAD" | "gitdir" | "locked"]) => GitPart::Noise,
        ["worktrees", ..] => GitPart::Worktrees,
        _ if is_lock => GitPart::Noise,
        ["objects" | "logs" | "hooks" | "COMMIT_EDITMSG" | "FETCH_HEAD" | "gc.pid", ..] => GitPart::Noise,
        ["index"] if is_own => GitPart::Index,
        _ if is_own => GitPart::Repository,
        ["refs" | "packed-refs" | "config" | "info", ..] => GitPart::Repository,
        // What the repository's own folder has checked out.
        ["HEAD"] => GitPart::Worktrees,
        _ => GitPart::Noise,
    })
}

fn watcher(root: &Path, git: Option<GitFolders>, seen: Sender<Event>) -> notify::Result<RecommendedWatcher> {
    let folder = root.to_owned();
    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let event = match event {
            Ok(event) => event,
            Err(error) => return log::warn!("while watching the project's files: {error}"),
        };
        if event.need_rescan() {
            // Some were lost: anything may have changed.
            drop(seen.send(Event::Seen(folder.clone(), false)));
        }
        let is_new = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_)));
        if !matches!(event.kind, EventKind::Access(_)) {
            let news = event.paths.into_iter().filter(|path| git_part(path, git.as_ref()) != Some(GitPart::Noise));
            news.for_each(|path| drop(seen.send(Event::Seen(path, is_new))));
        }
    })
}

/// Has the project and git's files watched with all that is in them.
fn trees(mut watcher: RecommendedWatcher, root: &Path, git: Option<&GitFolders>) -> notify::Result<RecommendedWatcher> {
    watcher.watch(root, RecursiveMode::Recursive)?;
    for folder in git.iter().flat_map(|git| git.outside(root)) {
        if let Err(error) = watcher.watch(folder, RecursiveMode::Recursive) {
            log::warn!("cannot watch git's files in {}: {error}", folder.display());
        }
    }
    Ok(watcher)
}

/// The path inside a `.git` folder.
fn in_git_folder(path: &Path) -> Option<&Path> {
    let folder = path.ancestors().find(|path| path.file_name().is_some_and(|name| name == ".git"))?;
    path.strip_prefix(folder).ok()
}

/// What the paths seen are now: what an event says of a path may be long past, or several things at once.
fn changes(batch: BTreeMap<PathBuf, bool>, root: &Path, real: &Path, git: Option<&GitFolders>) -> DiskChanges {
    let mut changes = DiskChanges::default();
    for (path, is_new) in batch {
        if let Some(part) = git_part(&path, git) {
            match part {
                GitPart::Index => changes.git_index = true,
                GitPart::Repository => changes.git_repository = true,
                GitPart::Worktrees => changes.git_worktrees = true,
                GitPart::Noise => {}
            }
            continue;
        }
        let kind = match std::fs::symlink_metadata(&path) {
            Err(_) => DiskChangeKind::Deleted,
            Ok(_) if is_new => DiskChangeKind::Created,
            // A folder changes when what is in it does, which has events of its own.
            Ok(metadata) if metadata.is_dir() && path != real => continue,
            Ok(_) => DiskChangeKind::Changed,
        };
        let path = path
            .strip_prefix(real)
            .map_or(path.clone(), |inside| if inside.as_os_str().is_empty() { root.into() } else { root.join(inside) });
        changes.files.push(DiskChange { path: WorkerPath::of_this_computer(&path), kind, is_excluded: false });
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_hears_of_its_branch() {
        let folder = tempfile::tempdir().expect("a folder");
        let folder = dunce::canonicalize(folder.path()).expect("its path");
        let write = |path: &str, text: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
            std::fs::write(path, text).expect("it is written");
        };
        write("app/.git/HEAD", "ref: refs/heads/main\n");
        write("app/.git/worktrees/side/HEAD", "ref: refs/heads/side\n");
        write("app/.git/worktrees/side/commondir", "../..\n");
        write("side/.git", "gitdir: ../app/.git/worktrees/side\n");
        let (told, heard) = std::sync::mpsc::channel();
        let _watching = watch(
            folder.join("side"),
            |_| Box::new(|_| false),
            move |changes| changes.is_none_or(|changes| told.send(changes.git_repository).is_ok()),
        );
        let start = Instant::now();
        // Watching begins after a while, and what changed just before may still come.
        while !heard.recv_timeout(Duration::from_millis(500)).unwrap_or_default() {
            assert!(start.elapsed() < Duration::from_secs(20), "nothing was told");
            write("app/.git/worktrees/side/HEAD", "ref: refs/heads/other\n");
        }
    }

    #[test]
    fn git_writes_much_that_says_nothing() {
        for noise in ["/p/.git", "/p/.git/objects/ab/cd", "/p/.git/index.lock", "/p/.git/logs/HEAD", "/p/.git/COMMIT_EDITMSG"] {
            assert_eq!(git_part(Path::new(noise), None), Some(GitPart::Noise), "{noise}");
        }
        for news in ["/p/.git/HEAD", "/p/.git/index", "/p/.git/refs/heads/main", "/p/.git/MERGE_HEAD", "/p/Cargo.lock", "/p/.gitignore"] {
            assert_ne!(git_part(Path::new(news), None), Some(GitPart::Noise), "{news}");
        }
    }

    #[test]
    fn git_has_folders_that_say_nothing() {
        for noisy in ["objects", "objects/ab", "logs/refs", "worktrees/a/logs", "modules/lib/objects/ab", "lfs"] {
            assert!(is_noisy(Path::new(noisy)), "{noisy}");
        }
        for news in ["", "refs", "refs/heads/objects", "refs/heads/logs/a", "worktrees/a", "modules/lib", "rebase-merge", "info"] {
            assert!(!is_noisy(Path::new(news)), "{news}");
        }
    }

    #[test]
    fn hears_of_new_folders_and_of_shown_ones() {
        let folder = tempfile::tempdir().expect("a folder");
        let folder = dunce::canonicalize(folder.path()).expect("its path");
        std::fs::create_dir_all(folder.join("target/debug")).expect("it is made");
        std::fs::create_dir_all(folder.join("src")).expect("it is made");
        let (told, heard) = channel();
        let left_out = |_| Box::new(|folder: &Path| folder.ends_with("target")) as LeftOut;
        let watching = watch(folder.clone(), left_out, move |changes| changes.is_none_or(|changes| told.send(changes.files).is_ok()));
        let start = Instant::now();
        // Until `path` was told, which may have been written before the folder was watched.
        let hear = |path: &Path| {
            let is_it = |change: &DiskChange| change.path == WorkerPath::of_this_computer(path);
            for number in 0.. {
                std::fs::write(path, number.to_string()).expect("it is written");
                if heard.recv_timeout(Duration::from_millis(500)).is_ok_and(|files| files.iter().any(is_it)) {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "nothing was told of {}", path.display());
            }
        };
        hear(&folder.join("src/a"));
        // Each file of a new folder is told, also what is there before the folder can be watched.
        std::fs::create_dir_all(folder.join("src/new/er")).expect("it is made");
        std::fs::write(folder.join("src/new/er/b"), "").expect("it is written");
        let mut files = Vec::new();
        while !files.iter().any(|change: &DiskChange| change.path == WorkerPath::of_this_computer(&folder.join("src/new/er/b"))) {
            assert!(start.elapsed() < Duration::from_secs(20), "nothing was told of the new folder: {files:?}");
            files.extend(heard.recv_timeout(Duration::from_secs(1)).unwrap_or_default());
        }
        hear(&folder.join("src/new/er/b"));
        watching.show(vec![folder.join("target/debug")]);
        hear(&folder.join("target/debug/c"));
    }

    #[test]
    fn worktrees_are_told_apart() {
        use GitPart::{Index, Noise, Repository, Worktrees};
        let part = |path: &str, own: &str| {
            let folders = GitFolders { own: own.into(), shared: "/p/.git".into() };
            git_part(Path::new(path), Some(&folders))
        };
        // Each file with what it says in the repository's own folder, and in its worktree `a`.
        for (path, in_main, in_a) in [
            ("/p/.git/HEAD", Repository, Worktrees),
            ("/p/.git/index", Index, Noise),
            ("/p/.git/MERGE_HEAD", Repository, Noise),
            ("/p/.git/refs/heads/main", Repository, Repository),
            ("/p/.git/refs/heads/main.lock", Noise, Noise),
            ("/p/.git/packed-refs", Repository, Repository),
            ("/p/.git/objects/ab/cd", Noise, Noise),
            ("/p/.git/worktrees/a", Worktrees, Noise),
            ("/p/.git/worktrees/a/HEAD", Worktrees, Repository),
            ("/p/.git/worktrees/a/index", Noise, Index),
            ("/p/.git/worktrees/a/logs/HEAD", Noise, Noise),
            ("/p/.git/worktrees/a/rebase-merge/done", Noise, Repository),
            ("/p/.git/worktrees/b", Worktrees, Worktrees),
            ("/p/.git/worktrees/b/HEAD", Worktrees, Worktrees),
            ("/p/.git/worktrees/b/index", Noise, Noise),
        ] {
            assert_eq!((part(path, "/p/.git"), part(path, "/p/.git/worktrees/a")), (Some(in_main), Some(in_a)), "{path}");
        }
        assert_eq!(part("/a/src/main.rs", "/p/.git/worktrees/a"), None);
        // What has to be watched beside the project's folder.
        let folders = |own: &str| GitFolders { own: own.into(), shared: "/p/.git".into() };
        assert!(folders("/p/.git").outside(Path::new("/p")).is_empty());
        assert_eq!(folders("/p/.git/worktrees/a").outside(Path::new("/a")), [Path::new("/p/.git")]);
    }

    #[test]
    fn what_changed() {
        let folder = tempfile::tempdir().unwrap();
        let real = folder.path();
        std::fs::write(real.join("old"), "").unwrap();
        std::fs::write(real.join("new"), "").unwrap();
        std::fs::create_dir(real.join("folder")).unwrap();
        let seen = [("old", false), ("new", true), ("folder", false), ("gone", true), (".git/index", true)];
        let batch = seen.into_iter().map(|(name, new)| (real.join(name), new)).collect();
        let changes = changes(batch, Path::new("/link"), real, None);
        let files: Vec<_> = changes.files.iter().map(|file| (file.path.to_path_buf().unwrap(), file.kind)).collect();
        assert_eq!(
            files,
            [("/link/gone", DiskChangeKind::Deleted), ("/link/new", DiskChangeKind::Created), ("/link/old", DiskChangeKind::Changed)]
                .map(|(path, kind)| (PathBuf::from(path), kind))
        );
        assert!(changes.git_index && !changes.git_repository);
    }
}
