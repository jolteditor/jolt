// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/configuration-store-impl/src/SaveAndSyncHandlerImpl.kt (when changes count)
// - plugins/git4idea/backend/src/repo/GitRepositoryUpdater.kt (Git's own files)

//! What other programs change in a project's folder, as the operating system reports it.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, EventEmitter};
use jolt_lsp::{FileChangeType, FileEvent};
use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

/// The refresh requests' `debounce`: how long nothing must change before what did is told.
const QUIET: Duration = Duration::from_millis(300);
/// The longest wait while files keep changing.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// What changed since the last time.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Files and folders outside `.git`.
    pub files: Vec<FileEvent>,
    /// The paths of `files`.
    paths: HashSet<PathBuf>,
    /// Git's index: what is staged.
    pub index: bool,
    /// Git's branches, tags, settings or the state of a merge and the like.
    pub repository: bool,
    /// Which other worktrees the repository has, and what is checked out in them.
    pub worktrees: bool,
}

impl Changes {
    /// Whether the file, or a folder it is in, is among them.
    pub fn concern(&self, path: &Path) -> bool {
        path.ancestors().any(|path| self.paths.contains(path))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.index && !self.repository && !self.worktrees
    }

    /// Adds what changed after these.
    pub fn extend(&mut self, later: &Changes) {
        self.files.extend(later.files.iter().cloned());
        self.paths.extend(later.paths.iter().cloned());
        self.index |= later.index;
        self.repository |= later.repository;
        self.worktrees |= later.worktrees;
    }
}

pub(crate) struct FilesChanged(pub Rc<Changes>);

pub(crate) struct FileWatcher {
    /// Stops when dropped.
    _watcher: Option<RecommendedWatcher>,
}

impl EventEmitter<FilesChanged> for FileWatcher {}

/// Whether an event says that the path may be new.
type Seen = (PathBuf, bool);

impl FileWatcher {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let (seen, events) = async_channel::unbounded::<Seen>();
        // The events have the folder's real path.
        let real = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        let watched = real.clone();
        let git = GitFolders::of(&real);
        let watched_git = git.clone();
        cx.spawn(async move |this, cx| {
            // Starting takes a while on Linux, which watches each folder.
            let watcher = cx.background_spawn(async move { watch(&watched, watched_git, seen) }).await;
            match watcher {
                Ok(watcher) => drop(this.update(cx, |this, _| this._watcher = Some(watcher))),
                Err(error) => log::warn!("cannot watch the project's files: {error}"),
            }
            while let Ok(first) = events.recv().await {
                let mut batch = BTreeMap::from([first]);
                let start = Instant::now();
                loop {
                    let before = batch.len();
                    cx.background_executor().timer(QUIET).await;
                    let mut more = false;
                    while let Ok((path, new)) = events.try_recv() {
                        more = true;
                        *batch.entry(path).or_default() |= new;
                    }
                    if !more && batch.len() == before || start.elapsed() > LONGEST_WAIT {
                        break;
                    }
                }
                let (root, real, git) = (root.clone(), real.clone(), git.clone());
                let changes = cx.background_spawn(async move { changes(batch, &root, &real, git.as_ref()) }).await;
                if changes.is_empty() {
                    continue;
                }
                if this.update(cx, |_, cx| cx.emit(FilesChanged(Rc::new(changes)))).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self { _watcher: None }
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

/// What `path` is to git, unless it is one of the project's files.
fn git_part(path: &Path, folders: Option<&GitFolders>) -> Option<GitPart> {
    // Whose it is: a worktree's folder is in the shared one.
    let own = folders.and_then(|folders| path.strip_prefix(&folders.own).ok());
    let shared = || folders.and_then(|folders| path.strip_prefix(&folders.shared).ok());
    let (inside, is_own) = match own {
        Some(inside) => (inside, true),
        None => match shared() {
            Some(inside) => (inside, false),
            None => (in_git_folder(path)?, true),
        },
    };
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

fn watch(root: &Path, git: Option<GitFolders>, seen: async_channel::Sender<Seen>) -> notify::Result<RecommendedWatcher> {
    let folder = root.to_owned();
    let folders = git.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let event = match event {
            Ok(event) => event,
            Err(error) => return log::warn!("while watching the project's files: {error}"),
        };
        if event.need_rescan() {
            // Some were lost: anything may have changed.
            drop(seen.try_send((folder.clone(), false)));
        }
        let new = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_)));
        if !matches!(event.kind, EventKind::Access(_)) {
            let news = event.paths.into_iter().filter(|path| git_part(path, folders.as_ref()) != Some(GitPart::Noise));
            news.for_each(|path| drop(seen.try_send((path, new))));
        }
    })?;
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
fn changes(batch: BTreeMap<PathBuf, bool>, root: &Path, real: &Path, git: Option<&GitFolders>) -> Changes {
    let mut changes = Changes::default();
    for (path, new) in batch {
        if let Some(part) = git_part(&path, git) {
            match part {
                GitPart::Index => changes.index = true,
                GitPart::Repository => changes.repository = true,
                GitPart::Worktrees => changes.worktrees = true,
                GitPart::Noise => {}
            }
            continue;
        }
        let kind = match std::fs::symlink_metadata(&path) {
            Err(_) => FileChangeType::DELETED,
            Ok(_) if new => FileChangeType::CREATED,
            // A folder changes when what is in it does, which has events of its own.
            Ok(metadata) if metadata.is_dir() && path != real => continue,
            Ok(_) => FileChangeType::CHANGED,
        };
        let path = path
            .strip_prefix(real)
            .map_or(path.clone(), |inside| if inside.as_os_str().is_empty() { root.into() } else { root.join(inside) });
        changes.paths.insert(path.clone());
        changes.files.push(FileEvent { path, kind });
    }
    changes
}

#[cfg(test)]
mod tests {
    use gpui::TestBackgroundExecutorExt as _;

    use super::*;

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

    #[gpui::test]
    async fn a_worktree_hears_of_its_branch(cx: &mut gpui::TestAppContext) {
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
        cx.executor().allow_parking();
        let watcher = cx.new(|cx| FileWatcher::new(folder.join("side"), cx));
        let heard = Rc::new(std::cell::RefCell::new(Changes::default()));
        let told = heard.clone();
        let _subscription = cx.update(|cx| cx.subscribe(&watcher, move |_, FilesChanged(changes), _| told.borrow_mut().extend(changes)));
        let start = Instant::now();
        // The watcher starts after a while, and what changed just before may still come.
        while start.elapsed() < Duration::from_secs(10) && !heard.borrow().repository {
            write("app/.git/worktrees/side/HEAD", "ref: refs/heads/other\n");
            cx.executor().advance_clock(QUIET);
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(heard.borrow().repository);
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
        let files: Vec<_> = changes.files.iter().map(|file| (file.path.as_path(), file.kind)).collect();
        assert_eq!(
            files,
            [("/link/gone", FileChangeType::DELETED), ("/link/new", FileChangeType::CREATED), ("/link/old", FileChangeType::CHANGED)]
                .map(|(path, kind)| (Path::new(path), kind))
        );
        assert!(changes.index && !changes.repository);
        assert!(changes.concern(Path::new("/link/gone/inside")));
        assert!(!changes.concern(Path::new("/link/other")));
    }
}
