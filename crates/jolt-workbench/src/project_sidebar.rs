//! The open projects at the left of the window, beside the one in front. Jolt's own: IntelliJ has a window for each project.
//!
//! It is open, with a line for each project in an island, folded to their icons, or hidden. One button of the main toolbar goes
//! between them.

use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId, Entity, EntityId, FocusHandle, Focusable, FontWeight, HighlightStyle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Window, canvas, div, px,
};
use jolt_settings::AppProperties;
use jolt_ui::balloon::Position;
use jolt_ui::colored_text::{Fragment, fragments_width, search_match};
use jolt_ui::current_theme::{
    islands, main_toolbar as toolbar_theme, popup, tool_window, tool_window::stripe, tree, window as window_theme,
};
use jolt_ui::fonts::small_font_size;
use jolt_ui::got_it_tooltip::{self, GotItTooltip};
use jolt_ui::help_tooltip::{Alignment, HelpTooltip, PopupPanel};
use jolt_ui::icons::general;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::press::Releases;
use jolt_ui::row_dragging::{self, RowDragging, RowDrops, RowOwner};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::splitter::{DividerDrag, DividerMove, DividerZone, MOUSE_ZONE};
use jolt_ui::{ActionButton, ActiveTheme, DropPlace, Theme, icon};

use crate::cloning::{CloneState, Cloning};
use crate::island::{IslandCorners, island};
use crate::main_toolbar::{ToolbarWidget, WidgetClick, project_avatar};
use crate::{OpenProject, OpenProjects, context_menus, projects_window};

/// How the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarState {
    /// The projects by name.
    Open,
    /// Their icons only.
    Folded,
    Hidden,
}

impl SidebarState {
    /// Each with its name in the settings and in the menu.
    const ALL: [(Self, &str, &str); 3] =
        [(Self::Open, "open", "Names"), (Self::Folded, "folded", "Icons Only"), (Self::Hidden, "hidden", "Hidden")];

    /// The one that an action of `ProjectListGroup` shows.
    pub(crate) fn of_action(id: &str) -> Option<Self> {
        id.strip_prefix("ProjectList.").and_then(Self::named)
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().find(|(_, known, _)| *known == name).map(|(state, ..)| *state)
    }
}

/// How wide the list is open, until its edge is dragged, and folded.
const WIDTH: f32 = 278.;
const RAIL_WIDTH: f32 = 50.;
/// The least width that has room for the list's buttons in the toolbar, after the window's buttons or the main menu's.
const LEAST_WIDTH: f32 = 200.;
/// The part of the window that it can take at most.
const MOST: f32 = 0.5;
/// The room between the open list and the window's edges.
const EDGE: f32 = 6.;
/// The room at the sides of the lines in the list, and in them.
pub(crate) const PADDING: f32 = 8.;
/// A line in the list.
const ROW_HEIGHT: f32 = 26.;
const ROW_ICON: i32 = 18;
/// A project in the folded list.
const CELL: (f32, f32) = (36., 34.);
const CELL_ICON: i32 = 24;
/// The header that the list has where the toolbar has no room for its buttons.
const HEADER_HEIGHT: f32 = 34.;

/// The property the state is stored under.
const PROPERTY: &str = "projects.sidebar";
const WIDTH_PROPERTY: &str = "projects.sidebar.width";

struct Settings {
    state: SidebarState,
    /// How wide the open list is, if the window has room for it.
    width: f32,
    window_width: f32,
    /// Where the button that opens and folds it is in the window.
    toggle: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The debug port leaves the list and its button out of the window, for comparing the rest with IntelliJ.
    is_left_out: bool,
}

impl gpui::Global for Settings {}

fn load(cx: &mut App) {
    if !cx.has_global::<Settings>() {
        let stored = AppProperties::get(PROPERTY).and_then(|state| SidebarState::named(state.as_str()?));
        let width = AppProperties::get(WIDTH_PROPERTY).and_then(|width| width.as_f64()).map_or(WIDTH, |width| width as f32);
        let state = stored.unwrap_or(SidebarState::Folded);
        cx.set_global(Settings { state, width, window_width: f32::INFINITY, toggle: Rc::default(), is_left_out: false });
    }
}

/// How the list shows in a project's window; none while there is no place for it, as in presentation mode.
pub fn state(cx: &App) -> Option<SidebarState> {
    let settings = cx.try_global::<Settings>()?;
    let has_place =
        !settings.is_left_out && !jolt_ui::ide_scale::is_presentation_mode(cx) && !jolt_editor::ViewMode::get(cx).distraction_free;
    has_place.then_some(settings.state)
}

/// Shows the list another way, or with none leaves it out until Jolt ends.
pub fn set_state(state: Option<SidebarState>, cx: &mut App) {
    load(cx);
    let settings = cx.global_mut::<Settings>();
    settings.is_left_out = state.is_none();
    if let Some(state) = state {
        settings.state = state;
        let name = SidebarState::ALL.iter().find(|(known, ..)| *known == state).map(|(_, name, _)| *name);
        AppProperties::set(PROPERTY, name.into());
    }
    crate::main_menu::rebuild(cx);
    cx.refresh_windows();
}

/// The button goes between the names and the icons, and brings a hidden list back.
pub(crate) fn toggle(cx: &mut App) {
    let next = if state(cx) == Some(SidebarState::Open) { SidebarState::Folded } else { SidebarState::Open };
    set_state(Some(next), cx);
}

/// The button for [`toggle`], which [`show_hint`] points at.
pub(crate) fn pointed_at(button: impl IntoElement, cx: &App) -> Div {
    let place = cx.try_global::<Settings>().map(|settings| settings.toggle.clone());
    let place =
        place.map(|place| canvas(move |bounds, _, _| place.set(Some(bounds)), |_, _, _, _| {}).absolute().top_0().left_0().size_full());
    div().relative().child(button).children(place)
}

/// The list while it has the focus.
pub(crate) const KEY_CONTEXT: &str = "ProjectList";

pub(crate) const HINT: &str = "projects.sidebar.names";

/// Says once what the folded list is and how it opens, unless the user has found that out.
pub(crate) fn show_hint(window: &Window, cx: &mut App) {
    if AppProperties::get(PROPERTY).is_some() {
        return;
    }
    // Without the main toolbar the icons are under the button, which the hint would cover.
    let has_toolbar = |cx: &App| crate::workbench::frame_option("ViewToolBar", cx) == Some(true);
    let hint = GotItTooltip::new(HINT, "Your open projects are at the left as icons. This button shows their names.")
        .header("Projects")
        .position(if has_toolbar(cx) { Position::Below } else { Position::AtRight });
    let target = move |_: &Window, cx: &App| {
        let button = cx.try_global::<Settings>()?.toggle.get()?;
        let place =
            if has_toolbar(cx) { gpui::point(button.center().x, button.bottom()) } else { gpui::point(button.right(), button.center().y) };
        (state(cx) == Some(SidebarState::Folded)).then_some(place)
    };
    got_it_tooltip::show_once(hint, Rc::new(target), window, cx);
}

/// Whether the list shows the projects' icons only.
pub(crate) fn is_folded(cx: &App) -> bool {
    state(cx) == Some(SidebarState::Folded)
}

/// The room the list takes at the window's left.
pub fn width(cx: &App) -> Pixels {
    px(match state(cx) {
        Some(SidebarState::Open) => open_width(cx),
        Some(SidebarState::Folded) => RAIL_WIDTH,
        _ => 0.,
    })
}

fn open_width(cx: &App) -> f32 {
    cx.try_global::<Settings>().map_or(WIDTH, |settings| settings.width.min(settings.window_width * MOST).max(LEAST_WIDTH).round())
}

/// The list leaves room for the rest of the `window`. Call it before anything is laid out beside the list.
pub(crate) fn fit(window: &Window, cx: &mut App) {
    let width = f32::from(window.viewport_size().width);
    if cx.try_global::<Settings>().is_some_and(|settings| settings.window_width != width) {
        cx.global_mut::<Settings>().window_width = width;
    }
}

/// The list at the left of `rest`. Dragging the edge of the open one changes its width, and a double click there gives it the
/// width it had at first.
pub(crate) fn beside_list(sidebar: Entity<ProjectSidebar>, rest: impl IntoElement, cx: &App) -> Div {
    let edge = (state(cx) == Some(SidebarState::Open)).then(|| {
        let edge = open_width(cx);
        let moved = |drag: &DividerDrag, window: &mut Window, cx: &mut App| {
            let is_centered = drag.by == DividerMove::Centered;
            cx.global_mut::<Settings>().width = if is_centered { WIDTH } else { (drag.at.x - drag.bounds.left()).into() };
            // What it came to within the limits.
            let width = open_width(cx);
            cx.global_mut::<Settings>().width = width;
            if drag.by != DividerMove::Dragged {
                AppProperties::set(WIDTH_PROPERTY, width.into());
            }
            window.refresh();
        };
        // As around the edge of a docked tool window.
        let zone = edge - MOUSE_ZONE / 2.0..edge + MOUSE_ZONE / 2. + 1.;
        DividerZone::new("project-sidebar-edge", false, zone.clone(), moved).centered_by_clicks_on(zone)
    });
    div().relative().flex().flex_1().min_h_0().child(sidebar).child(rest).children(edge)
}

/// What the main toolbar has of the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ToolbarPart {
    None,
    /// The button that opens and folds it.
    Toggle,
    /// All its buttons, over the open list, up to where that ends.
    Header(f32),
}

impl ToolbarPart {
    /// `has_menus` is whether the main menu's names are at the left of the toolbar, where they leave no room over the list.
    pub(crate) fn new(has_menus: bool, cx: &App) -> Self {
        match state(cx) {
            Some(SidebarState::Open) if has_menus => Self::None,
            Some(SidebarState::Open) => Self::Header(open_width(cx)),
            Some(_) => Self::Toggle,
            None => Self::None,
        }
    }
}

/// What the button that opens and folds the list does.
pub(crate) fn toggle_text(cx: &App) -> &'static str {
    if state(cx) == Some(SidebarState::Open) { "Show Icons Only" } else { "Show Projects" }
}

pub(crate) const ADD_TEXT: &str = "Open or Create a Project";

/// How the list shows, as a menu.
pub(crate) fn state_menu(cx: &App) -> Vec<MenuEntry> {
    let now = state(cx);
    let item = |(state, name, text): &(SidebarState, &str, &'static str)| {
        let icon = if now == Some(*state) { MenuIcon::Checked } else { MenuIcon::Unchecked };
        MenuEntry::Item(MenuItem { icon, ..MenuItem::new(format!("{STATE_ITEM}{name}"), *text) })
    };
    SidebarState::ALL.iter().map(item).collect()
}

const STATE_ITEM: &str = "projects:";

pub(crate) fn state_chosen(id: &str, cx: &mut App) {
    if let Some(state) = id.strip_prefix(STATE_ITEM).and_then(SidebarState::named) {
        set_state(Some(state), cx);
    }
}

/// The ways to get another project into the list.
pub(crate) fn add_menu() -> Vec<MenuEntry> {
    let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
    vec![item("OpenFile", "Open Folder\u{2026}"), item("Clone", "Clone Repository\u{2026}")]
}

pub(crate) fn add_chosen(id: &str, cx: &mut App) {
    match id {
        "OpenFile" => crate::open_project_with_chooser(cx),
        "Clone" => projects_window::clone_repository(cx),
        _ => {}
    }
}

/// How this computer is called.
pub(crate) fn this_computer() -> &'static str {
    match std::env::consts::OS {
        "macos" => "This Mac",
        "windows" => "This PC",
        _ => "This Computer",
    }
}

/// The same within a sentence.
pub(crate) fn this_computer_in_text() -> &'static str {
    match std::env::consts::OS {
        "macos" => "this Mac",
        "windows" => "this PC",
        _ => "this computer",
    }
}

/// A project in the list.
#[derive(Clone, PartialEq)]
struct Row {
    root: PathBuf,
    name: SharedString,
    /// Its branch, unless that goes without saying.
    branch: Option<SharedString>,
    color: usize,
    in_front: bool,
}

impl Row {
    fn new(project: &OpenProject, cx: &App) -> Option<Self> {
        let (branch, color) = if project.is_waiting {
            (project.branch.clone(), crate::project_widget::color_of(&project.root))
        } else {
            let workbench = project.workbench.upgrade()?;
            let toolbar = workbench.read(cx).toolbar();
            (toolbar.branch.as_ref().map(|branch| branch.text.clone()), toolbar.color_index())
        };
        Some(Self {
            root: project.root.clone(),
            name: project.name.clone(),
            branch: branch.filter(|branch| tells_apart(branch, &project.name)),
            color,
            in_front: project.in_front,
        })
    }
}

/// A project in the list that is being cloned.
#[derive(Clone, PartialEq)]
struct CloneRow {
    cloning: Entity<Cloning>,
    name: SharedString,
    root: PathBuf,
    color: usize,
    status: SharedString,
    state: CloneState,
    in_front: bool,
}

/// Whether a project's branch says more than its name does: most are on the main one.
fn tells_apart(branch: &str, name: &str) -> bool {
    !matches!(branch, "" | "main" | "master") && branch != name
}

pub struct ProjectSidebar {
    rows: Vec<Row>,
    /// Those that aren't here yet, after the others.
    clones: Vec<CloneRow>,
    watched_clones: Vec<Subscription>,
    /// How many of the recent projects aren't open.
    closed: usize,
    /// What the rows show of the projects.
    watched: HashMap<EntityId, Subscription>,
    /// Whether the projects of this computer are folded under its name.
    is_shut: bool,
    frame: Option<SidebarFrame>,
    scroll: ScrollHandle,
    scrollbar: gpui::Entity<Scrollbar>,
    dragging: RowDragging,
    focus: FocusHandle,
    /// What had the focus before the list, if an action brought it here.
    came_from: Option<FocusHandle>,
    /// The line that the keys go to: a project, or after them one that is being cloned.
    lead: usize,
    /// Typing goes to the line that has the text.
    search: SpeedSearch,
    menu: ContextMenu,
    _projects: Subscription,
}

/// What the list needs to know of the frame around it.
#[derive(Clone)]
pub(crate) struct SidebarFrame {
    pub corners: IslandCorners,
    /// How opaque the parts around the islands are.
    pub opacity: f32,
    /// Whether the main toolbar has the list's buttons.
    pub has_header: bool,
    /// What a press on one of the list's own buttons does.
    pub on_widget: WidgetClick,
}

impl ProjectSidebar {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        load(cx);
        let scroll = ScrollHandle::new();
        let mut dragging = RowDragging::default();
        // Above or below any other.
        dragging.set_drops(RowDrops::new(|_, _, _| false, |_, _, _, _| true));
        let mut this = Self {
            rows: Vec::new(),
            clones: Vec::new(),
            watched_clones: Vec::new(),
            closed: 0,
            watched: HashMap::new(),
            is_shut: false,
            frame: None,
            scrollbar: scrollbar::for_handle(&scroll, cx),
            scroll,
            dragging,
            focus: cx.focus_handle(),
            came_from: None,
            lead: 0,
            search: SpeedSearch::new(Comparator::DEFAULT),
            menu: ContextMenu::default(),
            _projects: cx.observe_global::<OpenProjects>(Self::update),
        };
        this.update(cx);
        this
    }

    pub(crate) fn set_frame(&mut self, frame: SidebarFrame) {
        self.frame = Some(frame);
    }

    /// The projects that are being cloned, and which of them the window shows.
    pub(crate) fn set_clones(&mut self, clones: Vec<Entity<Cloning>>, shown: Option<EntityId>, cx: &mut Context<Self>) {
        let same = clones.iter().eq(self.clones.iter().map(|row| &row.cloning));
        if !same {
            self.watched_clones = clones.iter().map(|clone| cx.observe(clone, |this, _, cx| this.update_clones(cx))).collect();
        }
        let row = |cloning: Entity<Cloning>| {
            let clone = cloning.read(cx);
            CloneRow {
                name: clone.name().clone(),
                root: clone.folder().to_owned(),
                color: crate::project_widget::color_of(clone.folder()),
                status: clone.status(),
                state: clone.state().clone(),
                in_front: shown == Some(cloning.entity_id()),
                cloning,
            }
        };
        self.clones = clones.into_iter().map(row).collect();
        cx.notify();
    }

    fn update_clones(&mut self, cx: &mut Context<Self>) {
        for row in &mut self.clones {
            let clone = row.cloning.read(cx);
            let (status, state) = (clone.status(), clone.state());
            if (&row.status, &row.state) != (&status, state) {
                (row.status, row.state) = (status, state.clone());
                cx.notify();
            }
        }
    }

    /// Reads the projects again.
    fn update(&mut self, cx: &mut Context<Self>) {
        let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
        self.watched.retain(|id, _| projects.iter().any(|project| project.workbench.entity_id() == *id));
        for workbench in projects.iter().filter_map(|project| project.workbench.upgrade()) {
            self.watched.entry(workbench.entity_id()).or_insert_with(|| cx.observe(&workbench, |this, _, cx| this.update_rows(cx)));
        }
        let recent = jolt_settings::recent_projects::recent_projects();
        let closed = recent.iter().filter(|recent| !projects.iter().any(|project| project.root == recent.path)).count();
        if self.closed != closed {
            self.closed = closed;
            cx.notify();
        }
        self.update_rows(cx);
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.as_slice()).unwrap_or_default();
        let rows: Vec<Row> = projects.iter().filter_map(|project| Row::new(project, cx)).collect();
        if rows != self.rows {
            self.rows = rows;
            cx.notify();
        }
    }

    /// The projects, for the debug port: a line for each, as the open list has them.
    pub fn describe(&self) -> Vec<String> {
        let line = |row: &Row| {
            let branch = row.branch.as_ref().map(|branch| format!(" {branch}")).unwrap_or_default();
            format!("{} {}{branch}", if row.in_front { "*" } else { " " }, row.name)
        };
        let shut = if self.is_shut { " (shut)" } else { "" };
        let clone = |row: &CloneRow| format!("{} {}\t{}", if row.in_front { "*" } else { " " }, row.name, row.status);
        let head = format!("{}{shut}, {} closed", this_computer(), self.closed);
        std::iter::once(head).chain(self.rows.iter().map(line)).chain(self.clones.iter().map(clone)).collect()
    }

    /// The focus comes to the list, at the project in front.
    pub(crate) fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match state(cx) {
            None => return,
            Some(SidebarState::Hidden) => set_state(Some(SidebarState::Open), cx),
            Some(_) => {}
        }
        self.update_rows(cx);
        if self.focus.is_focused(window) || self.rows.is_empty() && self.clones.is_empty() {
            return;
        }
        self.is_shut = false;
        self.came_from = window.focused(cx);
        window.focus(&self.focus, cx);
        let in_front = self.rows.iter().map(|row| row.in_front).chain(self.clones.iter().map(|row| row.in_front)).position(|front| front);
        self.go_to(in_front.unwrap_or(0), cx);
    }

    /// What the focus goes back to if the list has it, for a project that remembers its focus.
    pub(crate) fn gives_back(&mut self, window: &Window) -> Option<Option<FocusHandle>> {
        self.focus.is_focused(window).then(|| self.came_from.take())
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.came_from.take() {
            Some(came_from) => window.focus(&came_from, cx),
            None => projects_window::focus_shown(cx),
        }
    }

    fn go_to(&mut self, line: usize, cx: &mut Context<Self>) {
        self.lead = line;
        // After this computer's own line.
        self.scroll.scroll_to_item(line + 1);
        cx.notify();
    }

    /// Up, Down, Home and End go through the lines, Enter and Space show one, Alt+Up and Alt+Down move a project
    /// (`CommonShortcuts.MOVE_UP`, `MOVE_DOWN`), Delete closes one, and Escape goes back to where the focus was. While something is
    /// typed, the first four go through the lines that have it.
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let searches = self.search.is_active();
        if !searches && self.can_search() && ActionKeystrokes::matches("$Delete", &event.keystroke, cx) {
            cx.stop_propagation();
            return self.close_lead(cx);
        }
        let moves = modifiers == gpui::Modifiers::alt() && matches!(key, "up" | "down");
        if modifiers.modified() && !moves || searches && key == "space" {
            return;
        }
        if !moves && matches!(key, "up" | "down" | "home" | "end") && self.search_navigate(key, cx) {
            return cx.stop_propagation();
        }
        let count = if self.is_shut { 0 } else { self.rows.len() + self.clones.len() };
        let Some(last) = count.checked_sub(1).filter(|_| key != "escape") else {
            if key == "escape" {
                self.leave(window, cx);
                cx.stop_propagation();
            }
            return;
        };
        let lead = self.lead.min(last);
        let to = match key {
            "up" => lead.saturating_sub(1),
            "down" => (lead + 1).min(last),
            "home" => 0,
            "end" => last,
            "enter" | "space" => {
                self.leave(window, cx);
                match (self.rows.get(lead), self.clones.get(lead.saturating_sub(self.rows.len()))) {
                    (Some(row), _) => show(&row.root, cx),
                    (None, Some(clone)) => projects_window::show_clone(clone.cloning.entity_id(), cx),
                    (None, None) => {}
                }
                return cx.stop_propagation();
            }
            _ => return,
        };
        cx.stop_propagation();
        if !moves {
            self.go_to(to, cx);
        } else if to != lead
            && let (Some(moved), Some(other)) = (self.rows.get(lead), self.rows.get(to))
        {
            projects_window::move_project(moved.root.clone(), other.root.clone(), to > lead, cx);
            self.go_to(to, cx);
        }
    }

    /// Closes the project that the keys are at, or takes the clone there off the list. The keys stay in the list.
    fn close_lead(&self, cx: &mut App) {
        let lead = self.lead.min((self.rows.len() + self.clones.len()).saturating_sub(1));
        match (self.rows.get(lead), self.clones.get(lead.saturating_sub(self.rows.len()))) {
            (Some(row), _) => projects_window::close_projects(vec![row.root.clone()], cx),
            (None, Some(clone)) => projects_window::remove_clone(clone.cloning.entity_id(), cx),
            (None, None) => return,
        }
        // The project that comes to the front instead of it takes the focus.
        projects_window::focus_project_list(cx);
    }

    /// The menu of the line that the keys are at, a quarter into it at its bottom, as a list's (`ShowPopupMenuAction`).
    fn show_lead_menu(&mut self, action: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let last = (self.rows.len() + self.clones.len()).checked_sub(1).filter(|_| !self.is_shut);
        let (jolt_ui::SHOW_CONTEXT_MENU, Some(last)) = (action.id.as_ref(), last) else { return cx.propagate() };
        let lead = self.lead.min(last);
        // After this computer's own line.
        let Some(line) = self.scroll.bounds_for_item(lead + 1) else { return };
        let corner = line.origin + self.scroll.offset() + gpui::point(line.size.width / 4., line.size.height - px(1.));
        let list = self.scroll.bounds();
        let position = gpui::point(corner.x, corner.y.clamp(list.top(), list.bottom()));
        match self.rows.get(lead) {
            Some(row) => self.show_row_menu(row.root.clone(), position, window, cx),
            None => self.show_clone_menu(lead - self.rows.len(), position, window, cx),
        }
    }

    /// The list, which the keys go to while it has the focus. A press in it leaves the focus where it is.
    fn with_keys(&self, list: gpui::Stateful<Div>, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let has_lines = !self.is_shut && !(self.rows.is_empty() && self.clones.is_empty());
        let list = Self::with_speed_search_keys(list.key_context(KEY_CONTEXT), cx);
        let list = list.track_focus(&self.focus.clone().tab_stop(has_lines)).on_key_down(cx.listener(Self::key_down));
        let list = list.on_action(cx.listener(Self::show_lead_menu));
        row_dragging::droppable(self, list.on_any_mouse_down(|_, window, _| window.prevent_default()), cx)
    }

    /// The ring around the line that the keys are at.
    fn lead_ring(&self, line: usize, radius: Pixels, window: &Window, cx: &App) -> Option<AnyElement> {
        let last = (self.rows.len() + self.clones.len()).checked_sub(1)?;
        let has_keys = self.focus.is_focused(window) && window.is_window_active();
        let ring = || jolt_ui::darcula::focus_ring(f32::from(radius) * 2., cx.theme()).top_0().left_0().size_full();
        (has_keys && line == self.lead.min(last)).then(|| ring().into_any_element())
    }

    fn show_row_menu(&mut self, root: PathBuf, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let text = |id: &str, text: &'static str| ActionTexts::text(id, None, cx).unwrap_or(text.into());
        let mut others = MenuItem::new("CloseOtherProjects", text("CloseOtherProjects", "Close Other Projects"));
        others.set_enabled(self.rows.len() > 1);
        let entries = vec![
            MenuEntry::Item(MenuItem::new("CloseProject", text("CloseProject", "Close Project"))),
            MenuEntry::Item(others),
            MenuEntry::Separator,
            MenuEntry::Item(MenuItem::new("CopyAbsolutePath", "Copy Path")),
            MenuEntry::Item(MenuItem::new("RevealIn", context_menus::reveal_text())),
        ];
        let chosen = move |this: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "CloseProject" => projects_window::close_projects(vec![root.clone()], cx),
            "CloseOtherProjects" => {
                let others = this.rows.iter().map(|row| row.root.clone()).filter(|other| *other != root).collect();
                projects_window::close_projects(others, cx);
            }
            "CopyAbsolutePath" => jolt_ui::clipboard::write(root.display().to_string(), cx),
            "RevealIn" => context_menus::reveal(&root, cx),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    fn show_clone_menu(&mut self, index: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.clones.get(index).cloned() else { return };
        let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
        let remove = item("remove", "Remove from List");
        let mut entries = match row.state {
            // DvcsBundle.properties: `clone.stop.message.title`.
            CloneState::Running => vec![item("remove", "Stop Cloning")],
            CloneState::Failed(_) => vec![item("again", "Try Again"), item("edit", "Edit\u{2026}"), remove],
            CloneState::Done => vec![item("open", "Open"), remove],
        };
        entries.extend([MenuEntry::Separator, item("CopyAbsolutePath", "Copy Path")]);
        let chosen = move |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "open" => projects_window::show_clone(row.cloning.entity_id(), cx),
            "again" => row.cloning.update(cx, |clone, cx| clone.start(cx)),
            "edit" => projects_window::edit_clone(&row.cloning, cx),
            "remove" => projects_window::remove_clone(row.cloning.entity_id(), cx),
            "CopyAbsolutePath" => jolt_ui::clipboard::write(row.root.display().to_string(), cx),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    fn show_state_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| state_chosen(&id, cx);
        ContextMenu::show(self, |this| &mut this.menu, state_menu(cx), position, chosen, window, cx);
    }

    /// What every place that stands for a project does with the mouse.
    fn on_project(&self, element: gpui::Stateful<Div>, row: &Row, cx: &Context<Self>) -> gpui::Stateful<Div> {
        let (shown, closed, root) = (row.root.clone(), row.root.clone(), row.root.clone());
        element
            .on_click(move |event: &ClickEvent, _, cx| {
                if !event.modifiers().shift {
                    show(&shown, cx);
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_row_menu(root.clone(), event.position, window, cx);
                }),
            )
            .child(Releases::closing("close-clicks", move |_, _, cx| projects_window::close_projects(vec![closed.clone()], cx)))
    }

    /// The same for one that is being cloned.
    fn on_clone(&self, element: gpui::Stateful<Div>, index: usize, id: EntityId, cx: &Context<Self>) -> gpui::Stateful<Div> {
        element
            .on_click(move |event: &ClickEvent, _, cx| {
                if !event.modifiers().shift {
                    projects_window::show_clone(id, cx);
                }
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_clone_menu(index, event.position, window, cx);
                }),
            )
            .child(Releases::closing("close-clicks", move |_, _, cx| projects_window::remove_clone(id, cx)))
    }

    /// The projects by name.
    fn render_open(&mut self, frame: SidebarFrame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list = div().id("projects").size_full().overflow_y_scroll().track_scroll(&self.scroll).px(px(PADDING));
        let list = list.child(self.render_place(&frame.on_widget, cx)).when(!self.is_shut, |list| {
            let mut rows: Vec<_> = self.rows.iter().enumerate().map(|(index, row)| self.render_row(index, row, window, cx)).collect();
            rows.extend(self.clones.iter().enumerate().map(|(index, row)| self.render_clone(index, row, window, cx)));
            // Where their names would be.
            let none = || div().h(px(ROW_HEIGHT)).pl(px(PADDING + ROW_ICON as f32 + 8.)).flex().items_center().child("No projects yet");
            let none = (rows.is_empty() && self.closed == 0).then(|| none().text_color(window_theme::info_foreground(cx.theme())));
            list.children(rows).children(none)
        });
        let list = self.with_keys(list, cx);
        let list = scrollbar::vertical_pane(list, &self.scroll, &self.scrollbar, cx).children(row_dragging::drop_mark(self, cx));
        let content = div()
            .size_full()
            .flex()
            .flex_col()
            .pt(px(PADDING))
            .child(self.render_search(&frame.on_widget, cx))
            .child(list.flex_1().min_h_0());
        let theme = cx.theme();
        let top = if frame.has_header { islands::margin(theme) } else { px(0.) };
        div()
            .size_full()
            .flex()
            .flex_col()
            .children((!frame.has_header).then(|| render_header(&frame.on_widget, cx).opacity(frame.opacity)))
            .child(
                island(theme, tool_window::background(theme), frame.corners, content)
                    .flex_1()
                    .min_h_0()
                    .mt(top)
                    .mr_0()
                    .mb(px(EDGE))
                    .ml(px(EDGE)),
            )
            .into_any_element()
    }

    /// The field that lists all projects, the closed ones too.
    fn render_search(&self, on_widget: &WidgetClick, cx: &App) -> impl IntoElement + use<> {
        const HEIGHT: f32 = 28.;
        let theme = cx.theme();
        let field = div()
            .id("all-projects")
            .flex_none()
            .h(px(HEIGHT))
            .mx(px(PADDING))
            .mb(px(6.))
            .pl(px(7.))
            .pr(px(PADDING))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(jolt_ui::current_theme::component_radius(theme))
            .border_1()
            .border_color(theme.color_or("Component.borderColor", 0x4E5157))
            .bg(theme.color_or("TextField.background", 0x2B2D30))
            .text_color(window_theme::info_foreground(theme))
            .child(icon(general::SEARCH).size(px(16.)))
            .child(div().flex_1().min_w_0().truncate().child(self.all_text()));
        let click = on_widget.clone();
        jolt_ui::with_bounds(div().flex_none().child(field), move |bounds, window, cx| {
            click(ToolbarWidget::AllProjects, *bounds, window, cx)
        })
    }

    pub(crate) fn all_text(&self) -> String {
        match self.rows.len() + self.closed {
            0 => "Find a Project".to_owned(),
            1 => "All Projects".to_owned(),
            count => format!("All {count} Projects"),
        }
    }

    /// The line over the projects of this computer.
    fn render_place(&self, on_widget: &WidgetClick, cx: &Context<Self>) -> impl IntoElement + use<> {
        const ARROW: f32 = 16.;
        const ICON_ROOM: f32 = 25.;
        let theme = cx.theme();
        let muted = window_theme::info_foreground(theme);
        let group = SharedString::new_static("project-place");
        let hover = tree::hover_background(theme);
        let name = div()
            .id("place")
            .flex_1()
            .min_w_0()
            .h_full()
            .pr(px(4.))
            .flex()
            .items_center()
            .rounded(row_radius(theme))
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.is_shut = !this.is_shut;
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .w(px(ARROW - 1.))
                    .child(icon(if self.is_shut { general::CHEVRON_RIGHT } else { general::CHEVRON_DOWN }).size(px(ARROW))),
            )
            .child(div().flex_none().w(px(ICON_ROOM)).child(icon(LAPTOP).size(px(16.))))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(this_computer()));
        let small = |id: &'static str, text: String, widget: Option<ToolbarWidget>| {
            let hover = tree::hover_background(theme);
            let look = div()
                .id(id)
                .p(px(4.))
                .rounded(row_radius(theme))
                .text_size(small_font_size(theme.ui_font_size))
                .text_color(muted)
                .whitespace_nowrap()
                .hover(move |style| style.bg(hover))
                .child(text);
            let look = div().flex_none().child(look);
            let click = on_widget.clone();
            match widget {
                Some(widget) => jolt_ui::with_bounds(look, move |bounds, window, cx| click(widget, *bounds, window, cx)),
                None => look.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.is_shut = false;
                        cx.notify();
                    }),
                ),
            }
        };
        let side = if self.is_shut {
            Some(small("open-projects", format!("{} open", self.rows.len()), None))
        } else {
            (self.closed > 0).then(|| small("closed-projects", format!("{} closed", self.closed), Some(ToolbarWidget::ClosedProjects)))
        };
        let add = ActionButton::new("add-here", general::ADD).tooltip(ADD_TEXT);
        let click = on_widget.clone();
        let add = add.on_click_bounds(move |bounds, window, cx| click(ToolbarWidget::AddProject, *bounds, window, cx));
        div()
            .group(group.clone())
            .h(px(ROW_HEIGHT))
            .ml(px(-6.))
            .pr(px(4.))
            .flex()
            .items_center()
            .child(name)
            .child(div().invisible().group_hover(group, |style| style.visible()).child(add))
            .children(side)
    }

    fn render_row(&self, index: usize, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let avatar = project_avatar(&row.name, row.color, ROW_ICON, cx.theme());
        let theme = cx.theme();
        let group = SharedString::from(format!("project-row-{index}"));
        let muted = HighlightStyle { color: Some(window_theme::info_foreground(theme)), ..Default::default() };
        let text = row.branch.as_ref().map_or(row.name.to_string(), |branch| format!("{} {branch}", row.name));
        let muted = (row.name.len()..text.len(), muted);
        let (text, matches) = self.name_text(text, vec![muted], window, cx);
        let (closed, root) = (row.root.clone(), row.root.clone());
        let more = ActionButton::new(("project-more", index), general::MORE_VERTICAL).on_click(
            cx.listener(move |this, event: &ClickEvent, window, cx| this.show_row_menu(root.clone(), event.position(), window, cx)),
        );
        let close = ActionButton::new(("project-close", index), general::CLOSE)
            .on_click(move |_, _, cx| projects_window::close_projects(vec![closed.clone()], cx));
        let line = line(("project", index), &group, row.in_front, theme).child(avatar);
        let line = line.child(line_text(&group).children(matches).child(text));
        let line = self.on_project(line, row, cx).child(line_buttons(group, more, close));
        let line = line.children(self.lead_ring(index, row_radius(cx.theme()), window, cx));
        let line = row_dragging::draggable(self, index, line, window, cx);
        card(row).install_on(line, ("project-card", index), window, cx).into_any_element()
    }

    /// A line's text with the matches of what is typed, and the boxes behind those (`ColoredCell`).
    fn name_text(
        &self,
        text: String,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        window: &Window,
        cx: &App,
    ) -> (StyledText, Vec<AnyElement>) {
        let found = self.search.shown_matcher().and_then(|matcher| matcher.matching_fragments(&text));
        let found = found.map(|fragments| jolt_ui::name_matcher::byte_ranges(&text, &fragments)).unwrap_or_default();
        let color = Some(if cx.theme().is_dark() { gpui::black() } else { gpui::rgb(0x323232).into() });
        let marked = found.iter().map(|range| (range.clone(), HighlightStyle { color, ..Default::default() }));
        let width = |end: usize| fragments_width(&[Fragment::new(text[..end].to_owned(), gpui::black())], window, cx);
        let boxes =
            found.iter().flat_map(|range| search_match(width(range.start), width(range.end), ROW_HEIGHT as i32, window.scale_factor(), cx));
        let boxes = boxes.collect();
        let styles: Vec<_> = gpui::combine_highlights(styles, marked).collect();
        (StyledText::new(text).with_highlights(styles), boxes)
    }

    /// A project that is being cloned, with how far it is.
    fn render_clone(&self, index: usize, row: &CloneRow, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let avatar = project_avatar(&row.name, row.color, ROW_ICON, cx.theme());
        let theme = cx.theme();
        let group = SharedString::from(format!("clone-row-{index}"));
        let color = match row.state {
            CloneState::Failed(_) => theme.color_or("Label.errorForeground", 0xF0717A),
            _ => window_theme::info_foreground(theme),
        };
        let id = row.cloning.entity_id();
        let more = ActionButton::new(("clone-more", index), general::MORE_VERTICAL)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| this.show_clone_menu(index, event.position(), window, cx)));
        let close =
            ActionButton::new(("clone-close", index), general::CLOSE).on_click(move |_, _, cx| projects_window::remove_clone(id, cx));
        // The buttons are over it.
        let status = div().flex_none().text_color(color).group_hover(group.clone(), |style| style.invisible()).child(row.status.clone());
        let line = line(("clone", index), &group, row.in_front, theme).child(avatar);
        let (name, matches) = self.name_text(row.name.to_string(), Vec::new(), window, cx);
        let line = line.child(line_text(&group).children(matches).child(name)).child(status);
        let line = self.on_clone(line, index, id, cx).child(line_buttons(group, more, close));
        let line = line.children(self.lead_ring(self.rows.len() + index, row_radius(cx.theme()), window, cx));
        clone_card(row).install_on(line, ("clone-card", index), window, cx).into_any_element()
    }

    /// The projects' icons.
    fn render_rail(&mut self, frame: SidebarFrame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let cells: Vec<_> = if self.is_shut {
            Vec::new()
        } else {
            let mut cells: Vec<_> = self.rows.iter().enumerate().map(|(index, row)| self.render_cell(index, row, window, cx)).collect();
            cells.extend(self.clones.iter().enumerate().map(|(index, row)| self.render_clone_cell(index, row, window, cx)));
            cells
        };
        let theme = cx.theme();
        let hover = tree::hover_background(theme);
        let place = div()
            .id("place")
            .flex_none()
            .w(px(30.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(row_radius(theme))
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.is_shut = !this.is_shut;
                cx.notify();
            }))
            .child(div().opacity(0.7).child(icon(LAPTOP).size(px(16.))));
        let place = HelpTooltip::new(this_computer()).location(Alignment::Right).install_on(place, "place-help", window, cx);
        let list = div()
            .id("projects")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .child(place)
            .children(cells);
        let list = self.with_keys(list, cx);
        let list = div().relative().size_full().child(list).children(row_dragging::drop_mark(self, cx));
        let theme = cx.theme();
        let button = |id: &'static str, path: &'static str, text: SharedString, widget: ToolbarWidget| {
            let click = frame.on_widget.clone();
            bar_button(id, path, theme, false)
                .help(HelpTooltip::new(text).location(Alignment::Right))
                .on_click_bounds(move |bounds, window, cx| click(widget, *bounds, window, cx))
        };
        let settings = ActionTexts::message("messages.ActionsBundle", "group.SettingsEntryPoint.text", &[], cx).unwrap_or_default();
        let toggle =
            (!frame.has_header).then(|| button("projects-toggle", general::LAYOUT, toggle_text(cx).into(), ToolbarWidget::Sidebar));
        let toggle = toggle.map(|toggle| pointed_at(toggle, cx));
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(7.))
            .opacity(frame.opacity)
            .children(toggle)
            .child(div().flex_1().min_h_0().w_full().child(list))
            .child(
                div()
                    .flex_none()
                    .pt(px(4.))
                    .pb(px(6.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(button("add-project", general::ADD, ADD_TEXT.into(), ToolbarWidget::AddProject))
                    .child(button("all-projects", general::SEARCH_20, self.all_text().into(), ToolbarWidget::AllProjects))
                    .child(button("projects-settings", general::SETTINGS_20, settings, ToolbarWidget::Settings)),
            )
            .child(div().absolute().right_0().top(px(10.)).bottom(px(10.)).w(px(1.)).bg(stripe::separator(theme)))
            .into_any_element()
    }

    fn render_cell(&self, index: usize, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let avatar = project_avatar(&row.name, row.color, CELL_ICON, cx.theme());
        let cell = cell(("project", index), row.in_front, cx.theme()).child(avatar);
        let cell = self.on_project(cell, row, cx);
        let cell = cell.children(self.lead_ring(index, toolbar_theme::button_radius(cx.theme()), window, cx));
        let cell = row_dragging::draggable(self, index, cell, window, cx);
        card(row).install_on(cell, ("project-card", index), window, cx).into_any_element()
    }

    fn render_clone_cell(&self, index: usize, row: &CloneRow, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let avatar = project_avatar(&row.name, row.color, CELL_ICON, cx.theme());
        let cell = cell(("clone", index), row.in_front, cx.theme()).child(avatar);
        let cell = self.on_clone(cell, index, row.cloning.entity_id(), cx);
        let line = self.rows.len() + index;
        let cell = cell.children(self.lead_ring(line, toolbar_theme::button_radius(cx.theme()), window, cx));
        clone_card(row).install_on(cell, ("clone-card", index), window, cx).into_any_element()
    }
}

/// Dragging a project changes its place in the list.
impl RowOwner for ProjectSidebar {
    fn row_dragging(&self) -> &RowDragging {
        &self.dragging
    }

    fn row_dragging_mut(&mut self) -> &mut RowDragging {
        &mut self.dragging
    }

    fn takes_rows(&self) -> bool {
        !self.is_shut
    }

    fn rows_view(&self) -> (Bounds<Pixels>, ScrollHandle) {
        (self.scroll.bounds(), self.scroll.clone())
    }

    /// The nearest one, as in a `JList`.
    fn row_under(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let y = f32::from(position.y - self.scroll.bounds().top());
        let last = self.rows.len().checked_sub(1)?;
        let is_above_end = |&row: &usize| {
            let (top, height) = self.row_extent(row, cx);
            y < top + height
        };
        Some((0..last).find(is_above_end).unwrap_or(last))
    }

    fn row_extent(&self, row: usize, _: &App) -> (f32, f32) {
        // After this computer's own line.
        let place = self.scroll.bounds_for_item(row + 1).unwrap_or_default();
        ((place.top() + self.scroll.offset().y - self.scroll.bounds().top()).into(), place.size.height.into())
    }

    fn drop_row(&mut self, row: usize, other: usize, place: DropPlace, cx: &mut Context<Self>) {
        if let (Some(moved), Some(other)) = (self.rows.get(row), self.rows.get(other)) {
            projects_window::move_project(moved.root.clone(), other.root.clone(), place == DropPlace::Below, cx);
        }
    }
}

impl Focusable for ProjectSidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SpeedSearchHost for ProjectSidebar {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.search
    }

    fn can_search(&self) -> bool {
        !self.is_shut && self.element_count() > 0
    }

    fn element_count(&self) -> usize {
        self.rows.len() + self.clones.len()
    }

    /// Its name, and the branch where that shows.
    fn element_text(&self, index: usize, cx: &App) -> Option<String> {
        let Some(row) = self.rows.get(index) else { return Some(self.clones.get(index - self.rows.len())?.name.to_string()) };
        let branch = row.branch.as_ref().filter(|_| !is_folded(cx));
        Some(branch.map_or(row.name.to_string(), |branch| format!("{} {branch}", row.name)))
    }

    fn selected_element(&self) -> Option<usize> {
        self.element_count().checked_sub(1).map(|last| self.lead.min(last))
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        self.go_to(index, cx);
    }
}

/// A line of the open list.
fn line(id: (&'static str, usize), group: &SharedString, in_front: bool, theme: &Theme) -> gpui::Stateful<Div> {
    let hover = tree::hover_background(theme);
    let line = div().id(ElementId::from(id)).group(group.clone()).relative().h(px(ROW_HEIGHT)).px(px(PADDING));
    let line = line.flex().items_center().gap(px(8.)).rounded(row_radius(theme));
    if in_front { line.bg(tree::selection_background(theme, true)) } else { line.hover(move |style| style.bg(hover)) }
}

/// The room for a line's text.
fn line_text(group: &SharedString) -> Div {
    let text = div().relative().flex_1().min_w_0().line_height(px(ROW_HEIGHT)).truncate();
    // The buttons are over its end.
    text.group_hover(group.clone(), |style| style.mr(px(2. * jolt_ui::action_toolbar::BUTTON_WIDTH - PADDING + 4.)))
}

/// The buttons at a line's end, while the mouse is over it.
fn line_buttons(group: SharedString, more: ActionButton, close: ActionButton) -> Div {
    let buttons = div().absolute().right(px(4.)).top(px(1.)).flex().invisible().group_hover(group, |style| style.visible());
    // A press on them doesn't drag the line.
    buttons.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(more).child(close)
}

/// A project's place in the folded list.
fn cell(id: (&'static str, usize), in_front: bool, theme: &Theme) -> gpui::Stateful<Div> {
    let hover = tree::hover_background(theme);
    let cell = div().id(ElementId::from(id)).relative().flex_none().w(px(CELL.0)).h(px(CELL.1));
    let cell = cell.flex().items_center().justify_center().rounded(toolbar_theme::button_radius(theme));
    if in_front { cell.bg(tree::selection_background(theme, true)) } else { cell.hover(move |style| style.bg(hover)) }
}

impl Render for ProjectSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(state(cx), None | Some(SidebarState::Hidden)) && self.focus.is_focused(window) {
            cx.defer_in(window, |this, window, cx| this.leave(window, cx));
        }
        let content = self.frame.clone().and_then(|frame| match state(cx)? {
            SidebarState::Open => Some(self.render_open(frame, window, cx)),
            SidebarState::Folded => Some(self.render_rail(frame, window, cx)),
            SidebarState::Hidden => None,
        });
        let search = self.render_search_popup(self.scroll.bounds().origin, window, cx);
        let (this, focus) = (cx.entity(), self.focus.clone());
        let typed = move |window: &mut Window, cx: &mut App| jolt_ui::ide_scale::handle_input(window, &focus, SpeedSearchInput(this), cx);
        div()
            .id("project-sidebar")
            .flex_none()
            .h_full()
            .w(width(cx))
            .on_drop(|files: &gpui::ExternalPaths, _, cx| projects_window::open_dropped(files, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| this.show_state_menu(event.position, window, cx)),
            )
            .children(content)
            .child(canvas(|_, _, _| {}, move |_, _, window, cx| typed(window, cx)).absolute().size_0())
            .children(search)
            .children(self.menu.render(window))
    }
}

const LAPTOP: &str = "own/laptop.svg";
/// `AllIcons.Vcs.Branch`.
pub(crate) const BRANCH: &str = "expui/general/vcs.svg";

fn row_radius(theme: &Theme) -> Pixels {
    tree::selection_radius(theme)
}

/// A button of the frame, out of the islands: as large as the main toolbar's.
pub(crate) fn bar_button(id: &'static str, path: &'static str, theme: &Theme, gradient: bool) -> ActionButton {
    ActionButton::new(id, path)
        .size(toolbar_theme::button_size(theme))
        .icon_size(px(jolt_icons::size(path).map_or(16., |size| size.0)))
        .radius(toolbar_theme::button_radius(theme))
        .hover_background(toolbar_theme::icon_hover_background(theme, gradient))
        .pressed_background(toolbar_theme::icon_pressed_background(theme, gradient))
}

/// The list's title and its buttons, over the open list where the main toolbar hasn't got them.
fn render_header(on_widget: &WidgetClick, cx: &App) -> Div {
    let theme = cx.theme();
    let button = |button: ActionButton, text: SharedString, widget: ToolbarWidget| {
        let click = on_widget.clone();
        button.tooltip(text).on_click_bounds(move |bounds, window, cx| click(widget, *bounds, window, cx))
    };
    let settings = ActionTexts::message("messages.ActionsBundle", "group.SettingsEntryPoint.text", &[], cx).unwrap_or_default();
    div()
        .flex_none()
        .h(px(HEADER_HEIGHT))
        .pl(px(10.))
        .pr(px(PADDING))
        .flex()
        .items_center()
        .gap(px(2.))
        .child(button(bar_button("projects-toggle", general::LAYOUT, theme, false), toggle_text(cx).into(), ToolbarWidget::Sidebar))
        .child(div().flex_1().ml(px(6.)).font_weight(FontWeight::BOLD).child("Projects"))
        .child(button(ActionButton::new("add-project", general::ADD), ADD_TEXT.into(), ToolbarWidget::AddProject))
        .child(button(ActionButton::new("projects-settings", general::SETTINGS), settings, ToolbarWidget::Settings))
}

/// Brings the project at `root` to the front, once the window has ended what it is doing.
fn show(root: &Path, cx: &mut App) {
    let root = root.to_owned();
    projects_window::with_window(cx, |_, window, cx| crate::reopen_project(root, window.window_handle(), cx));
}

/// Where the popup of a button of the folded list goes.
pub(crate) fn beside(bounds: Bounds<Pixels>) -> Point<Pixels> {
    const GAP: f32 = 4.;
    gpui::point(bounds.right() + px(GAP), bounds.top())
}

/// Where the popup of a button goes on the screen that is over the list, or below it while that is folded.
pub(crate) fn popup_origin(bounds: Bounds<Pixels>, window: &Window, cx: &App) -> Point<Pixels> {
    if is_folded(cx) { window.bounds().origin + beside(bounds) } else { crate::workbench::under_button(bounds, window) }
}

/// What shows beside a project under the mouse: its name, its folder, its branch and how much is changed in it.
fn card(row: &Row) -> HelpTooltip {
    let root = row.root.clone();
    card_with(row.name.clone(), row.root.clone(), move |cx| {
        let line = |branch: Option<SharedString>, more: SharedString| Some(branch.map(|text| CardLine { icon: Some(BRANCH), text, more }));
        if let Some(waiting) = cx.global::<OpenProjects>().0.iter().find(|project| project.is_waiting && project.root == root) {
            return line(waiting.branch.clone(), "Not loaded".into());
        }
        let workbench = OpenProjects::at(&root, cx)?.workbench.upgrade()?;
        let workbench = workbench.read(cx);
        let changes = match workbench.changed_files(cx) {
            0 => "No changes".to_owned(),
            1 => "1 changed file".to_owned(),
            count => format!("{count} changed files"),
        };
        line(workbench.toolbar().branch.as_ref().map(|branch| branch.text.clone()), changes.into())
    })
}

/// The same for one that is being cloned, with what git is doing.
fn clone_card(row: &CloneRow) -> HelpTooltip {
    let cloning = row.cloning.downgrade();
    card_with(row.name.clone(), row.root.clone(), move |cx| {
        let cloning = cloning.upgrade()?;
        let cloning = cloning.read(cx);
        let text = match cloning.state() {
            CloneState::Running => cloning.line().clone(),
            CloneState::Failed(error) => error.lines().next().unwrap_or_default().to_owned().into(),
            CloneState::Done => cloning.status(),
        };
        Some(Some(CardLine { icon: None, text, more: SharedString::default() }))
    })
}

/// The last line of a project's card.
#[derive(Clone)]
struct CardLine {
    icon: Option<&'static str>,
    text: SharedString,
    more: SharedString,
}

/// A project's card. `last` gives its last line, if it has one; there is no card once it gives nothing.
fn card_with(name: SharedString, root: PathBuf, last: impl Fn(&App) -> Option<Option<CardLine>> + 'static) -> HelpTooltip {
    const WIDTH: f32 = 340.;
    const PADDING: (f32, f32) = (12., 10.);
    const LINE: f32 = 22.;
    const GAP: f32 = 4.;
    let panel = move |_: &mut Window, cx: &mut App| {
        let last = last(cx)?;
        let (name, path) = (name.clone(), SharedString::from(crate::project_widget::path_to_display(&root)));
        let lines = if last.is_some() { 3. } else { 2. };
        let render = move |_: &mut Window, cx: &mut App| {
            let theme = cx.theme();
            let muted = window_theme::info_foreground(theme);
            let small = small_font_size(theme.ui_font_size);
            let line = || div().h(px(LINE)).flex().items_center().gap(px(8.));
            div()
                .size_full()
                .px(px(PADDING.0))
                .py(px(PADDING.1))
                .flex()
                .flex_col()
                .gap(px(GAP))
                .bg(popup::background(theme))
                .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
                .text_size(theme.ui_font_size)
                .text_color(window_theme::foreground(theme))
                .child(
                    line()
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(name.clone()))
                        .child(div().flex_none().text_size(small).text_color(muted).child(this_computer())),
                )
                .child(line().child(div().min_w_0().truncate().text_color(muted).child(path.clone())))
                .children(last.clone().map(|last| {
                    line()
                        .children(last.icon.map(|path| icon(path).size(px(16.))))
                        .child(div().min_w_0().truncate().child(last.text))
                        .child(div().flex_none().text_color(muted).child(last.more))
                }))
                .into_any_element()
        };
        let size = gpui::size(px(WIDTH), px(lines * LINE + (lines - 1.) * GAP + 2. * PADDING.1));
        Some(PopupPanel { size, render: std::rc::Rc::new(render) })
    };
    HelpTooltip::panel(panel).location(Alignment::Right)
}
