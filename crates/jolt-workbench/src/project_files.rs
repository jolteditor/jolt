//! What the folders of a project have, as far as its views show them. The project's worker tells it, and what changes in it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::channel::oneshot;
use futures::future::{BoxFuture, FutureExt as _};
use gpui::{App, AppContext as _, Context, Entity, Global, Task, WeakEntity};
use jolt_protocol::{FileDetails, FolderContents, FolderListing, FolderOptions, KnownFolder, RefreshFolders, WatchFolders};
use jolt_settings::default_exclusions::{self, DefaultExclusions};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::project_view::scratch_dir;
use crate::workers::{self, ProjectWorker};

/// A file or folder in a folder.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub path: MachinePathBuf,
    /// Also for a link to one.
    pub is_folder: bool,
    pub is_link: bool,
    pub is_excluded: bool,
    /// For a folder.
    pub contents: Option<FolderContents>,
    /// If they are shown.
    pub details: Option<FileDetails>,
}

/// What a folder has.
#[derive(Clone, Debug, Default)]
pub(crate) struct Listing {
    version: u64,
    pub is_there: bool,
    is_excluded: bool,
    /// The folder of the Git repository that it is in.
    repository: Option<MachinePathBuf>,
    pub entries: Vec<Entry>,
    /// Where the entries are, by their names.
    names: HashMap<MachinePathBuf, usize>,
}

impl Listing {
    fn of(folder: &MachinePath, listing: FolderListing) -> Self {
        let entries: Vec<_> = listing
            .files
            .into_iter()
            .map(|file| Entry {
                path: folder.join(file.name),
                is_folder: file.is_folder,
                is_link: file.is_link,
                is_excluded: file.is_excluded,
                contents: file.contents,
                details: file.details,
            })
            .collect();
        let name = |(index, entry): (usize, &Entry)| Some((MachinePathBuf::from(entry.path.file_name()?), index));
        let names = entries.iter().enumerate().filter_map(name).collect();
        Self {
            version: listing.version,
            is_there: listing.is_there,
            is_excluded: listing.is_excluded,
            repository: listing.repository.as_ref().map(|root| folder.machine().path(root)),
            entries,
            names,
        }
    }

    fn entry(&self, path: &MachinePath) -> Option<&Entry> {
        self.names.get(MachinePath::new(path.file_name()?)).map(|index| &self.entries[*index])
    }
}

/// The folders whose contents are known, at some moment.
#[derive(Clone, Debug, Default)]
pub(crate) struct Folders(Arc<HashMap<MachinePathBuf, Arc<Listing>>>);

impl Folders {
    pub fn get(&self, folder: &MachinePath) -> Option<&Listing> {
        self.0.get(folder).map(|listing| &**listing)
    }

    /// A file or folder whose folder is known.
    pub fn entry(&self, path: &MachinePath) -> Option<&Entry> {
        self.get(path.parent()?)?.entry(path)
    }

    /// `None` if it isn't known what there is, or whether there is anything.
    pub fn is_folder(&self, path: &MachinePath) -> Option<bool> {
        self.entry(path).map(|entry| entry.is_folder).or_else(|| self.get(path)?.is_there.then_some(true))
    }

    /// `None` if it isn't known.
    pub fn exists(&self, path: &MachinePath) -> Option<bool> {
        if let Some(listing) = path.parent().and_then(|folder| self.get(folder)) {
            return Some(listing.entry(path).is_some());
        }
        self.get(path).map(|listing| listing.is_there)
    }

    /// The folder of the Git repository that a path is in, if there is one. `None` if it isn't known.
    pub fn repository(&self, path: &MachinePath) -> Option<Option<MachinePathBuf>> {
        let of = |listing: &Listing| listing.repository.clone();
        if let Some(listing) = self.get(path) {
            return Some(of(listing));
        }
        let listing = self.get(path.parent()?)?;
        // Another folder may be one of a repository in the repository.
        listing.entry(path).is_none_or(|entry| !entry.is_folder).then(|| of(listing))
    }

    /// Whether the path, or a folder it is in, is known not to be there.
    pub fn is_gone(&self, path: &MachinePath) -> bool {
        path.ancestors().any(|path| self.exists(path) == Some(false))
    }

    /// `ProjectFileIndex.isExcluded`: itself, or a folder it is in, as far as that is known.
    pub fn is_excluded(&self, path: &MachinePath) -> bool {
        if let Some(listing) = self.get(path) {
            return listing.is_excluded;
        }
        let mut inside = path;
        for folder in path.ancestors().skip(1) {
            if let Some(listing) = self.get(folder) {
                return listing.is_excluded || listing.entry(inside).is_some_and(|entry| entry.is_excluded);
            }
            inside = folder;
        }
        false
    }
}

/// Those of the open projects.
#[derive(Default)]
struct All(HashMap<MachinePathBuf, WeakEntity<ProjectFiles>>);

impl Global for All {}

pub(crate) struct ProjectFiles {
    root: MachinePathBuf,
    options: FolderOptions,
    folders: Folders,
    /// Those that the worker was asked for.
    asked: HashSet<MachinePathBuf>,
    /// One for each time that the worker was asked. It ends what the worker tells.
    watching: Vec<Task<()>>,
    /// Who waits until folders are known.
    waiting: Vec<(Vec<MachinePathBuf>, oneshot::Sender<()>)>,
    /// Grows with each change.
    revision: usize,
}

/// The default lines in effect, for a request.
pub(crate) fn default_lines() -> Vec<String> {
    default_exclusions::lines().to_vec()
}

impl ProjectFiles {
    /// Those of the project at `root`, for as long as somebody has them.
    pub fn of(root: &MachinePath, cx: &mut App) -> Entity<Self> {
        if let Some(files) = cx.default_global::<All>().0.get(root).and_then(WeakEntity::upgrade) {
            return files;
        }
        let files = cx.new(|cx| Self::new(root, cx));
        let all = &mut cx.default_global::<All>().0;
        all.retain(|_, files| files.upgrade().is_some());
        all.insert(root.to_owned(), files.downgrade());
        files
    }

    fn new(root: &MachinePath, cx: &mut Context<Self>) -> Self {
        // `AnalysisIgnoreDefaultsListener`.
        cx.observe_global::<DefaultExclusions>(|this, cx| {
            let options = FolderOptions { default_exclusions: default_lines(), ..this.options.clone() };
            this.set_options(options, cx);
        })
        .detach();
        cx.observe_global::<workers::NewSession>(|this, cx| {
            if workers::NewSession::concerns(&this.root, cx) {
                this.ask_again(cx);
            }
        })
        .detach();
        Self {
            root: root.to_owned(),
            options: FolderOptions { default_exclusions: default_lines(), with_details: false },
            folders: Folders::default(),
            asked: HashSet::new(),
            watching: Vec::new(),
            waiting: Vec::new(),
            revision: 0,
        }
    }

    /// What the open projects know of something.
    pub fn find<T>(cx: &App, find: impl Fn(&Folders) -> Option<T>) -> Option<T> {
        let mut files = cx.try_global::<All>()?.0.values().filter_map(WeakEntity::upgrade);
        files.find_map(|files| find(files.read(cx).folders()))
    }

    /// Has the folder of a path told to the project that it is in.
    pub fn learn(path: &MachinePath, cx: &mut App) {
        let Some(folder) = path.parent().map(MachinePath::to_owned) else { return };
        let files = cx.default_global::<All>().0.iter().filter(|(root, _)| folder.starts_with(root));
        let innermost = files.max_by_key(|(root, _)| root.as_os_str().len()).and_then(|(_, files)| files.upgrade());
        if let Some(files) = innermost {
            files.update(cx, |files, cx| files.load([folder], cx));
        }
    }

    /// What is known now.
    pub fn folders(&self) -> &Folders {
        &self.folders
    }

    /// Another number after each change.
    pub fn revision(&self) -> usize {
        self.revision
    }

    /// Has sizes and times told too, or not any more.
    pub fn set_with_details(&mut self, with_details: bool, cx: &mut Context<Self>) {
        self.set_options(FolderOptions { with_details, ..self.options.clone() }, cx);
    }

    fn set_options(&mut self, options: FolderOptions, cx: &mut Context<Self>) {
        if self.options != options {
            self.options = options;
            self.ask_again(cx);
        }
    }

    fn ask_again(&mut self, cx: &mut Context<Self>) {
        self.watching.clear();
        // Whatever is told next counts, also what was told before for these options.
        for listing in Arc::make_mut(&mut self.folders.0).values_mut() {
            Arc::make_mut(listing).version = 0;
        }
        let folders = std::mem::take(&mut self.asked);
        self.load(folders, cx);
    }

    /// Has folders told whose contents aren't known, from now on. Those that the worker answers for in time are known at once.
    pub fn load(&mut self, folders: impl IntoIterator<Item = MachinePathBuf>, cx: &mut Context<Self>) {
        let new: Vec<_> = folders.into_iter().filter(|folder| self.asked.insert(folder.clone())).collect();
        for (is_local, folders) in self.by_worker(new) {
            self.watch(is_local, folders, cx);
        }
    }

    /// The scratch files are on this computer, whichever has the project.
    fn by_worker(&self, folders: Vec<MachinePathBuf>) -> impl Iterator<Item = (bool, Vec<MachinePathBuf>)> + use<> {
        let scratches = scratch_dir().filter(|scratches| !self.root.starts_with(scratches));
        let is_scratch = |folder: &MachinePathBuf| scratches.as_ref().is_some_and(|scratches| folder.starts_with(scratches));
        let (local, others): (Vec<_>, Vec<_>) = folders.into_iter().partition(is_scratch);
        [(false, others), (true, local)].into_iter().filter(|(_, folders)| !folders.is_empty())
    }

    /// The project that folders are asked for as a part of, and what is wanted of them.
    fn asked_for(&self, is_local: bool) -> (MachinePathBuf, FolderOptions) {
        match scratch_dir().filter(|_| is_local) {
            Some(scratches) => (scratches, FolderOptions { default_exclusions: Vec::new(), ..self.options.clone() }),
            None => (self.root.clone(), self.options.clone()),
        }
    }

    fn watch(&mut self, is_local: bool, folders: Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let (root, options) = self.asked_for(is_local);
        let request = |project| WatchFolders { project, folders: workers::folders(&folders), options };
        let mut watching = workers::watch(&root, request, cx);
        let first = async move { (watching.next().await, watching) }.boxed();
        let later = match workers::in_time(first, cx) {
            Ok((first, watching)) => {
                self.take(first.unwrap_or_default(), cx);
                futures::future::ready((None, watching)).left_future()
            }
            Err(later) => later.right_future(),
        };
        self.watching.push(cx.spawn(async move |this, cx| {
            let (mut told, mut watching) = later.await;
            loop {
                if let Some(listings) = told
                    && this.update(cx, |this, cx| this.take(listings, cx)).is_err()
                {
                    return;
                }
                told = watching.next().await;
                if told.is_none() {
                    return;
                }
            }
        }));
    }

    fn take(&mut self, listings: Vec<FolderListing>, cx: &mut Context<Self>) {
        let mut has_changed = false;
        let machine = self.root.machine();
        for listing in listings {
            let folder = machine.path(&listing.folder);
            if self.folders.get(&folder).is_none_or(|known| known.version < listing.version) {
                has_changed = true;
                let listing = Arc::new(Listing::of(&folder, listing));
                Arc::make_mut(&mut self.folders.0).insert(folder, listing);
            }
        }
        if has_changed {
            self.revision += 1;
            cx.notify();
        }
        let folders = &self.folders;
        let mut waiting = std::mem::take(&mut self.waiting);
        // Dropping the sender tells those who wait.
        waiting.retain(|(wanted, _)| !wanted.iter().all(|folder| folders.get(folder).is_some()));
        self.waiting = waiting;
    }

    /// Has the folders told as they are now. If that takes a while, this gives what ends with it.
    pub fn known(&mut self, folders: Vec<MachinePathBuf>, cx: &mut Context<Self>) -> Result<(), BoxFuture<'static, ()>> {
        let (known, new): (Vec<_>, Vec<_>) = folders.into_iter().partition(|folder| self.folders.get(folder).is_some());
        let refreshing = self.refresh_those(known, cx);
        self.load(new.iter().cloned(), cx);
        let has_all = new.iter().all(|folder| self.folders.get(folder).is_some());
        if has_all && refreshing.is_empty() {
            return Ok(());
        }
        let (sender, told) = oneshot::channel();
        if !has_all {
            self.waiting.push((new, sender));
        }
        Err(async move {
            futures::future::join_all(refreshing).await;
            told.await.ok();
        }
        .boxed())
    }

    /// Has the folders read again, for what was changed just now. What changed is known at once if the answer comes in time.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let known = self.asked.iter().filter(|folder| self.folders.get(folder).is_some()).cloned().collect();
        self.refresh_those(known, cx).into_iter().for_each(Task::detach);
    }

    /// Gives what waits for answers that don't come in time.
    fn refresh_those(&mut self, folders: Vec<MachinePathBuf>, cx: &mut Context<Self>) -> Vec<Task<()>> {
        let mut waiting = Vec::new();
        for (is_local, folders) in self.by_worker(folders) {
            let (root, options) = self.asked_for(is_local);
            let version = |folder: &MachinePathBuf| self.folders.get(folder).map_or(0, |listing| listing.version);
            let folders = folders.iter().map(|folder| KnownFolder { folder: workers::folder(folder), version: version(folder) }).collect();
            let answer = workers::ask(&root, |project| RefreshFolders { project, folders, options }, cx);
            let asked_with = self.options.clone();
            waiting.extend(workers::then(answer, self, cx, move |this, listings, cx| {
                if this.options == asked_with {
                    this.take(listings.unwrap_or_default(), cx);
                }
            }));
        }
        waiting
    }

    /// Makes something from what folders have, and again if those that `make` finds missing are told in time. Otherwise `files` tells
    /// its observers later. Also gives the revision that it was made from.
    pub fn make<T>(
        files: &Entity<Self>,
        cx: &mut App,
        mut make: impl FnMut(&Folders, &mut HashSet<MachinePathBuf>, &App) -> T,
    ) -> (T, usize) {
        loop {
            let (folders, revision) = (files.read(cx).folders.clone(), files.read(cx).revision);
            let mut missing = HashSet::new();
            let made = make(&folders, &mut missing, cx);
            files.update(cx, |files, cx| files.load(missing, cx));
            if files.read(cx).revision == revision {
                return (made, revision);
            }
        }
    }

    /// Whether a path is a folder. If that isn't known, its folder is asked for, and it is taken for a file until then.
    pub fn is_folder(&mut self, path: &MachinePath, cx: &mut Context<Self>) -> bool {
        if self.folders.is_folder(path).is_none() && path != self.root {
            self.load(path.parent().map(MachinePath::to_owned), cx);
        }
        path == self.root || self.folders.is_folder(path).unwrap_or_default()
    }
}

/// Reads folders once, for a project.
pub(crate) struct Reader {
    project: ProjectWorker,
    /// The scratch files, and what has them.
    scratches: Option<(MachinePathBuf, ProjectWorker)>,
}

impl Reader {
    pub fn new(root: &MachinePath, cx: &mut App) -> Self {
        let scratches = scratch_dir().map(|folder| (folder.clone(), workers::of_project(&folder, cx)));
        Self { project: workers::of_project(root, cx), scratches }
    }

    /// What several folders of the project have.
    pub async fn read_all(&self, folders: Vec<MachinePathBuf>) -> Vec<(MachinePathBuf, Vec<Entry>)> {
        read_with(&self.project, folders, false).await
    }

    pub async fn read(&self, folder: &MachinePath) -> Vec<Entry> {
        let of_scratches = self.scratches.as_ref().filter(|(scratches, _)| folder.starts_with(scratches)).map(|(_, worker)| worker);
        let read = read_with(of_scratches.unwrap_or(&self.project), vec![folder.to_path_buf()], false).await;
        read.into_iter().flat_map(|(_, entries)| entries).collect()
    }
}

/// What `folders` of the worker's project have.
pub(crate) async fn read_with(
    worker: &ProjectWorker,
    folders: Vec<MachinePathBuf>,
    with_details: bool,
) -> Vec<(MachinePathBuf, Vec<Entry>)> {
    let options = FolderOptions { default_exclusions: default_lines(), with_details };
    let folders = folders.iter().map(|folder| KnownFolder { folder: workers::folder(folder), version: 0 }).collect();
    let listings = worker.ask(RefreshFolders { project: worker.folder(), folders, options }).await;
    let listing = |listing: FolderListing| {
        let folder = worker.machine().path(&listing.folder);
        let entries = Listing::of(&folder, listing).entries;
        (folder, entries)
    };
    listings.into_iter().flatten().map(listing).collect()
}

#[cfg(test)]
impl Folders {
    /// With what one folder has: `folder/`, `link@` for a link to a folder, or `file`.
    pub fn of_test(folder: &MachinePath, names: &[&str]) -> Self {
        use jolt_protocol::FolderAmount;
        let entry = |name: &&str| {
            let is_folder = name.ends_with(['/', '@']);
            Entry {
                path: folder.join(name.trim_end_matches(['/', '@'])),
                is_folder,
                is_link: name.ends_with('@'),
                is_excluded: false,
                contents: is_folder.then_some(FolderContents { all: FolderAmount::OneFolder, included: FolderAmount::OneFolder }),
                details: None,
            }
        };
        let entries: Vec<_> = names.iter().map(entry).collect();
        let names = entries.iter().enumerate().map(|(index, entry)| (entry.path.file_name().unwrap().into(), index)).collect();
        let listing = Listing { version: 1, is_there: true, entries, names, ..Listing::default() };
        Self(HashMap::from([(folder.to_owned(), listing.into())]).into())
    }

    pub fn and(self, other: Self) -> Self {
        Self(
            self.0
                .iter()
                .chain(other.0.iter())
                .map(|(folder, listing)| (folder.clone(), listing.clone()))
                .collect::<HashMap<_, _>>()
                .into(),
        )
    }
}
