//! The projects that are open and the windows they are in. A window can hold several and shows one of them, the one in front;
//! the others go on in the background.

use gpui::{AnyWindowHandle, App, Context, Entity, EntityId, SharedString, WeakEntity, Window, WindowId};
use jolt_protocol::{GitWorktreeOf, ReadGitOrigin};
use jolt_settings::worktrees::{self, WorktreeOf};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::Workbench;
use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;

/// The open projects, in the order of the list: what actions outside a window (the Settings dialog) need to know of the
/// project they act on, readable while the window itself is being updated.
#[derive(Default)]
pub struct OpenProjects(pub Vec<OpenProject>);

impl gpui::Global for OpenProjects {}

/// Told when a repository may have other worktrees, or other branches checked out in them, through `observe_global`.
#[derive(Default)]
pub(crate) struct WorktreesChanged;

impl gpui::Global for WorktreesChanged {}

#[derive(Clone)]
pub struct OpenProject {
    pub window: WindowId,
    pub name: SharedString,
    pub root: MachinePathBuf,
    /// The repository's own folder, if this is another worktree of it.
    pub(crate) main: Option<MachinePathBuf>,
    /// Whether its window shows it.
    pub in_front: bool,
    pub(crate) workbench: WeakEntity<Workbench>,
    /// Parts of the workbench, once it has them: they can be read while the workbench is being updated.
    pub(crate) parts: Option<Parts>,
    /// Its windows beside the one it is in, while that one shows another project.
    hidden: Vec<AnyWindowHandle>,
    /// Whether it was open at the last start and wasn't selected since: it has no workbench until then.
    pub is_waiting: bool,
    /// The branch of one that is waiting. The others' toolbars have it.
    pub(crate) branch: Option<SharedString>,
}

impl OpenProject {
    fn new(window: WindowId, root: MachinePathBuf, workbench: Option<WeakEntity<Workbench>>) -> Self {
        Self {
            window,
            name: crate::project_sidebar::name_of(&root),
            main: crate::git::main_of(&root),
            root,
            in_front: false,
            is_waiting: workbench.is_none(),
            workbench: workbench.unwrap_or_else(WeakEntity::new_invalid),
            parts: None,
            hidden: Vec::new(),
            branch: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Parts {
    pub editors: WeakEntity<EditorArea>,
    pub language_servers: WeakEntity<LanguageServers>,
}

impl OpenProjects {
    /// The own folder of the repository that the open project at `root` is another worktree of.
    pub(crate) fn main_of(root: &MachinePath, cx: &App) -> Option<MachinePathBuf> {
        cx.try_global::<Self>()?.0.iter().find(|project| project.root == root)?.main.clone()
    }

    /// Asks the worker of a server whether the project at `root` is a worktree of another folder's repository. On this computer the
    /// folder tells.
    pub(crate) fn ask_about_worktree(root: MachinePathBuf, cx: &mut App) {
        if root.as_local().is_some() {
            return;
        }
        let origin = crate::workers::ask(&root, |folder| ReadGitOrigin { folder }, cx);
        cx.spawn(async move |cx| {
            let Some(origin) = origin.await else { return };
            cx.update(|cx| Self::worktree_told(&root, origin.worktree_of, cx));
        })
        .detach();
    }

    /// Takes in what a server's worker tells of a folder there: the repository, if the folder is a worktree of another's.
    pub(crate) fn worktree_told(root: &MachinePath, of: Option<GitWorktreeOf>, cx: &mut App) {
        let machine = root.machine();
        let folder = |folder: Option<jolt_util::machine_path::WorkerPath>| folder.map(|folder| machine.path(&folder));
        let of = of.map(|of| WorktreeOf { shared: folder(of.shared), main: folder(of.main) });
        if !worktrees::told(root, of) {
            return;
        }
        for project in cx.default_global::<Self>().0.iter_mut().filter(|project| project.root == root) {
            project.main = worktrees::main_of(root);
        }
        jolt_settings::trusted_projects::worktrees_told(cx);
    }

    /// The project that `window` shows, or the first one open.
    pub fn find(window: Option<WindowId>, cx: &App) -> Option<OpenProject> {
        let loaded = || cx.try_global::<Self>().into_iter().flat_map(|projects| &projects.0).filter(|project| !project.is_waiting);
        loaded().find(|project| project.in_front && Some(project.window) == window).or_else(|| loaded().next()).cloned()
    }

    /// The project at `root`, unless it is waiting.
    pub(crate) fn at<'a>(root: &MachinePath, cx: &'a App) -> Option<&'a OpenProject> {
        cx.try_global::<Self>()?.0.iter().find(|project| project.root == root && !project.is_waiting)
    }

    /// Whether the project at `root` is open, also if it is waiting.
    pub(crate) fn has(root: &MachinePath, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|projects| projects.0.iter().any(|project| project.root == root))
    }

    /// A project was opened in `window`, not in front yet. One that was waiting keeps its place.
    pub(crate) fn opened(window: WindowId, root: MachinePathBuf, workbench: WeakEntity<Workbench>, cx: &mut App) {
        let projects = &mut cx.default_global::<Self>().0;
        let waiting = projects.iter().position(|project| project.is_waiting && project.root == root);
        let project = OpenProject::new(window, root, Some(workbench));
        match waiting {
            Some(index) => projects[index] = project,
            None => projects.push(project),
        }
    }

    /// The projects at `roots` wait in `window` until they are selected.
    pub(crate) fn wait(window: WindowId, roots: &[MachinePathBuf], cx: &mut App) {
        cx.default_global::<Self>().0.extend(roots.iter().map(|root| OpenProject::new(window, root.clone(), None)));
    }

    /// The one at `root` waits no longer: it was closed.
    pub(crate) fn stopped_waiting(root: &MachinePath, cx: &mut App) {
        cx.default_global::<Self>().0.retain(|project| !project.is_waiting || project.root != root);
    }

    /// Puts the projects in this order.
    pub(crate) fn arrange<'a>(order: impl Iterator<Item = &'a MachinePath>, cx: &mut App) {
        let places: std::collections::HashMap<_, _> = order.enumerate().map(|(place, root)| (root, place)).collect();
        cx.default_global::<Self>().0.sort_by_key(|project| places.get(project.root.as_path()).copied());
    }

    pub(crate) fn is_waiting(root: &MachinePath, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|projects| projects.0.iter().any(|project| project.is_waiting && project.root == root))
    }

    /// Takes the branches of projects that are waiting.
    pub(crate) fn have_branches(branches: Vec<(MachinePathBuf, Option<SharedString>)>, cx: &mut App) {
        let known = cx.try_global::<Self>().map(|projects| projects.0.as_slice()).unwrap_or_default();
        let is_new = |(root, branch): &(MachinePathBuf, Option<SharedString>)| {
            known.iter().any(|project| project.is_waiting && project.root == *root && project.branch != *branch)
        };
        let changed: Vec<_> = branches.into_iter().filter(is_new).collect();
        if changed.is_empty() {
            return;
        }
        let projects = &mut cx.default_global::<Self>().0;
        for (root, branch) in changed {
            projects.iter_mut().filter(|project| project.root == root).for_each(|project| project.branch = branch.clone());
        }
    }

    pub(crate) fn has_parts(workbench: EntityId, parts: Parts, cx: &mut App) {
        if let Some(project) = cx.default_global::<Self>().0.iter_mut().find(|project| project.workbench.entity_id() == workbench) {
            project.parts = Some(parts);
        }
    }

    /// Forgets the project, and gives the windows it had hidden.
    pub(crate) fn closed(workbench: EntityId, cx: &mut App) -> Vec<AnyWindowHandle> {
        let projects = &mut cx.default_global::<Self>().0;
        let index = projects.iter().position(|project| project.workbench.entity_id() == workbench);
        index.map(|index| projects.remove(index).hidden).unwrap_or_default()
    }

    /// The window of this project shows it, and none of its others.
    pub(crate) fn show(workbench: EntityId, cx: &mut App) {
        let projects = &mut cx.default_global::<Self>().0;
        let Some(window) = projects.iter().find(|project| project.workbench.entity_id() == workbench).map(|project| project.window) else {
            return;
        };
        for project in projects.iter_mut().filter(|project| project.window == window) {
            project.in_front = project.workbench.entity_id() == workbench;
        }
    }

    /// The window of this project shows none from now on.
    pub(crate) fn hide(workbench: EntityId, cx: &mut App) {
        if let Some(project) = cx.default_global::<Self>().0.iter_mut().find(|project| project.workbench.entity_id() == workbench) {
            project.in_front = false;
        }
    }

    /// The windows that this project hid when another one came to the front.
    pub(crate) fn hidden(workbench: EntityId, cx: &mut App) -> Option<&mut Vec<AnyWindowHandle>> {
        let projects = &mut cx.default_global::<Self>().0;
        Some(&mut projects.iter_mut().find(|project| project.workbench.entity_id() == workbench)?.hidden)
    }

    /// Whether `window` is one that some project has hidden.
    pub(crate) fn is_hidden(window: AnyWindowHandle, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|projects| projects.0.iter().any(|project| project.hidden.contains(&window)))
    }
}

/// The workbench of the project that `window` shows, none for a window of another kind. It comes from the open projects rather
/// than from the window's root view, which can't be read while it is being updated.
pub(crate) fn front_workbench(window: &Window, cx: &App) -> Option<Entity<Workbench>> {
    let window = window.window_handle().window_id();
    let projects = &cx.try_global::<OpenProjects>()?.0;
    projects.iter().find(|project| project.in_front && project.window == window)?.workbench.upgrade()
}

/// Whether the project's window shows it.
pub(crate) fn is_in_front(workbench: EntityId, cx: &App) -> bool {
    let projects = cx.try_global::<OpenProjects>();
    projects.is_some_and(|projects| projects.0.iter().any(|project| project.in_front && project.workbench.entity_id() == workbench))
}

/// The folders of the open projects, those that are waiting too, in the order of the list. The scratch files' isn't one.
pub fn open_project_folders(cx: &App) -> Vec<MachinePathBuf> {
    let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.as_slice()).unwrap_or_default();
    projects.iter().map(|project| project.root.clone()).filter(|root| !crate::scratches::is_place(root)).collect()
}

/// The open project after or, unless `forward`, before the one at `root` in the list. The first or the last one if that isn't in it.
pub(crate) fn project_beside(root: Option<&MachinePath>, forward: bool, cx: &App) -> Option<MachinePathBuf> {
    let projects = open_project_folders(cx);
    let at = root.and_then(|root| projects.iter().position(|other| other == root));
    let next = match (at, forward) {
        (Some(at), true) => (at + 1) % projects.len(),
        (Some(at), false) => (at + projects.len() - 1) % projects.len(),
        (None, true) => 0,
        (None, false) => projects.len().checked_sub(1)?,
    };
    projects.into_iter().nth(next).filter(|next| Some(next.as_path()) != root)
}

/// The same for the Jolt that opens them again: it shows the first one.
pub fn projects_to_reopen(cx: &App) -> Vec<MachinePathBuf> {
    let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.as_slice()).unwrap_or_default();
    let (front, behind): (Vec<_>, Vec<_>) = projects.iter().partition(|project| project.in_front);
    front.into_iter().chain(behind).map(|project| project.root.clone()).collect()
}

/// The window of the open project at `root`, unless it is waiting.
pub(crate) fn project_window(root: &MachinePath, cx: &App) -> Option<AnyWindowHandle> {
    let project = OpenProjects::at(root, cx)?.window;
    cx.windows().into_iter().find(|window| window.window_id() == project)
}

/// The window of a project, or else the frontmost of all projects.
pub(crate) fn project_frame(root: Option<&MachinePath>, cx: &mut App) -> Option<AnyWindowHandle> {
    root.and_then(|root| project_window(root, cx)).or_else(|| {
        let frames = project_windows(cx);
        let front = cx.window_stack().unwrap_or_default().into_iter().find(|window| frames.contains(window));
        front.or_else(|| frames.first().copied())
    })
}

/// The windows with projects, in the order they were opened in.
pub(crate) fn project_windows(cx: &App) -> Vec<AnyWindowHandle> {
    let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.as_slice()).unwrap_or_default();
    let windows = cx.windows();
    let mut found: Vec<AnyWindowHandle> = Vec::new();
    for project in projects {
        let window = windows.iter().find(|window| window.window_id() == project.window);
        found.extend(window.filter(|window| !found.contains(window)));
    }
    found
}

/// Runs `run` for the open project at `root`, in front or not. None when it isn't open, or its window is being updated.
pub(crate) fn update_project<R>(
    root: &MachinePath,
    cx: &mut App,
    run: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
) -> Option<R> {
    let project = OpenProjects::at(root, cx)?.clone();
    update(&project, cx, run)
}

/// Runs `run` for every open project that isn't waiting, in front or not, and gives what it returned: nothing where a window is being updated.
pub(crate) fn update_projects<R>(
    cx: &mut App,
    mut run: impl FnMut(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
) -> Vec<Option<R>> {
    let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
    projects.iter().filter(|project| !project.is_waiting).map(|project| update(project, cx, &mut run)).collect()
}

fn update<R>(
    project: &OpenProject,
    cx: &mut App,
    run: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
) -> Option<R> {
    let window = cx.windows().into_iter().find(|window| window.window_id() == project.window)?;
    let workbench = project.workbench.upgrade()?;
    window.update(cx, |_, window, cx| workbench.update(cx, |workbench, cx| run(workbench, window, cx))).ok()
}
