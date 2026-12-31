//! What other programs change in a project's folder, as its worker reports it.

use std::collections::HashSet;
use std::rc::Rc;

use gpui::{Context, EventEmitter, Task};
use jolt_lsp::FileChangeType;
use jolt_protocol::{DiskChangeKind, DiskChanges, WatchDiskChanges};
use jolt_settings::default_exclusions::DefaultExclusions;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::project_files::default_lines;
use crate::workers;

/// A file or folder that was made, changed or deleted on the disk.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileEvent {
    pub path: MachinePathBuf,
    pub kind: FileChangeType,
}

/// What changed since the last time.
#[derive(Debug, Default)]
pub(crate) struct Changes {
    /// Files and folders outside `.git`.
    pub files: Vec<FileEvent>,
    /// The paths of `files`.
    paths: HashSet<MachinePathBuf>,
    /// Whether any of them isn't excluded.
    pub has_included: bool,
    /// Git's index: what is staged.
    pub index: bool,
    /// Git's branches, tags, settings or the state of a merge and the like.
    pub repository: bool,
    /// Which other worktrees the repository has, and what is checked out in them.
    pub worktrees: bool,
}

impl Changes {
    fn of(machine: &Machine, changes: DiskChanges) -> Self {
        let has_included = changes.files.iter().any(|file| !file.is_excluded);
        let kind = |kind| match kind {
            DiskChangeKind::Created => FileChangeType::CREATED,
            DiskChangeKind::Changed => FileChangeType::CHANGED,
            DiskChangeKind::Deleted => FileChangeType::DELETED,
        };
        let files: Vec<_> = changes.files.iter().map(|file| FileEvent { path: machine.path(&file.path), kind: kind(file.kind) }).collect();
        Self {
            paths: files.iter().map(|file| file.path.clone()).collect(),
            files,
            has_included,
            index: changes.git_index,
            repository: changes.git_repository,
            worktrees: changes.git_worktrees,
        }
    }

    /// Whether the file, or a folder it is in, is among them.
    pub fn concern(&self, path: &MachinePath) -> bool {
        path.ancestors().any(|path| self.paths.contains(path))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && !self.index && !self.repository && !self.worktrees
    }

    /// Adds what changed after these.
    pub fn extend(&mut self, later: &Changes) {
        self.files.extend(later.files.iter().cloned());
        self.paths.extend(later.paths.iter().cloned());
        self.has_included |= later.has_included;
        self.index |= later.index;
        self.repository |= later.repository;
        self.worktrees |= later.worktrees;
    }
}

pub(crate) struct FilesChanged(pub Rc<Changes>);

pub(crate) struct FileWatcher {
    root: MachinePathBuf,
    /// Stops when dropped.
    watching: Task<()>,
}

impl EventEmitter<FilesChanged> for FileWatcher {}

impl FileWatcher {
    pub fn new(root: MachinePathBuf, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<DefaultExclusions>(|this, cx| this.watching = Self::watch(&this.root, cx)).detach();
        cx.observe_global::<workers::NewSession>(|this, cx| {
            if workers::NewSession::concerns(&this.root, cx) {
                this.watching = Self::watch(&this.root, cx);
            }
        })
        .detach();
        Self { watching: Self::watch(&root, cx), root }
    }

    fn watch(root: &MachinePath, cx: &mut Context<Self>) -> Task<()> {
        let mut watching = workers::watch(root, |project| WatchDiskChanges { project, default_exclusions: default_lines() }, cx);
        let machine = root.machine();
        cx.spawn(async move |this, cx| {
            while let Some(changes) = watching.next().await {
                let changes = Changes::of(&machine, changes);
                if !changes.is_empty() && this.update(cx, |_, cx| cx.emit(FilesChanged(Rc::new(changes)))).is_err() {
                    break;
                }
            }
        })
    }
}
