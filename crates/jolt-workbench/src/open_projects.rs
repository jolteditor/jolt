//! The projects that are open and the windows they are in. A window can hold several and shows one of them, the one in front;
//! the others go on in the background.

use std::path::{Path, PathBuf};

use gpui::{AnyWindowHandle, App, Context, Entity, EntityId, SharedString, WeakEntity, Window, WindowId};

use crate::Workbench;
use crate::editor_area::EditorArea;
use crate::language_servers::LanguageServers;

/// The open projects, in the order they were opened in: what actions outside a window (the Settings dialog) need to know of the
/// project they act on, readable while the window itself is being updated.
#[derive(Default)]
pub struct OpenProjects(pub Vec<OpenProject>);

impl gpui::Global for OpenProjects {}

#[derive(Clone)]
pub struct OpenProject {
    pub window: WindowId,
    pub name: SharedString,
    pub root: PathBuf,
    /// Whether its window shows it.
    pub in_front: bool,
    pub(crate) workbench: WeakEntity<Workbench>,
    /// Parts of the workbench, once it has them: they can be read while the workbench is being updated.
    pub(crate) parts: Option<Parts>,
    /// Its windows beside the one it is in, while that one shows another project.
    hidden: Vec<AnyWindowHandle>,
}

#[derive(Clone)]
pub(crate) struct Parts {
    pub editors: WeakEntity<EditorArea>,
    pub language_servers: WeakEntity<LanguageServers>,
}

impl OpenProjects {
    /// The project that `window` shows, or the first one open.
    pub fn find(window: Option<WindowId>, cx: &App) -> Option<OpenProject> {
        let projects = &cx.try_global::<Self>()?.0;
        projects.iter().find(|project| project.in_front && Some(project.window) == window).or(projects.first()).cloned()
    }

    /// The project at `root`.
    pub(crate) fn at<'a>(root: &Path, cx: &'a App) -> Option<&'a OpenProject> {
        cx.try_global::<Self>()?.0.iter().find(|project| project.root == root)
    }

    /// A project was opened in `window`, not in front yet.
    pub(crate) fn opened(window: WindowId, name: SharedString, root: PathBuf, workbench: WeakEntity<Workbench>, cx: &mut App) {
        cx.default_global::<Self>().0.push(OpenProject { window, name, root, in_front: false, workbench, parts: None, hidden: Vec::new() });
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

/// The folders of the open projects, in the order they were opened in.
pub fn open_project_folders(cx: &App) -> Vec<PathBuf> {
    let projects = cx.try_global::<OpenProjects>();
    projects.map(|projects| projects.0.iter().map(|project| project.root.clone()).collect()).unwrap_or_default()
}

/// The window of the open project at `root`.
pub(crate) fn project_window(root: &Path, cx: &App) -> Option<AnyWindowHandle> {
    let project = OpenProjects::at(root, cx)?.window;
    cx.windows().into_iter().find(|window| window.window_id() == project)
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
    root: &Path,
    cx: &mut App,
    run: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
) -> Option<R> {
    let project = OpenProjects::at(root, cx)?.clone();
    update(&project, cx, run)
}

/// Runs `run` for every open project, in front or not, and gives what it returned: nothing where a window is being updated.
pub(crate) fn update_projects<R>(
    cx: &mut App,
    mut run: impl FnMut(&mut Workbench, &mut Window, &mut Context<Workbench>) -> R,
) -> Vec<Option<R>> {
    let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
    projects.iter().map(|project| update(project, cx, &mut run)).collect()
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
