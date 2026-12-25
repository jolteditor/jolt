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
}

impl Changes {
    /// Whether the file, or a folder it is in, is among them.
    pub fn concern(&self, path: &Path) -> bool {
        path.ancestors().any(|path| self.paths.contains(path))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.index && !self.repository
    }

    /// Adds what changed after these.
    pub fn extend(&mut self, later: &Changes) {
        self.files.extend(later.files.iter().cloned());
        self.paths.extend(later.paths.iter().cloned());
        self.index |= later.index;
        self.repository |= later.repository;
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
        cx.spawn(async move |this, cx| {
            // Starting takes a while on Linux, which watches each folder.
            let watcher = cx.background_spawn(async move { watch(&watched, seen) }).await;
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
                let (root, real) = (root.clone(), real.clone());
                let changes = cx.background_spawn(async move { changes(batch, &root, &real) }).await;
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

fn watch(root: &Path, seen: async_channel::Sender<Seen>) -> notify::Result<RecommendedWatcher> {
    let folder = root.to_owned();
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
            event.paths.into_iter().filter(|path| !is_noise(path)).for_each(|path| drop(seen.try_send((path, new))));
        }
    })?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Whether a path is one of Git's own that says nothing about the repository's state, which it
/// writes all the time.
fn is_noise(path: &Path) -> bool {
    let Some(inside) = in_git_folder(path) else { return false };
    let first = inside.components().next().map(|first| first.as_os_str().to_string_lossy().into_owned());
    inside.extension().is_some_and(|extension| extension == "lock")
        || matches!(first.as_deref(), None | Some("objects" | "logs" | "hooks" | "COMMIT_EDITMSG" | "FETCH_HEAD" | "gc.pid"))
}

/// The path inside a `.git` folder.
fn in_git_folder(path: &Path) -> Option<&Path> {
    let folder = path.ancestors().find(|path| path.file_name().is_some_and(|name| name == ".git"))?;
    path.strip_prefix(folder).ok()
}

/// What the paths seen are now: what an event says of a path may be long past, or several things at once.
fn changes(batch: BTreeMap<PathBuf, bool>, root: &Path, real: &Path) -> Changes {
    let mut changes = Changes::default();
    for (path, new) in batch {
        if let Some(inside) = in_git_folder(&path) {
            if inside == Path::new("index") {
                changes.index = true;
            } else {
                changes.repository = true;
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
    use super::*;

    #[test]
    fn git_writes_much_that_says_nothing() {
        for noise in ["/p/.git", "/p/.git/objects/ab/cd", "/p/.git/index.lock", "/p/.git/logs/HEAD", "/p/.git/COMMIT_EDITMSG"] {
            assert!(is_noise(Path::new(noise)), "{noise}");
        }
        for news in ["/p/.git/HEAD", "/p/.git/index", "/p/.git/refs/heads/main", "/p/.git/MERGE_HEAD", "/p/Cargo.lock", "/p/.gitignore"] {
            assert!(!is_noise(Path::new(news)), "{news}");
        }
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
        let changes = changes(batch, Path::new("/link"), real);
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
