//! Watches a project folder by folder, for a system that has no watches for whole trees: Linux.
//!
//! The system limits how many folders its programs watch, and reports nothing of what other computers change on a network drive. What
//! has no watch is looked at every few seconds.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use notify::{ErrorKind, RecursiveMode, Watcher};

/// How often the folders without a watch are looked at.
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// Looking takes at most one part in so many of the time.
const SHARE: u32 = 20;

pub struct WatchedFolders {
    /// None if the system has no more of them.
    watcher: Option<Box<dyn Watcher + Send>>,
    /// Those that are watched or looked at.
    known: HashSet<PathBuf>,
    /// What the folders without a watch had at the last look.
    looked_at: HashMap<PathBuf, Entries>,
    /// Whether other computers may change the project's files.
    is_shared: bool,
    next_look: Instant,
}

/// What a folder has, with what changes if a file does. Nothing for a folder.
type Entries = HashMap<OsString, Option<(Option<SystemTime>, u64)>>;

impl WatchedFolders {
    pub fn new(root: &Path, watcher: notify::Result<Box<dyn Watcher + Send>>) -> Self {
        if let Err(error) = &watcher {
            log::warn!("the project's files are looked at every few seconds, as they can't be watched: {error}");
        }
        Self {
            watcher: watcher.ok(),
            known: HashSet::new(),
            looked_at: HashMap::new(),
            is_shared: is_on_network(root),
            next_look: Instant::now() + LOOK_EVERY,
        }
    }

    /// Watches a folder and those in it that aren't left out. Links to folders aren't followed. What the folders have that weren't
    /// known is given to `found`.
    pub fn add_tree(&mut self, folder: &Path, is_left_out: &dyn Fn(&Path) -> bool, found: &mut dyn FnMut(PathBuf)) {
        // Those at the top first: they are the ones that get a watch if there aren't enough.
        let mut folders = VecDeque::from([folder.to_owned()]);
        while let Some(folder) = folders.pop_front() {
            // It is watched before it is read, so that nothing is missed.
            let is_new = self.add(&folder);
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) && !is_left_out(&path) {
                    folders.push_back(path.clone());
                }
                if is_new {
                    found(path);
                }
            }
        }
    }

    /// Watches a folder without those in it. Whether it wasn't yet.
    pub fn add(&mut self, folder: &Path) -> bool {
        if !self.known.insert(folder.to_owned()) {
            return false;
        }
        let watched = self.watcher.as_mut().map(|watcher| watcher.watch(folder, RecursiveMode::NonRecursive));
        if let Some(Err(error)) = &watched
            && matches!(error.kind, ErrorKind::MaxFilesWatch)
        {
            log::warn!("the system has no more watches: from {} on, folders are looked at every few seconds", folder.display());
            // The others would fail too, and each is tried in vain.
            self.watcher_is_full();
        }
        if self.is_shared || !matches!(watched, Some(Ok(()))) {
            self.looked_at.insert(folder.to_owned(), entries(folder));
        }
        true
    }

    fn watcher_is_full(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            // The watches that there are go on.
            self.watcher = Some(Box::new(Full(watcher)));
        }
    }

    /// Takes in what has changed, which may be folders. Those that are new are watched, and what they have is added to the changes.
    pub fn follow(&mut self, changes: &mut BTreeMap<PathBuf, bool>, is_left_out: &dyn Fn(&Path) -> bool) {
        for (path, is_new) in changes.clone() {
            let is_folder = path.symlink_metadata().is_ok_and(|metadata| metadata.is_dir());
            if is_new || !is_folder {
                self.forget(&path);
            }
            if is_folder && is_new && !is_left_out(&path) {
                self.add_tree(&path, is_left_out, &mut |found| _ = changes.insert(found, true));
            }
        }
    }

    /// The folder isn't there, or is another one than before.
    fn forget(&mut self, folder: &Path) {
        if !self.known.contains(folder) {
            return;
        }
        let gone: Vec<_> = self.known.iter().filter(|known| known.starts_with(folder)).cloned().collect();
        for folder in gone {
            self.known.remove(&folder);
            self.looked_at.remove(&folder);
            if let Some(watcher) = &mut self.watcher {
                // The system ends the watch of a folder that is gone.
                drop(watcher.unwatch(&folder));
            }
        }
    }

    /// When the folders without a watch are to be looked at. None if there are none.
    pub fn next_look(&self) -> Option<Instant> {
        (!self.looked_at.is_empty()).then_some(self.next_look)
    }

    /// What has changed in the folders without a watch, with whether it may be new.
    pub fn look(&mut self) -> BTreeMap<PathBuf, bool> {
        let start = Instant::now();
        let mut changes = BTreeMap::new();
        for (folder, before) in &mut self.looked_at {
            let now = entries(folder);
            for (name, entry) in &now {
                match before.get(name) {
                    None => _ = changes.insert(folder.join(name), true),
                    // A file in the place of a folder, or the other way round.
                    Some(known) if known.is_some() != entry.is_some() => _ = changes.insert(folder.join(name), true),
                    Some(known) if known != entry => _ = changes.insert(folder.join(name), false),
                    Some(_) => {}
                }
            }
            changes.extend(before.keys().filter(|name| !now.contains_key(*name)).map(|name| (folder.join(name), false)));
            *before = now;
        }
        self.next_look = Instant::now() + LOOK_EVERY.max(start.elapsed() * SHARE);
        changes
    }
}

fn entries(folder: &Path) -> Entries {
    let entry = |entry: std::fs::DirEntry| {
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let file = || entry.metadata().map_or((None, 0), |metadata| (metadata.modified().ok(), metadata.len()));
        (entry.file_name(), (!is_folder).then(file))
    };
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(entry).collect()
}

/// A watcher that takes no more folders.
struct Full(Box<dyn Watcher + Send>);

impl Watcher for Full {
    fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
        Err(notify::Error::new(ErrorKind::MaxFilesWatch))
    }

    fn watch(&mut self, _: &Path, _: RecursiveMode) -> notify::Result<()> {
        Err(notify::Error::generic("there are no more watches"))
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        self.0.unwatch(path)
    }

    fn kind() -> notify::WatcherKind {
        notify::WatcherKind::NullWatcher
    }
}

/// Whether the folder is on a drive of another computer.
#[cfg(target_os = "linux")]
fn is_on_network(folder: &Path) -> bool {
    // `linux/magic.h` and the kernel's file systems: NFS, SMB, CIFS, SMB2, 9P (the drives of Windows in WSL), AFS, Ceph, and FUSE,
    // which `sshfs` uses.
    const KINDS: [u32; 8] = [0x6969, 0x517B, 0xFF53_4D42, 0xFE53_4D42, 0x0102_1997, 0x5346_414F, 0x00C3_6400, 0x6573_5546];
    rustix::fs::statfs(folder).is_ok_and(|system| KINDS.contains(&(system.f_type as u32)))
}

#[cfg(not(target_os = "linux"))]
fn is_on_network(_: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Has watches for a few folders.
    struct Few {
        left: usize,
        watched: Arc<Mutex<Vec<PathBuf>>>,
    }

    impl Watcher for Few {
        fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            unreachable!()
        }

        fn watch(&mut self, path: &Path, _: RecursiveMode) -> notify::Result<()> {
            self.left = self.left.checked_sub(1).ok_or_else(|| notify::Error::new(ErrorKind::MaxFilesWatch))?;
            self.watched.lock().unwrap().push(path.to_owned());
            Ok(())
        }

        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.watched.lock().unwrap().retain(|watched| watched != path);
            Ok(())
        }

        fn kind() -> notify::WatcherKind {
            notify::WatcherKind::NullWatcher
        }
    }

    #[test]
    fn folders_without_a_watch_are_looked_at() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        for name in ["src/deep/er", "target/debug", "docs"] {
            std::fs::create_dir_all(path(name)).unwrap();
        }
        std::fs::write(path("src/deep/a"), "1").unwrap();
        let watched = Arc::new(Mutex::new(Vec::new()));
        let few = Few { left: 3, watched: watched.clone() };
        let mut folders = WatchedFolders::new(folder.path(), Ok(Box::new(few)));
        let is_left_out = |path: &Path| path.ends_with("target");
        folders.add_tree(folder.path(), &is_left_out, &mut |_| {});
        let sorted = |mut paths: Vec<PathBuf>| {
            paths.sort();
            paths
        };
        // The upper ones have the watches.
        assert_eq!(sorted(watched.lock().unwrap().clone()), [folder.path().to_owned(), path("docs"), path("src")]);
        assert_eq!(sorted(folders.looked_at.keys().cloned().collect()), [path("src/deep"), path("src/deep/er")]);
        assert!(folders.next_look().is_some());
        assert_eq!(folders.look(), BTreeMap::new());

        std::fs::write(path("src/deep/a"), "longer").unwrap();
        std::fs::create_dir_all(path("src/deep/new/one")).unwrap();
        std::fs::write(path("src/deep/new/one/b"), "").unwrap();
        std::fs::remove_dir(path("src/deep/er")).unwrap();
        let mut changes = folders.look();
        let seen = |name: &str, is_new: bool| (path(name), is_new);
        assert_eq!(changes, [seen("src/deep/a", false), seen("src/deep/er", false), seen("src/deep/new", true)].into());
        // What a new folder has already is told too.
        folders.follow(&mut changes, &is_left_out);
        assert!(changes.contains_key(&path("src/deep/new/one/b")));
        assert_eq!(sorted(folders.looked_at.keys().cloned().collect()), ["src/deep", "src/deep/new", "src/deep/new/one"].map(path));

        // A folder that is moved away takes its watch with it.
        std::fs::rename(path("docs"), path("manual")).unwrap();
        folders.follow(&mut [seen("docs", false), seen("manual", true)].into(), &is_left_out);
        assert!(!watched.lock().unwrap().contains(&path("docs")));
        assert!(folders.known.contains(&path("manual")) && !folders.known.contains(&path("docs")));
        // One that is left out is watched once it is shown.
        assert!(!folders.known.contains(&path("target")));
        assert!(folders.add(&path("target")) && !folders.add(&path("target")));
    }
}
