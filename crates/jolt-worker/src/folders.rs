//! What the folders of projects have. It is told to those who watch them, with what changes on the disk.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jolt_protocol::{
    DiskChange, DiskChangeKind, DiskChanges, FileDetails, FolderAmount, FolderContents, FolderFile, FolderListing, FolderOptions,
    RefreshFolders, Updates, WatchDiskChanges, WatchFolders, WorkerPath,
};

use crate::disk_changes::{self, LeftOut, Watching};
use crate::exclusions::{self, Exclusions};
use crate::{module_files, path_buf, path_bufs};

/// A version that no listing had before.
fn next_version() -> u64 {
    static VERSIONS: AtomicU64 = AtomicU64::new(1);
    VERSIONS.fetch_add(1, Ordering::Relaxed)
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a project excludes now.
pub fn read_exclusions(root: &Path, defaults: Vec<String>) -> Exclusions {
    Exclusions::new(root, module_files::read(root).excluded, defaults)
}

/// The projects that somebody watches, by their folders.
#[derive(Default)]
pub struct Projects {
    open: Arc<Mutex<HashMap<PathBuf, Arc<Project>>>>,
    changes_on_disk: ChangesOnDisk,
}

/// What a worker tells of what other programs change on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChangesOnDisk {
    #[default]
    Told,
    /// For tests that let nothing happen on other threads.
    Ignored,
}

struct Project {
    root: PathBuf,
    /// By the default lines.
    exclusions: Mutex<HashMap<Vec<String>, Arc<Exclusions>>>,
    /// As they were read last.
    folders: Mutex<HashMap<(FolderOptions, PathBuf), FolderListing>>,
    /// Those that folders are in, as they were found last.
    repositories: Mutex<HashMap<PathBuf, Option<PathBuf>>>,
    watches: Mutex<Watches>,
}

#[derive(Default)]
struct Watches {
    of_folders: Vec<FolderWatch>,
    of_changes: Vec<(Vec<String>, Updates<DiskChanges>)>,
    listeners: Vec<Listener>,
    watching: Option<Watching>,
    /// Nobody watched any more. The project is another one from then on.
    is_over: bool,
}

/// Told what has changed, or only asked. Whether it still wants to know.
type Listener = Box<dyn Fn(Option<&DiskChanges>) -> bool + Send>;

struct FolderWatch {
    options: FolderOptions,
    /// With the versions that were told.
    folders: HashMap<PathBuf, u64>,
    updates: Updates<Vec<FolderListing>>,
}

impl Projects {
    pub fn new(changes_on_disk: ChangesOnDisk) -> Self {
        Self { changes_on_disk, ..Self::default() }
    }

    pub fn watch_folders(&self, request: WatchFolders, updates: Updates<Vec<FolderListing>>) {
        let WatchFolders { project, folders, options } = request;
        self.watch(&path_buf(&project), |project, watches, watching| {
            watching.show(path_bufs(&folders));
            updates.on_end(move |_| watching.look_who_watches());
            let listings: Vec<_> = path_bufs(&folders).iter().map(|folder| project.read(folder, &options)).collect();
            let folders = path_bufs(&folders).into_iter().zip(listings.iter().map(|listing| listing.version)).collect();
            updates.tell(listings);
            watches.of_folders.push(FolderWatch { options, folders, updates });
        });
    }

    pub fn watch_changes(&self, request: WatchDiskChanges, updates: Updates<DiskChanges>) {
        self.watch(&path_buf(&request.project), |_, watches, watching| {
            updates.on_end(move |_| watching.look_who_watches());
            watches.of_changes.push((request.default_exclusions, updates));
        });
    }

    /// For the worker's own parts: has `listener` told what changes in a project until it says that it doesn't want to know any more.
    /// It is asked that when [`Watching::look_who_watches`] is called.
    pub fn on_changes(&self, root: &Path, listener: impl Fn(Option<&DiskChanges>) -> bool + Send + 'static) -> Watching {
        self.watch(root, |_, watches, watching| {
            watches.listeners.push(Box::new(listener));
            watching
        })
    }

    /// `add` adds a watch. No change is told meanwhile.
    fn watch<T>(&self, root: &Path, add: impl FnOnce(&Project, &mut Watches, Watching) -> T) -> T {
        loop {
            let project = lock(&self.open).entry(root.to_owned()).or_insert_with(|| Arc::new(Project::new(root))).clone();
            let mut watches = lock(&project.watches);
            if watches.is_over {
                continue;
            }
            let start = || {
                let (project, projects) = (project.clone(), self.open.clone());
                match self.changes_on_disk {
                    ChangesOnDisk::Told => {
                        let of = project.clone();
                        disk_changes::watch(
                            root.to_owned(),
                            move |is_changed| of.left_out(is_changed),
                            move |changes| project.tell(changes, &projects),
                        )
                    }
                    ChangesOnDisk::Ignored => Watching::nothing(),
                }
            };
            let watching = watches.watching.get_or_insert_with(start).clone();
            return add(&project, &mut watches, watching);
        }
    }

    pub fn refresh(&self, request: &RefreshFolders) -> Vec<FolderListing> {
        let root = path_buf(&request.project);
        let project = lock(&self.open).get(&root).cloned().unwrap_or_else(|| Arc::new(Project::new(&root)));
        lock(&project.exclusions).clear();
        lock(&project.repositories).clear();
        let read = |folder: &jolt_protocol::KnownFolder| {
            Some(project.read(&path_buf(&folder.folder), &request.options)).filter(|listing| listing.version != folder.version)
        };
        request.folders.iter().filter_map(read).collect()
    }
}

impl Project {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            exclusions: Mutex::default(),
            folders: Mutex::default(),
            repositories: Mutex::default(),
            watches: Mutex::default(),
        }
    }

    /// The repository that a folder is in.
    fn repository(&self, folder: &Path) -> Option<PathBuf> {
        if let Some(known) = lock(&self.repositories).get(folder) {
            return known.clone();
        }
        let found = if jolt_git::Repository::at(folder).is_some() {
            Some(folder.to_owned())
        } else {
            folder.parent().and_then(|parent| self.repository(parent))
        };
        lock(&self.repositories).insert(folder.to_owned(), found.clone());
        found
    }

    fn exclusions(&self, defaults: &[String]) -> Arc<Exclusions> {
        let mut known = lock(&self.exclusions);
        if let Some(exclusions) = known.get(defaults) {
            return exclusions.clone();
        }
        let exclusions = Arc::new(read_exclusions(&self.root, defaults.to_vec()));
        known.insert(defaults.to_vec(), exclusions.clone());
        exclusions
    }

    /// What needs no watches ([`disk_changes::watch`]): what everybody who watches takes for excluded.
    fn left_out(&self, is_changed: bool) -> LeftOut {
        // Who starts to watch says what is excluded before this goes on.
        let watches = lock(&self.watches);
        if is_changed {
            lock(&self.exclusions).clear();
        }
        let of_folders = watches.of_folders.iter().map(|watch| &watch.options.default_exclusions);
        let defaults: HashSet<_> = of_folders.chain(watches.of_changes.iter().map(|(defaults, _)| defaults)).collect();
        let all: Vec<_> = defaults.into_iter().map(|defaults| self.exclusions(defaults)).collect();
        Box::new(move |folder| {
            let is_left_out = |exclusions: &Arc<Exclusions>| exclusions.is_in_worktree(folder) || exclusions.is_excluded(folder, true);
            !all.is_empty() && all.iter().all(is_left_out)
        })
    }

    /// Reads a folder. Its version stays if it has what it had.
    fn read(&self, folder: &Path, options: &FolderOptions) -> FolderListing {
        let exclusions = self.exclusions(&options.default_exclusions);
        let mut listing = read(folder, &exclusions, options.with_details);
        listing.repository = self.repository(folder).map(|root| WorkerPath::of_this_computer(&root));
        let mut folders = lock(&self.folders);
        let known = folders.get(&(options.clone(), folder.to_owned()));
        if let Some(known) = known.filter(|known| listing == FolderListing { version: 0, ..(*known).clone() }) {
            return known.clone();
        }
        listing.version = next_version();
        folders.insert((options.clone(), folder.to_owned()), listing.clone());
        listing
    }

    /// Tells those who watch what has changed. Whether there are any.
    fn tell(&self, changes: Option<DiskChanges>, projects: &Mutex<HashMap<PathBuf, Arc<Project>>>) -> bool {
        let mut watches = lock(&self.watches);
        watches.of_folders.retain(|watch| watch.updates.are_wanted());
        watches.of_changes.retain(|(_, updates)| updates.are_wanted());
        watches.listeners.retain(|listener| listener(changes.as_ref()));
        if watches.of_folders.is_empty() && watches.of_changes.is_empty() && watches.listeners.is_empty() {
            watches.is_over = true;
            drop(watches);
            lock(projects).remove(&self.root);
            return false;
        }
        let Some(changes) = changes else { return true };
        let changed = Changed::of(&changes, &self.root);
        if changed.exclusions {
            lock(&self.exclusions).clear();
        }
        if changed.repositories {
            lock(&self.repositories).clear();
        }
        for (defaults, updates) in &watches.of_changes {
            let exclusions = self.exclusions(defaults);
            let marked = |change: &DiskChange| {
                let is_excluded = exclusions.is_excluded(&path_buf(&change.path), false);
                DiskChange { is_excluded, ..change.clone() }
            };
            updates.tell(DiskChanges { files: changes.files.iter().map(marked).collect(), ..changes.clone() });
        }
        for watch in &mut watches.of_folders {
            let mut listings = Vec::new();
            let is_in_another = |folder: &Path| {
                let known = lock(&self.folders).get(&(watch.options.clone(), folder.to_owned())).map(|listing| listing.repository.clone());
                known.is_some_and(|known| known.map(|root| path_buf(&root)) != self.repository(folder))
            };
            let concerns = |folder: &Path| changed.concerns(folder) || changed.repositories && is_in_another(folder);
            for (folder, told) in watch.folders.iter_mut().filter(|(folder, _)| concerns(folder)) {
                let listing = self.read(folder, &watch.options);
                if listing.version != *told {
                    *told = listing.version;
                    listings.push(listing);
                }
            }
            if !listings.is_empty() {
                watch.updates.tell(listings);
            }
        }
        true
    }
}

/// Whether the file says what the project at `root` excludes.
pub fn is_rule(path: &Path, root: &Path) -> bool {
    path.file_name().is_some_and(|name| name == exclusions::FILE_NAME) || module_files::is_one(path, root)
}

/// Which folders have to be read again after changes.
struct Changed {
    /// Whether the project may exclude something else.
    exclusions: bool,
    /// Whether folders may be in another repository.
    repositories: bool,
    everything: bool,
    paths: HashSet<PathBuf>,
    /// The folders that the paths are in, and those that these are in: how much a folder has is part of the folder that it is in.
    folders: HashSet<PathBuf>,
}

impl Changed {
    fn of(changes: &DiskChanges, root: &Path) -> Self {
        let paths: HashSet<_> = changes.files.iter().map(|file| path_buf(&file.path)).collect();
        let exclusions = changes.git_worktrees || paths.iter().any(|path| is_rule(path, root));
        // The system has lost some changes.
        let is_lost = |file: &DiskChange| file.kind == DiskChangeKind::Changed && path_buf(&file.path) == root;
        let everything = exclusions || changes.files.iter().any(is_lost);
        let folders = paths.iter().flat_map(|path| path.ancestors().skip(1).take(2)).map(Path::to_owned).collect();
        let repositories = changes.git_repository || changes.git_worktrees || everything;
        Self { exclusions, repositories, everything, paths, folders }
    }

    fn concerns(&self, folder: &Path) -> bool {
        self.everything || self.folders.contains(folder) || folder.ancestors().any(|folder| self.paths.contains(folder))
    }
}

/// What a folder shows, with whether each is a folder or a link to one.
fn entries(folder: &Path, exclusions: &Exclusions) -> impl Iterator<Item = (PathBuf, bool)> {
    let is_other = |path: &PathBuf| exclusions.is_in_worktree(path);
    let entries = exclusions::entries(folder).filter(move |entry| !is_other(&entry.path()));
    entries.map(|entry| {
        let path = entry.path();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir() || kind.is_symlink() && path.is_dir());
        (path, is_folder)
    })
}

fn read(folder: &Path, exclusions: &Exclusions, with_details: bool) -> FolderListing {
    let is_excluded = exclusions.is_excluded(folder, true);
    let rules = exclusions.rules(folder);
    let file = |(path, is_folder): (PathBuf, bool)| {
        let is_excluded = is_excluded || folder.starts_with(exclusions.root()) && rules.exclude(&path, is_folder);
        let details = || path.metadata().ok().and_then(|file| Some(FileDetails { size: file.len(), modified: file.modified().ok()? }));
        FolderFile {
            is_folder,
            is_link: path.is_symlink(),
            is_excluded,
            contents: is_folder.then(|| contents(&path, is_excluded, exclusions)),
            details: with_details.then(details).flatten(),
            name: path.file_name().map(PathBuf::from).unwrap_or_default(),
        }
    };
    let mut files: Vec<_> = entries(folder, exclusions).map(file).collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    FolderListing {
        folder: WorkerPath::of_this_computer(folder),
        version: 0,
        is_there: folder.is_dir(),
        is_excluded,
        files,
        repository: None,
    }
}

fn contents(folder: &Path, is_excluded: bool, exclusions: &Exclusions) -> FolderContents {
    let rules = exclusions.rules(folder);
    let is_inside = folder.starts_with(exclusions.root());
    let with = |amount: FolderAmount, is_folder: bool| match amount {
        FolderAmount::Nothing if is_folder => FolderAmount::OneFolder,
        _ => FolderAmount::More,
    };
    let mut contents = FolderContents { all: FolderAmount::Nothing, included: FolderAmount::Nothing };
    for (path, is_folder) in entries(folder, exclusions) {
        contents.all = with(contents.all, is_folder);
        if !is_excluded && !(is_inside && rules.exclude(&path, is_folder)) {
            contents.included = with(contents.included, is_folder);
        }
        if contents.all == FolderAmount::More && (is_excluded || contents.included == FolderAmount::More) {
            break;
        }
    }
    contents
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use futures::FutureExt as _;
    use futures::executor::block_on;
    use jolt_protocol::KnownFolder;

    use super::*;
    use crate::tests::{on_worker, with_worker};

    fn described(listing: &FolderListing) -> Vec<String> {
        let file = |file: &FolderFile| {
            let amount = |amount| match amount {
                FolderAmount::Nothing => "0",
                FolderAmount::OneFolder => "1",
                FolderAmount::More => "+",
            };
            let contents = file.contents.map(|contents| format!("/ {}{}", amount(contents.all), amount(contents.included)));
            let marks = [("excluded", file.is_excluded), ("link", file.is_link)];
            let marks: String = marks.iter().filter(|(_, is_so)| *is_so).map(|(mark, _)| format!(" {mark}")).collect();
            format!("{}{}{marks}", file.name.display(), contents.unwrap_or_default())
        };
        listing.files.iter().map(file).collect()
    }

    #[test]
    fn folders_tell_what_they_have() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for name in ["src/a/b", "empty", "target/debug", "mixed/target"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        for name in ["src/a/b/file.rs", "notes.txt", "notes.txt~", "mixed/file"] {
            fs::write(root.join(name), "text").unwrap();
        }
        let exclusions = read_exclusions(root, vec!["target".into()]);
        let listing = read(root, &exclusions, false);
        assert_eq!(described(&listing), ["empty/ 00", "mixed/ ++", "notes.txt", "src/ 11", "target/ 10 excluded"]);
        assert!(listing.is_there && !listing.is_excluded && listing.files.iter().all(|file| file.details.is_none()));
        let inside = read(&root.join("target"), &exclusions, true);
        assert_eq!((inside.is_excluded, described(&inside)), (true, vec!["debug/ 00 excluded".to_owned()]));
        assert!(inside.files[0].details.is_some());
        assert!(!read(&root.join("none"), &exclusions, false).is_there);
    }

    #[test]
    fn those_who_watch_hear_of_changes() {
        with_worker(|client, root| {
            fs::create_dir(root.join("folder")).unwrap();
            let project = on_worker(root);
            let options = FolderOptions { default_exclusions: vec!["build".into()], with_details: false };
            let request = WatchFolders { project: project.clone(), folders: vec![project.clone()], options: options.clone() };
            let mut folders = client.watch(request);
            let mut changes = client.watch(WatchDiskChanges { project: project.clone(), default_exclusions: vec!["build".into()] });
            let first = block_on(folders.next()).unwrap().remove(0);
            assert_eq!(described(&first), ["edited", "folder/ 00", "typed"]);
            // Watching begins after a moment, and is told of a while after a change.
            let (start, mut seen, mut listing) = (Instant::now(), Vec::new(), first.clone());
            while seen.is_empty() || described(&listing) == described(&first) {
                assert!(start.elapsed() < Duration::from_secs(20), "nothing was told");
                fs::write(root.join("folder/new"), format!("{:?}", start.elapsed())).unwrap();
                fs::write(root.join("build"), format!("{:?}", start.elapsed())).unwrap();
                std::thread::sleep(Duration::from_millis(100));
                seen.extend(changes.next().now_or_never().flatten().into_iter().flat_map(|changes| changes.files));
                listing = folders.next().now_or_never().flatten().and_then(|mut told| told.pop()).unwrap_or(listing);
            }
            assert_eq!(described(&listing), ["build excluded", "edited", "folder/ ++", "typed"]);
            assert!(listing.version > first.version);
            let is_excluded = |name: &str| seen.iter().find(|file| file.path == on_worker(&root.join(name))).map(|file| file.is_excluded);
            assert!(is_excluded("build") != Some(false) && is_excluded("folder/new") != Some(true));
            // Only what has changed is told again.
            let refresh = |version| {
                let folders = vec![KnownFolder { folder: project.clone(), version }];
                block_on(client.ask(RefreshFolders { project: project.clone(), folders, options: options.clone() })).unwrap()
            };
            assert_eq!((refresh(listing.version).len(), refresh(first.version).len()), (0, 1));
            fs::write(root.join(exclusions::FILE_NAME), "edited\n").unwrap();
            assert_eq!(described(&refresh(listing.version)[0]), [".analysisignore", "build", "edited excluded", "folder/ ++", "typed"]);
        });
    }
}
