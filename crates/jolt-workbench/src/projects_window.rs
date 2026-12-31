//! A window with projects: those that are open in it, of which it shows one, the one in front. Without any it shows ways to open
//! one.

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, EntityId, FocusHandle, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Task, Window, WindowHandle, div,
};
use jolt_ui::application_activation::ApplicationActivation;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::cloning::{CloneRequest, CloneState, Cloned, Cloning};
use crate::groups::GroupId;
use crate::no_project::NoProject;
use crate::project_sidebar::{ProjectSidebar, Shown};
use crate::terminal::closing::{self, Closing, Ending};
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
    /// In the order of the list.
    projects: Vec<Project>,
    front: Option<EntityId>,
    /// The list of them, which the one in front draws beside itself.
    sidebar: Entity<ProjectSidebar>,
    /// Those that aren't here yet.
    clones: Vec<Clone>,
    /// What shows while there is no project in front.
    empty: Option<Entity<NoProject>>,
    /// Reads the branches of the projects that are waiting.
    branches: Task<()>,
}

/// The app's properties with the folders of the open projects, and of the one that was in front last.
const OPEN: &str = "projects.open";
const FRONT: &str = "projects.front";

/// The projects that were open last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastOpen {
    /// Their folders, in the order of the list.
    pub folders: Vec<MachinePathBuf>,
    /// The one of them that was in front.
    pub front: Option<MachinePathBuf>,
}

impl gpui::Global for LastOpen {}

/// The projects that were open last. None if no Jolt has kept them yet.
pub fn last_open() -> Option<LastOpen> {
    let get = jolt_settings::AppProperties::get;
    let folders: Vec<_> = get(OPEN)?.as_array()?.iter().filter_map(|folder| Some(MachinePathBuf::from(folder.as_str()?))).collect();
    let front = get(FRONT).and_then(|front| Some(MachinePathBuf::from(front.as_str()?)));
    let front = front.filter(|front| folders.contains(front)).or_else(|| folders.first().cloned());
    Some(LastOpen { folders, front })
}

/// Has the window that opens next list the projects of `last`. Each loads once it is selected.
pub fn restore_projects(last: LastOpen, cx: &mut App) {
    cx.set_global(last);
}

/// The projects that the window which opens next lists, the one that was in front first.
pub(crate) fn restored(cx: &App) -> Vec<MachinePathBuf> {
    let Some(last) = cx.try_global::<LastOpen>() else { return Vec::new() };
    let behind = last.folders.iter().filter(|folder| Some(*folder) != last.front.as_ref());
    last.front.iter().chain(behind).cloned().collect()
}

struct Project {
    root: MachinePathBuf,
    /// The repository's own folder, if this is another worktree of it.
    main: Option<MachinePathBuf>,
    /// None while it is waiting ([`crate::OpenProject::is_waiting`]).
    workbench: Option<Entity<Workbench>>,
    /// What has the focus when the project comes to the front again.
    focused: Option<FocusHandle>,
}

impl Project {
    fn new(root: MachinePathBuf, workbench: Option<Entity<Workbench>>) -> Self {
        let main = crate::git::main_of(&root);
        Self { root, main, workbench, focused: None }
    }

    /// The project that it is in the list with.
    fn owner(&self) -> &MachinePath {
        self.main.as_deref().unwrap_or(&self.root)
    }

    fn id(&self) -> Option<EntityId> {
        Some(self.workbench.as_ref()?.entity_id())
    }
}

struct Clone {
    cloning: Entity<Cloning>,
    /// The project that was in front before it, if one was.
    before: Option<EntityId>,
    _done: Subscription,
}

impl ProjectsWindow {
    /// A window with the project at `root`, if there is one to show.
    pub(crate) fn new(root: Option<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        jolt_ui::window_header::on_close(window, cx, move |window, cx| {
            crate::closing::closes_after(window, |close, window| {
                let saved = move |is_saved, window: &mut Window, _: &mut App| close(is_saved, window);
                // Without a view there is nothing to save.
                _ = this.update(cx, |this, cx| this.prepare_to_close(window, cx, saved));
            })
        });
        cx.on_app_quit(|this, cx| {
            for clone in &this.clones {
                clone.cloning.read(cx).leave();
            }
            std::future::ready(())
        })
        .detach();
        // Before the projects change: a view hears only of what happens after it was made.
        let sidebar = cx.new(|cx| ProjectSidebar::new(window, cx));
        let restored = std::mem::take(cx.default_global::<LastOpen>()).folders;
        OpenProjects::wait(window.window_handle().window_id(), &restored, cx);
        let mut this = Self {
            projects: restored.into_iter().map(|root| Project::new(root, None)).collect(),
            front: None,
            sidebar,
            clones: Vec::new(),
            empty: None,
            branches: Task::ready(()),
        };
        this.read_branches(cx);
        // A server may have told that one is a worktree.
        cx.observe_global::<OpenProjects>(|this, cx| {
            for project in &mut this.projects {
                project.main = OpenProjects::main_of(&project.root, cx);
            }
        })
        .detach();
        // Someone may have changed them in the meantime.
        cx.observe_global::<ApplicationActivation>(|this, cx| {
            if ApplicationActivation::is_active(cx) {
                this.read_branches(cx);
            }
        })
        .detach();
        match root {
            Some(root) => {
                this.open(root, Showing::InFront, window, cx);
            }
            None => this.show_none(Task::ready(()), window, cx),
        }
        this
    }

    /// The window with projects, once there is one.
    pub(crate) fn find(cx: &App) -> Option<WindowHandle<Self>> {
        cx.windows().into_iter().find_map(|window| window.downcast::<Self>())
    }

    /// The workbench of the project in front.
    pub(crate) fn front(&self) -> Option<Entity<Workbench>> {
        self.project(self.front?)?.workbench.clone()
    }

    fn project(&self, id: EntityId) -> Option<&Project> {
        self.projects.iter().find(|project| project.id() == Some(id))
    }

    /// Reads the branches of the projects that are waiting, for the list.
    fn read_branches(&mut self, cx: &mut Context<Self>) {
        let waiting: Vec<_> =
            self.projects.iter().filter(|project| project.workbench.is_none()).map(|project| project.root.clone()).collect();
        if waiting.is_empty() {
            return;
        }
        let read = crate::project_branches::read(waiting.clone(), cx);
        self.branches = cx.spawn(async move |_, cx| {
            let Some(mut branches) = read.await else { return };
            let branches = waiting.into_iter().map(|root| (branches.remove(&root).map(SharedString::from), root));
            let branches = branches.map(|(branch, root)| (root, branch)).collect();
            cx.update(|cx| OpenProjects::have_branches(branches, cx));
        });
    }

    /// Opens the project at `root` unless it is.
    pub(crate) fn open(
        &mut self,
        root: MachinePathBuf,
        showing: Showing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Workbench> {
        let shows_nothing = self.shows_nothing(cx);
        let listed = self.projects.iter().position(|project| project.root == root);
        let open = listed.and_then(|index| self.projects[index].workbench.clone());
        let workbench = open.unwrap_or_else(|| {
            let before = window.focused(cx);
            let workbench = cx.new(|cx| Workbench::new(root.clone(), self.sidebar.clone(), window, cx));
            match listed {
                Some(index) => self.projects[index].workbench = Some(workbench.clone()),
                None => self.projects.push(Project::new(root.clone(), Some(workbench.clone()))),
            }
            self.keep_focus(workbench.entity_id(), before, window, cx);
            workbench
        });
        let was_cloned = self.shown_clone(cx).is_some_and(|clone| clone.read(cx).folder() == root);
        if showing != Showing::Behind || was_cloned || shows_nothing {
            self.show(workbench.entity_id(), window, cx);
        }
        self.clones.retain(|clone| clone.cloning.read(cx).folder() != root);
        self.list_clones(cx);
        if listed.is_none() {
            self.arrange(cx)
        } else {
            self.remember()
        }
        workbench
    }

    /// Shows a computer's home instead of a project. The projects stay open.
    pub(crate) fn show_home(&mut self, machine: Machine, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = self.shown(cx) == Shown::Home(machine.clone());
        self.leave_front(window, cx);
        if !is_shown {
            self.show_home_of(machine, Task::ready(()), window, cx);
        }
    }

    /// Shows this computer's home, as no project is in front. What a stopped clone leaves is gone once that has `ended`.
    fn show_none(&mut self, ended: Task<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_home_of(Machine::Local, ended, window, cx);
    }

    fn show_home_of(&mut self, machine: Machine, ended: Task<()>, window: &mut Window, cx: &mut Context<Self>) {
        let is_new = self.empty.is_none();
        let empty = self.empty.get_or_insert_with(|| cx.new(|cx| NoProject::new(self.sidebar.clone(), window, cx))).clone();
        if !is_new || machine != Machine::Local {
            empty.update(cx, |empty, cx| empty.show_home(machine, ended, window, cx));
        }
        self.list_clones(cx);
        self.remember();
        cx.notify();
    }

    /// Shows the page with all worktrees of the repository whose own folder is `main`. The projects stay open.
    pub(crate) fn show_worktrees(&mut self, main: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(|empty, window, cx| empty.show_worktrees(main, window, cx), window, cx);
    }

    /// Shows the page with what is in a group. The projects stay open.
    pub(crate) fn show_group(&mut self, id: GroupId, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(|empty, window, cx| empty.show_group(id, window, cx), window, cx);
    }

    fn show_page(
        &mut self,
        show: impl FnOnce(&mut NoProject, &mut Window, &mut Context<NoProject>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_front(window, cx);
        let empty = self.empty.get_or_insert_with(|| cx.new(|cx| NoProject::new(self.sidebar.clone(), window, cx))).clone();
        empty.update(cx, |empty, cx| show(empty, window, cx));
        self.list_clones(cx);
        self.remember();
        cx.notify();
    }

    /// What the window shows, if not a project.
    fn shown(&self, cx: &App) -> Shown {
        self.empty.as_ref().map_or(Shown::Project, |empty| empty.read(cx).shown(cx))
    }

    /// The clone that the window shows.
    fn shown_clone(&self, cx: &App) -> Option<Entity<Cloning>> {
        self.empty.as_ref()?.read(cx).clone_shown().cloned()
    }

    /// Whether the window shows no project, not one that is being cloned either, because none is loaded. The user may also have gone
    /// to this computer's home.
    fn shows_nothing(&self, cx: &App) -> bool {
        self.shown_clone(cx).is_none() && self.projects.iter().all(|project| project.workbench.is_none())
    }

    /// Clones a repository, which opens as a project then. One that goes into the same folder already is shown instead.
    pub(crate) fn clone_repository(&mut self, request: CloneRequest, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.clones.iter().find(|clone| clone.cloning.read(cx).folder() == request.folder);
        let same = same.map(|clone| (clone.cloning.entity_id(), matches!(clone.cloning.read(cx).state(), CloneState::Failed(_))));
        let id = match same {
            Some((id, false)) => id,
            _ => {
                if let Some((failed, _)) = same {
                    self.remove_clone(failed, window, cx);
                }
                let cloning = cx.new(|cx| Cloning::new(request, cx));
                let done = cx.subscribe(&cloning, |this, cloning, _: &Cloned, cx| {
                    let shows = this.shows_nothing(cx) || this.shown_clone(cx).as_ref() == Some(&cloning);
                    open_clone(&cloning, if shows { Showing::InFront } else { Showing::Behind }, cx);
                });
                let id = cloning.entity_id();
                self.clones.push(Clone { cloning, before: None, _done: done });
                id
            }
        };
        self.show_clone(id, window, cx);
    }

    /// Shows how far a clone is, or opens it once it is there.
    pub(crate) fn show_clone(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_clone(cx);
        let before = self.clones.iter().find(|clone| Some(&clone.cloning) == shown.as_ref()).and_then(|clone| clone.before);
        let before = self.front.or(before);
        let Some(clone) = self.clones.iter_mut().find(|clone| clone.cloning.entity_id() == id) else { return };
        let cloning = clone.cloning.clone();
        if shown.as_ref() != Some(&cloning) {
            clone.before = before;
            self.leave_front(window, cx);
            let empty = self.empty.get_or_insert_with(|| cx.new(|cx| NoProject::new(self.sidebar.clone(), window, cx))).clone();
            empty.update(cx, |empty, cx| empty.show_clone(cloning.clone(), window, cx));
            self.list_clones(cx);
            cx.notify();
        }
        if *cloning.read(cx).state() == CloneState::Done {
            open_clone(&cloning, Showing::InFront, cx);
        }
    }

    /// Stops a clone, or takes one off the list that failed. What the window showed before it is there again.
    pub(crate) fn remove_clone(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.clones.iter().position(|clone| clone.cloning.entity_id() == id) else { return };
        let shown = self.shown_clone(cx).is_some_and(|clone| clone.entity_id() == id);
        let clone = self.clones.remove(index);
        let ended = clone.cloning.update(cx, |clone, _| clone.stop());
        self.list_clones(cx);
        if !shown {
            ended.detach();
        } else {
            let known = |before| self.project(before).map(|project| project.root.clone());
            match clone.before.and_then(|before| known(before).or_else(|| self.nearest(self.projects.len(), cx))) {
                Some(before) => {
                    ended.detach();
                    self.open(before, Showing::InFront, window, cx);
                }
                None => self.show_none(ended, window, cx),
            }
        }
        cx.notify();
    }

    /// Tells the list of projects which are being cloned, and what the window shows without a project.
    fn list_clones(&self, cx: &mut Context<Self>) {
        let clones: Vec<_> = self.clones.iter().map(|clone| clone.cloning.clone()).collect();
        let shown = self.shown(cx);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_clones(clones, shown, cx));
    }

    /// Puts the project at `root` above or `below` another one in the list, along with the worktrees that are below it.
    fn move_project(&mut self, root: &MachinePath, other: &MachinePath, below: bool, cx: &mut Context<Self>) {
        if crate::pinned::move_pinned(root, other, below) {
            return self.arrange(cx);
        }
        let (moved, mut others): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.projects).into_iter().partition(|project| project.owner() == root);
        let is_other = |project: &Project| project.owner() == other;
        let place = if below { others.iter().rposition(is_other).map(|last| last + 1) } else { others.iter().position(is_other) };
        let place = place.unwrap_or(others.len());
        drop(others.splice(place..place, moved));
        self.projects = others;
        self.arrange(cx);
    }

    /// Puts the projects in the order of the list: those in groups first, then the pinned ones, and worktrees after the repository's own
    /// folder.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let mut placed = crate::groups::Groups::load().projects(None);
        placed.extend(crate::pinned::pinned());
        let owners: Vec<MachinePathBuf> = self.projects.iter().map(|project| project.owner().to_owned()).collect();
        self.projects.sort_by_key(|project| {
            // The scratch files are over the projects.
            let is_project = !crate::scratches::is_place(&project.root);
            let place = |roots: &[MachinePathBuf]| roots.iter().position(|root| root == project.owner()).unwrap_or(usize::MAX);
            (is_project, place(&placed), place(&owners), project.main.is_some())
        });
        OpenProjects::arrange(self.projects.iter().map(|project| project.root.as_path()), cx);
        self.remember();
    }

    /// Lists the projects at `roots` as open ones. Each loads once it is selected, as after a start.
    fn open_waiting(&mut self, mut roots: Vec<MachinePathBuf>, window: &Window, cx: &mut Context<Self>) {
        roots.retain(|root| crate::files::exists(root, cx) && self.projects.iter().all(|project| project.root != *root));
        OpenProjects::wait(window.window_handle().window_id(), &roots, cx);
        self.projects.extend(roots.into_iter().map(|root| Project::new(root, None)));
        self.arrange(cx);
        self.read_branches(cx);
    }

    /// Keeps which projects are open for the next start.
    fn remember(&self) {
        let keep = |key: &str, value: serde_json::Value| {
            if jolt_settings::AppProperties::get(key).as_ref() != Some(&value) {
                jolt_settings::AppProperties::set(key, value);
            }
        };
        keep(OPEN, self.projects.iter().map(|project| project.root.to_stored()).collect());
        if let Some(front) = self.front.and_then(|front| self.project(front)) {
            keep(FRONT, front.root.to_stored().into());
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
        if let Some(project) = self.projects.iter_mut().find(|project| project.id() == Some(id)) {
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
        self.leave_front(window, cx);
        if let Some(empty) = self.empty.take() {
            empty.update(cx, |empty, cx| empty.left(cx));
            self.list_clones(cx);
        }
        self.front = Some(id);
        OpenProjects::show(id, cx);
        let Some(project) = self.projects.iter_mut().find(|project| project.id() == Some(id)) else { return };
        jolt_editor::FindHistory::project_shown(window.window_handle().window_id(), &project.root, cx);
        let focused = project.focused.take();
        if let Some(workbench) = project.workbench.clone() {
            workbench.update(cx, |workbench, cx| workbench.came_to_front(focused, window, cx));
        }
        self.remember();
        cx.notify();
    }

    /// The project in front isn't there from now on.
    fn leave_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The list isn't part of the project.
        let focused = self.sidebar.update(cx, |list, cx| list.gives_back(window, cx)).unwrap_or_else(|| window.focused(cx));
        let Some(front) = self.front.take() else { return };
        if let Some(root) = self.project(front).map(|project| project.root.clone()) {
            jolt_settings::recent_projects::project_opened(&root);
        }
        OpenProjects::hide(front, cx);
        let Some(last) = self.projects.iter_mut().find(|project| project.id() == Some(front)) else { return };
        last.focused = focused;
        if let Some(workbench) = last.workbench.clone() {
            workbench.update(cx, |workbench, cx| workbench.left_front(window, cx));
        }
    }

    /// The focus goes to what the window shows.
    fn focus_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workbench) = self.front() {
            workbench.update(cx, |workbench, cx| workbench.activate_editor(window, cx));
        } else if let Some(empty) = &self.empty {
            empty.update(cx, |empty, cx| empty.take_focus(window, cx));
        }
    }

    /// The project to show instead of the one at `index`: the one after it, or else the one before it. One that is waiting only if
    /// there is no other. Without a project it is this computer's home, not the scratch files.
    fn nearest(&self, index: usize, cx: &App) -> Option<MachinePathBuf> {
        let near = || self.projects.iter().skip(index + 1).chain(self.projects.iter().take(index).rev());
        let near = || near().filter(|project| !crate::scratches::is_place(&project.root));
        let found = near()
            .find(|project| project.workbench.is_some())
            .or_else(|| near().find(|project| crate::files::exists(&project.root, cx)))?;
        Some(found.root.clone())
    }

    /// Closes the project at `root` once its files are saved. Another one comes to the front then ([`Self::nearest`]). After the
    /// last one the window shows ways to open another. `then` hears whether all was saved.
    pub(crate) fn close(
        &mut self,
        root: &MachinePath,
        terminals: Terminals,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(bool, &mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let roots = vec![root.to_owned()];
        if terminals == Terminals::KeepRunning || !closing::concerns(&roots, cx) {
            return self.close_asked(root, Ending::default(), window, cx, then);
        }
        let (this, handle, root) = (cx.weak_entity(), window.window_handle(), root.to_owned());
        let asked = move |ending: Option<Ending>, cx: &mut App| {
            let go_on = move |_: gpui::AnyView, window: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| match ending {
                    Some(ending) => this.close_asked(&root, ending, window, cx, then),
                    None => then(false, this, window, cx),
                })
            };
            handle.update(cx, go_on).ok();
        };
        closing::ask(roots, Closing::Project, handle, cx, asked);
    }

    /// The same after the user was asked about running programs. `ending` ends once the files are saved.
    fn close_asked(
        &mut self,
        root: &MachinePath,
        ending: Ending,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(bool, &mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let project = self.projects.iter().find(|project| project.root == root);
        let Some(workbench) = project.and_then(|project| project.workbench.clone()) else {
            ending.end(cx).detach();
            self.close_saved(root, window, cx);
            return then(true, self, window, cx);
        };
        let (this, handle, root) = (cx.weak_entity(), window.window_handle(), root.to_owned());
        let saved = move |is_saved, _: &mut Window, cx: &mut App| {
            // This view may be the one that is updated.
            cx.defer(move |cx| {
                let end = |window: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        if is_saved {
                            ending.end(cx).detach();
                            this.close_saved(&root, window, cx);
                        }
                        then(is_saved, this, window, cx);
                    })
                };
                handle.update(cx, |_, window, cx| end(window, cx).ok()).ok();
            });
        };
        workbench.update(cx, |workbench, cx| workbench.prepare_to_close(window, cx, saved));
    }

    fn close_saved(&mut self, root: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.projects.iter().position(|project| project.root == root) else { return };
        match self.projects[index].workbench.clone() {
            Some(workbench) => {
                if self.front == Some(workbench.entity_id()) {
                    match self.nearest(index, cx) {
                        Some(next) => _ = self.open(next, Showing::InFront, window, cx),
                        None => self.leave_front(window, cx),
                    }
                }
            }
            None => OpenProjects::stopped_waiting(root, cx),
        }
        let closed = self.projects.iter().position(|project| project.root == root).map(|index| self.projects.remove(index));
        if let Some(workbench) = closed.and_then(|project| project.workbench) {
            // It isn't among the open ones from now on, though something may still hold it.
            workbench.update(cx, |workbench, cx| workbench.closed(cx));
        }
        match self.front.is_none() && self.empty.is_none() {
            true => self.show_none(Task::ready(()), window, cx),
            false => self.remember(),
        }
        cx.notify();
    }

    /// Asks about running programs and saves the files of all projects before the window closes, up to one that stays unsaved. `then` hears
    /// whether the window can close.
    fn prepare_to_close(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(bool, &mut Window, &mut App) + 'static) {
        let loaded: Vec<_> = self.projects.iter().filter_map(|project| project.workbench.clone()).collect();
        let roots: Vec<_> = self.projects.iter().map(|project| project.root.clone()).collect();
        if !closing::concerns(&roots, cx) {
            return prepare_each(loaded.into_iter(), window, cx, Box::new(then));
        }
        let handle = window.window_handle();
        let asked = move |ending: Option<Ending>, cx: &mut App| {
            let is_going_on = ending.is_some();
            let saved = move |is_saved: bool, window: &mut Window, cx: &mut App| match ending {
                Some(ending) if is_saved => {
                    let ended = ending.end(cx);
                    window
                        .spawn(cx, async move |cx| {
                            ended.await;
                            cx.update(|window, cx| then(true, window, cx)).ok();
                        })
                        .detach();
                }
                _ => then(false, window, cx),
            };
            handle
                .update(cx, |_, window, cx| match is_going_on {
                    true => prepare_each(loaded.into_iter(), window, cx, Box::new(saved)),
                    false => saved(false, window, cx),
                })
                .ok();
        };
        closing::ask(roots, Closing::Jolt, handle, cx, asked);
    }
}

fn prepare_each(
    mut projects: std::vec::IntoIter<Entity<Workbench>>,
    window: &mut Window,
    cx: &mut App,
    then: Box<dyn FnOnce(bool, &mut Window, &mut App)>,
) {
    let Some(project) = projects.next() else { return then(true, window, cx) };
    let next = |is_saved, window: &mut Window, cx: &mut App| match is_saved {
        true => prepare_each(projects, window, cx, then),
        false => then(false, window, cx),
    };
    project.update(cx, |project, cx| project.prepare_to_close(window, cx, next));
}

impl Render for ProjectsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::project_sidebar::fit(window, cx);
        div().size_full().children(self.front()).children(self.empty.clone())
    }
}

/// Brings the open project at `root` to the front of its window, and that one to the front of the others. Whether it is open.
pub(crate) fn activate(root: &MachinePath, cx: &mut App) -> bool {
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

/// Opens the project that `cloning` has brought. It leaves the list of clones then.
fn open_clone(cloning: &Entity<Cloning>, showing: Showing, cx: &mut App) {
    let folder = cloning.read(cx).folder().to_owned();
    // Not in the window's update.
    cx.defer(move |cx| crate::open_project(folder, showing, |_, _, _| {}, cx));
}

/// Runs `run` for the window with projects, once it has ended what it is doing.
pub(crate) fn with_window(cx: &mut App, run: impl FnOnce(&mut ProjectsWindow, &mut Window, &mut Context<ProjectsWindow>) + 'static) {
    cx.defer(move |cx| {
        let Some(window) = ProjectsWindow::find(cx) else { return };
        if let Err(error) = window.update(cx, run) {
            log::error!("cannot reach the window with projects: {error}");
        }
    });
}

/// Asks what to clone, over the window with projects.
pub fn clone_repository(cx: &mut App) {
    with_window(cx, |_, window, cx| {
        if !jolt_ui::dialog::has_modal(cx) {
            crate::clone_dialog::show(&Machine::Local, None, window, cx);
        }
    });
}

/// Shows a computer's home.
pub(crate) fn show_home(machine: Machine, cx: &mut App) {
    with_window(cx, |this, window, cx| this.show_home(machine, window, cx));
}

/// Shows the scratch files.
pub(crate) fn show_scratch(cx: &mut App) {
    if let Some(folder) = crate::scratches::place() {
        cx.defer(move |cx| crate::open_project(folder, Showing::InFront, |_, _, _| {}, cx));
    }
}

/// Shows the scratch files, and opens the one at `path`.
pub(crate) fn show_scratch_file(path: MachinePathBuf, cx: &mut App) {
    if let Some(folder) = crate::scratches::place() {
        let open = |workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            workbench.open_file_at(path, None, 0, window, cx);
        };
        cx.defer(move |cx| crate::open_project(folder, Showing::InFront, open, cx));
    }
}

/// Shows the scratch files, and asks for the language of a new one.
pub(crate) fn new_scratch_file(cx: &mut App) {
    if let Some(folder) = crate::scratches::place() {
        let ask = |workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>| {
            workbench.new_scratch_file(None, false, window, cx);
        };
        cx.defer(move |cx| crate::open_project(folder, Showing::InFront, ask, cx));
    }
}

/// Shows the page with all worktrees of the repository whose own folder is `main`.
pub(crate) fn show_worktrees(main: MachinePathBuf, cx: &mut App) {
    with_window(cx, |this, window, cx| this.show_worktrees(main, window, cx));
}

/// Shows the page with what is in a group.
pub(crate) fn show_group(id: GroupId, cx: &mut App) {
    with_window(cx, move |this, window, cx| this.show_group(id, window, cx));
}

/// Shows how far the clone is, or opens it once it is there.
pub(crate) fn show_clone(id: EntityId, cx: &mut App) {
    with_window(cx, move |this, window, cx| this.show_clone(id, window, cx));
}

/// Stops the clone, or takes it off the list if it failed.
pub(crate) fn remove_clone(id: EntityId, cx: &mut App) {
    with_window(cx, move |this, window, cx| this.remove_clone(id, window, cx));
}

/// Asks what to clone instead of the one that failed, which stays in the list until then.
pub(crate) fn edit_clone(cloning: &Entity<Cloning>, cx: &mut App) {
    let (id, request) = (cloning.entity_id(), cloning.read(cx).request().clone());
    with_window(cx, move |_, window, cx| {
        if !jolt_ui::dialog::has_modal(cx) {
            crate::clone_dialog::show(&request.folder.machine(), Some((id, request)), window, cx);
        }
    });
}

/// The list of projects in the window, for the debug port.
pub fn describe_sidebar(cx: &App) -> Vec<String> {
    let sidebar = ProjectsWindow::find(cx).and_then(|window| Some(window.read(cx).ok()?.sidebar.clone()));
    sidebar.map(|sidebar| sidebar.read(cx).describe(cx)).unwrap_or_default()
}

/// The rows of the Project view of the project in front, for the debug port.
pub fn describe_project_view(cx: &App) -> Vec<String> {
    let project = cx.try_global::<OpenProjects>().and_then(|projects| projects.0.iter().find(|project| project.in_front));
    let workbench = project.and_then(|project| project.workbench.upgrade());
    workbench.map(|workbench| workbench.read(cx).project_view.read(cx).describe(cx)).unwrap_or_default()
}

/// What the window shows without a project in front, for the debug port; nothing with one.
pub fn describe_empty(cx: &App) -> Vec<String> {
    let empty = ProjectsWindow::find(cx).and_then(|window| window.read(cx).ok()?.empty.clone());
    empty.map(|empty| empty.read(cx).describe(cx)).unwrap_or_default()
}

/// The window that the project at `root` is open in.
pub(crate) fn window_of(root: &MachinePath, cx: &App) -> Option<WindowHandle<ProjectsWindow>> {
    AnyWindowHandle::downcast(&crate::project_window(root, cx)?)
}

/// The focus goes to the list of projects, which shows then.
pub fn focus_project_list(cx: &mut App) {
    with_window(cx, |this, window, cx| this.sidebar.update(cx, |list, cx| list.take_focus(window, cx)));
}

/// The focus goes from the list to what the window shows.
pub(crate) fn focus_shown(cx: &mut App) {
    with_window(cx, |this, window, cx| this.focus_shown(window, cx));
}

/// Opens what the user dropped on the window without a project or on the list, as if the file manager had asked for it.
pub(crate) fn open_dropped(files: &gpui::ExternalPaths, cx: &mut App) {
    let paths = files.paths().iter().cloned().map(Into::into).collect();
    // Linux desktops keep the focus where the drag began, and tell in a notification that Jolt wants it.
    let focus = !cfg!(target_os = "linux");
    cx.defer(move |cx| {
        if let Err(error) = crate::open_external(paths, crate::Origin::FileManager, focus, cx) {
            crate::show_error(error, cx);
        }
    });
}

/// Keeps a project at the top of the list, open or not, or lets it go.
pub(crate) fn set_pinned(root: MachinePathBuf, on: bool, cx: &mut App) {
    crate::pinned::set_pinned(&root, on);
    with_window(cx, |this, _, cx| this.arrange(cx));
}

/// Puts the open projects in the order of the list after its groups have changed.
pub(crate) fn arrange(cx: &mut App) {
    with_window(cx, |this, _, cx| this.arrange(cx));
}

/// Neither a group nor a pin keeps the project at `root` in the list any more.
pub(crate) fn give_up_place(root: MachinePathBuf, cx: &mut App) {
    let mut groups = crate::groups::Groups::load();
    if groups.take_out(&root) {
        groups.store();
    }
    set_pinned(root, false, cx);
}

/// Lists the projects at `roots` as open ones.
pub(crate) fn open_waiting(roots: Vec<MachinePathBuf>, cx: &mut App) {
    with_window(cx, |this, window, cx| this.open_waiting(roots, window, cx));
}

/// Has the user name a new group of projects, in the list.
pub fn new_group(cx: &mut App) {
    with_window(cx, |this, window, cx| this.sidebar.update(cx, |list, cx| list.new_group(None, None, &Machine::Local, window, cx)));
}

/// Puts the project at `root` above or `below` another one in the list.
pub(crate) fn move_project(root: MachinePathBuf, other: MachinePathBuf, below: bool, cx: &mut App) {
    with_window(cx, move |this, _, cx| this.move_project(&root, &other, below, cx));
}

/// What closing a project does to its terminals.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Terminals {
    /// See [`closing`].
    Ask,
    KeepRunning,
}

/// `CloseProjectsActionBase`: closes the projects at `roots`, each once its files are saved.
pub(crate) fn close_projects(roots: Vec<MachinePathBuf>, cx: &mut App) {
    close_projects_then(roots, Terminals::Ask, cx, |_| {});
}

/// The same, and goes on once each is closed or stays open.
pub(crate) fn close_projects_then(
    mut roots: Vec<MachinePathBuf>,
    terminals: Terminals,
    cx: &mut App,
    then: impl FnOnce(&mut App) + 'static,
) {
    cx.defer(move |cx| {
        // The one in front last, so that none comes to the front only to be closed.
        roots.sort_by_key(|root| OpenProjects::at(root, cx).map(|project| project.in_front));
        close_next(roots.into_iter(), terminals, cx, Box::new(then));
    });
}

fn close_next(mut roots: std::vec::IntoIter<MachinePathBuf>, terminals: Terminals, cx: &mut App, then: Box<dyn FnOnce(&mut App)>) {
    let (Some(root), Some(window)) = (roots.next(), ProjectsWindow::find(cx)) else { return then(cx) };
    let closed = window.update(cx, |this, window, cx| {
        this.close(&root, terminals, window, cx, move |_, _, _, cx| cx.defer(move |cx| close_next(roots, terminals, cx, then)));
    });
    if let Err(error) = closed {
        log::error!("cannot close the project at {}: {error}", root.display());
    }
}

/// Quits Jolt after the user was asked about running programs, and once all files are saved.
pub fn quit(cx: &mut App) {
    /// Whether the user is being asked.
    #[derive(Default)]
    struct Quitting(bool);
    impl gpui::Global for Quitting {}

    if std::mem::replace(&mut cx.default_global::<Quitting>().0, true) {
        return;
    }
    let asked = |ending: Option<Ending>, cx: &mut App| {
        cx.set_global(Quitting(false));
        let Some(ending) = ending else { return };
        crate::save_all(cx, move |is_saved, cx| {
            if is_saved {
                let ended = ending.end(cx);
                cx.spawn(async move |cx| {
                    ended.await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
    };
    cx.defer(move |cx| {
        let roots = crate::open_project_folders(cx);
        match ProjectsWindow::find(cx) {
            Some(window) if closing::concerns(&roots, cx) => closing::ask(roots, Closing::Jolt, window.into(), cx, asked),
            _ => asked(Some(Ending::default()), cx),
        }
    });
}
