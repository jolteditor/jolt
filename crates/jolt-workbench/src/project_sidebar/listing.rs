//! The lines of the list of projects.

use std::sync::Arc;

use gpui::{App, Entity, EntityId, SharedString};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::found::Texts;
use crate::OpenProject;
use crate::cloning::{CloneState, Cloning};
use crate::groups::GroupId;

/// A line of the list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Item {
    /// A computer, which the others are in.
    Place(Machine),
    /// What is wrong with the connection to a server, below that.
    Trouble(Arc<str>),
    /// The scratch files, which are in no project.
    Scratch,
    /// A group of projects.
    Group(GroupId),
    /// A project by its folder, open or closed.
    Project(MachinePathBuf),
    /// A worktree beside a repository's own folder, below that.
    Worktree(MachinePathBuf),
    /// Opens the page with all worktrees of the repository in this folder.
    MoreWorktrees(MachinePathBuf),
    /// One that is being cloned.
    Clone(EntityId),
    /// Shows the other closed projects on a computer, or takes them back.
    More(Machine),
}

/// What the window shows instead of a project.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Shown {
    #[default]
    Project,
    /// A computer's home.
    Home(Machine),
    /// The page with what is in a group.
    Group(GroupId),
    Clone(EntityId),
    /// The page with all worktrees of the repository in this folder.
    Worktrees(MachinePathBuf),
}

/// What a project that is loaded and trusted knows of its repository.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Changed {
    /// How many files have changed.
    pub files: usize,
    /// How often something has changed the repository. The commits are others then.
    pub times: usize,
}

/// An open project.
#[derive(Clone, PartialEq)]
pub(super) struct Row {
    pub root: MachinePathBuf,
    /// The repository's own folder, if this is another worktree of it.
    pub main: Option<MachinePathBuf>,
    pub name: SharedString,
    pub branch: Option<SharedString>,
    pub color: usize,
    pub changed: Option<Changed>,
    pub in_front: bool,
}

impl Row {
    pub fn new(project: &OpenProject, cx: &App) -> Option<Self> {
        let (branch, color, changed) = if project.is_waiting {
            (project.branch.clone(), crate::project_widget::color_of(&project.root), None)
        } else {
            let workbench = project.workbench.upgrade()?;
            let workbench = workbench.read(cx);
            let toolbar = workbench.toolbar();
            let branch = toolbar.branch.as_ref().filter(|_| workbench.is_trusted());
            let changed =
                workbench.is_trusted().then(|| Changed { files: workbench.changed_files(cx), times: workbench.repository_changes() });
            (branch.map(|branch| branch.text.clone()), toolbar.color_index(), changed)
        };
        Some(Self {
            root: project.root.clone(),
            main: project.main.clone(),
            name: project.name.clone(),
            branch,
            color,
            changed,
            in_front: project.in_front,
        })
    }

    pub fn item(&self) -> Item {
        if self.main.is_some() { Item::Worktree(self.root.clone()) } else { Item::Project(self.root.clone()) }
    }

    /// The project that it is in the list with.
    pub fn owner(&self) -> &MachinePathBuf {
        self.main.as_ref().unwrap_or(&self.root)
    }
}

/// A project that is being cloned.
#[derive(Clone, PartialEq)]
pub(super) struct CloneRow {
    pub cloning: Entity<Cloning>,
    pub name: SharedString,
    pub root: MachinePathBuf,
    pub color: usize,
    pub status: SharedString,
    pub state: CloneState,
    pub in_front: bool,
}

impl CloneRow {
    pub fn new(cloning: Entity<Cloning>, shown: &Shown, cx: &App) -> Self {
        let clone = cloning.read(cx);
        Self {
            name: clone.name().clone(),
            root: clone.folder().to_owned(),
            color: crate::project_widget::color_of(clone.folder()),
            status: clone.status(),
            state: clone.state().clone(),
            in_front: *shown == Shown::Clone(cloning.entity_id()),
            cloning,
        }
    }

    pub fn item(&self) -> Item {
        Item::Clone(self.cloning.entity_id())
    }

    pub fn texts(&self) -> Texts<'_> {
        Texts { name: &self.name, branch: None, root: &self.root, group: None }
    }
}

/// Whether a project can be looked for by its branch: most are on the main one, and `ma` would find them all.
pub(super) fn tells_apart(branch: &str, name: &str) -> bool {
    !matches!(branch, "" | "main" | "master") && branch != name
}

/// How many of the closed projects always show, the last used first.
pub(super) const CLOSED: usize = 3;

/// The name of the project at `root`.
pub(crate) fn name_of(root: &MachinePath) -> SharedString {
    if crate::scratches::is_place(root) {
        return crate::scratches::PLACE.into();
    }
    root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().into()
}
