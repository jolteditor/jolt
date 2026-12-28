//! A window with projects: those that are open in it, of which it shows one, the one in front. Without any it shows ways to open
//! one.

use std::path::{Path, PathBuf};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, EntityId, FocusHandle, IntoElement, ParentElement as _, Render, Styled as _,
    Window, WindowHandle, div,
};

use crate::no_project::NoProject;
use crate::project_sidebar::ProjectSidebar;
use crate::{OpenProjects, Workbench};

/// How a project opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Showing {
    /// Behind the one that the window shows, if it shows one.
    Behind,
    InFront,
    /// In front, and its window becomes the active one.
    Active,
}

pub struct ProjectsWindow {
    /// In the order they were opened in.
    projects: Vec<Project>,
    front: Option<EntityId>,
    /// The list of them, which the one in front draws beside itself.
    sidebar: Entity<ProjectSidebar>,
    /// What shows while there is none.
    empty: Option<Entity<NoProject>>,
}

/// The app's property with the folders of the open projects, the one in front first.
const OPEN: &str = "projects.open";

/// The folders of the projects that were open last, the one in front first. None if no Jolt has kept them yet.
pub fn last_open() -> Option<Vec<PathBuf>> {
    let folders = jolt_settings::AppProperties::get(OPEN)?;
    Some(folders.as_array()?.iter().filter_map(|folder| Some(PathBuf::from(folder.as_str()?))).collect())
}

struct Project {
    root: PathBuf,
    workbench: Entity<Workbench>,
    /// What has the focus when the project comes to the front again.
    focused: Option<FocusHandle>,
}

impl Project {
    fn id(&self) -> EntityId {
        self.workbench.entity_id()
    }
}

impl ProjectsWindow {
    /// A window with the project at `root`, if there is one to show.
    pub(crate) fn new(root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        jolt_ui::window_header::on_close(window, cx, move |window, cx| {
            this.update(cx, |this, cx| this.prepare_to_close(window, cx)).unwrap_or(true)
        });
        let mut this = Self { projects: Vec::new(), front: None, sidebar: cx.new(ProjectSidebar::new), empty: None };
        match root {
            Some(root) => {
                this.open(root, Showing::InFront, window, cx);
            }
            None => this.show_none(window, cx),
        }
        this
    }

    /// The window with projects, once there is one.
    pub(crate) fn find(cx: &App) -> Option<WindowHandle<Self>> {
        cx.windows().into_iter().find_map(|window| window.downcast::<Self>())
    }

    /// The workbench of the project in front.
    pub(crate) fn front(&self) -> Option<Entity<Workbench>> {
        Some(self.project(self.front?)?.workbench.clone())
    }

    fn project(&self, id: EntityId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id() == id)
    }

    /// Opens the project at `root` unless it is.
    pub(crate) fn open(&mut self, root: PathBuf, showing: Showing, window: &mut Window, cx: &mut Context<Self>) -> Entity<Workbench> {
        let open = self.projects.iter().find(|project| project.root == root).map(|project| project.workbench.clone());
        let workbench = open.unwrap_or_else(|| {
            let before = window.focused(cx);
            let workbench = cx.new(|cx| Workbench::new(root.clone(), self.sidebar.clone(), window, cx));
            self.projects.push(Project { root, workbench: workbench.clone(), focused: None });
            self.keep_focus(workbench.entity_id(), before, window, cx);
            workbench
        });
        if showing != Showing::Behind || self.front.is_none() {
            self.show(workbench.entity_id(), window, cx);
        }
        self.remember();
        workbench
    }

    /// Shows ways to open a project, as none is.
    fn show_none(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.empty = Some(cx.new(|cx| NoProject::new(self.sidebar.clone(), window, cx)));
        self.remember();
        cx.notify();
    }

    /// Keeps which projects are open for the next start.
    fn remember(&self) {
        let (front, behind): (Vec<_>, Vec<_>) = self.projects.iter().partition(|project| Some(project.id()) == self.front);
        let folders: Vec<_> = front.into_iter().chain(behind).map(|project| project.root.to_string_lossy()).collect();
        let folders = serde_json::json!(folders);
        if jolt_settings::AppProperties::get(OPEN).as_ref() != Some(&folders) {
            jolt_settings::AppProperties::set(OPEN, folders);
        }
    }

    /// Runs `run` for a project. One that isn't in front doesn't take the focus by that, but has it once it comes to the front.
    pub(crate) fn run(
        &mut self,
        workbench: &Entity<Workbench>,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>),
    ) {
        let before = window.focused(cx);
        workbench.update(cx, |workbench, cx| run(workbench, window, cx));
        if self.front != Some(workbench.entity_id()) {
            self.keep_focus(workbench.entity_id(), before, window, cx);
        }
    }

    /// Gives the focus back to what had it `before` a project behind the one in front took it.
    fn keep_focus(&mut self, id: EntityId, before: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        let taken = window.focused(cx);
        if taken == before {
            return;
        }
        if let Some(project) = self.projects.iter_mut().find(|project| project.id() == id) {
            project.focused = taken;
        }
        match before {
            Some(before) => window.focus(&before, cx),
            None => window.blur(cx),
        }
    }

    /// Brings a project to the front, with the focus where it was in it.
    pub(crate) fn show(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if self.front == Some(id) || self.project(id).is_none() {
            return;
        }
        let focused = window.focused(cx);
        if let Some(last) = self.projects.iter_mut().find(|project| Some(project.id()) == self.front) {
            last.focused = focused;
            last.workbench.clone().update(cx, |workbench, cx| workbench.left_front(window, cx));
        }
        if let Some(empty) = self.empty.take() {
            empty.update(cx, |empty, cx| empty.left(cx));
        }
        self.front = Some(id);
        OpenProjects::show(id, cx);
        let Some(project) = self.projects.iter_mut().find(|project| project.id() == id) else { return };
        jolt_editor::FindHistory::project_shown(window.window_handle().window_id(), &project.root, cx);
        let focused = project.focused.take();
        project.workbench.clone().update(cx, |workbench, cx| workbench.came_to_front(focused, window, cx));
        self.remember();
        cx.notify();
    }

    /// Closes a project once its files are saved. The one after it comes to the front then, or else the one before it. After the
    /// last one the window shows ways to open another. False when something stays unsaved.
    pub(crate) fn close(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.projects.iter().position(|project| project.id() == id) else { return true };
        if !self.projects[index].workbench.clone().update(cx, |workbench, cx| workbench.prepare_to_close(window, cx)) {
            return false;
        }
        if self.front == Some(id) {
            let next = self.projects.get(index + 1).or_else(|| self.projects.get(index.checked_sub(1)?));
            match next.map(Project::id) {
                Some(next) => self.show(next, window, cx),
                None => {
                    self.projects[index].workbench.clone().update(cx, |workbench, cx| workbench.left_front(window, cx));
                    self.front = None;
                }
            }
        }
        self.projects.retain(|project| project.id() != id);
        match self.projects.is_empty() {
            true => self.show_none(window, cx),
            false => self.remember(),
        }
        cx.notify();
        true
    }

    /// Saves the files of all projects before the window closes; false when something stays unsaved.
    fn prepare_to_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.projects.iter().all(|project| project.workbench.update(cx, |workbench, cx| workbench.prepare_to_close(window, cx)))
    }
}

impl Render for ProjectsWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().children(self.front()).children(self.empty.clone())
    }
}

/// Brings the open project at `root` to the front of its window, and that one to the front of the others. Whether it is open.
pub(crate) fn activate(root: &Path, cx: &mut App) -> bool {
    let Some(id) = OpenProjects::at(root, cx).map(|project| project.workbench.entity_id()) else { return false };
    let Some(window) = window_of(root, cx) else { return false };
    let shown = window.update(cx, |this, window, cx| {
        this.show(id, window, cx);
        window.activate_window();
    });
    if let Err(error) = &shown {
        log::error!("cannot show the project at {}: {error}", root.display());
    }
    shown.is_ok()
}

/// The list of projects in the window, for the debug port.
pub fn describe_sidebar(cx: &App) -> Vec<String> {
    let sidebar = ProjectsWindow::find(cx).and_then(|window| Some(window.read(cx).ok()?.sidebar.clone()));
    sidebar.map(|sidebar| sidebar.read(cx).describe()).unwrap_or_default()
}

/// What the window shows without a project, for the debug port; nothing with one.
pub fn describe_empty(cx: &App) -> Vec<String> {
    let empty = ProjectsWindow::find(cx).and_then(|window| window.read(cx).ok()?.empty.clone());
    empty.map(|empty| empty.read(cx).describe()).unwrap_or_default()
}

/// The window that the project at `root` is open in.
pub(crate) fn window_of(root: &Path, cx: &App) -> Option<WindowHandle<ProjectsWindow>> {
    AnyWindowHandle::downcast(&crate::project_window(root, cx)?)
}

/// `CloseProjectsActionBase`: closes the projects at `roots`, each once its files are saved.
pub(crate) fn close_projects(roots: Vec<PathBuf>, cx: &mut App) {
    cx.defer(move |cx| {
        for root in roots {
            let Some(id) = OpenProjects::at(&root, cx).map(|project| project.workbench.entity_id()) else { continue };
            let Some(window) = window_of(&root, cx) else { continue };
            let closed = window.update(cx, |this, window, cx| this.close(id, window, cx));
            if let Err(error) = closed {
                log::error!("cannot close the project at {}: {error}", root.display());
            }
        }
    });
}
