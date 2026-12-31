//! The open projects at the left of the window, beside the one in front. Jolt's own: IntelliJ has a window for each project.
//!
//! It is open, with a line for each project in an island, folded to their icons, or hidden. One button of the main toolbar goes
//! between them.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, Div, Entity, EntityId, FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, Styled as _, Subscription, Task, Window, canvas,
    div, px,
};
use jolt_settings::AppProperties;
use jolt_ui::application_activation::ApplicationActivation;
use jolt_ui::balloon::Position;
use jolt_ui::current_theme::main_toolbar as toolbar_theme;
use jolt_ui::got_it_tooltip::{self, GotItTooltip};
use jolt_ui::icons::general;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::row_dragging::{RowDragging, RowDrops};
use jolt_ui::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use jolt_ui::splitter::{DividerDrag, DividerMove, DividerZone, MOUSE_ZONE};
use jolt_ui::text_field::TextField;
use jolt_ui::tree::{Tree, TreeDrop, TreeEvent, TreeNode};
use jolt_ui::{ActionButton, ActiveTheme, Theme};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::cloning::{CloneState, Cloning};
use crate::groups::{GroupId, Groups};
use crate::island::IslandCorners;
use crate::main_toolbar::{ToolbarWidget, WidgetClick};
use crate::workers::servers::{self as connections, Servers, Standing};
use crate::{OpenProject, OpenProjects, WorktreesChanged, context_menus, projects_window, worktree_operations};

mod card;
mod found;
mod grouping;
mod icons;
mod lines;
mod listing;
mod places;
mod servers;
mod table;
pub(crate) mod worktrees;

pub(crate) use found::folder;
use found::{Found, Texts};
use grouping::Naming;
pub(crate) use grouping::{CLOSE_ALL_TEXT, OPEN_ALL_TEXT};
pub(crate) use lines::found_text;
use listing::{CLOSED, CloneRow, Row};
pub(crate) use listing::{Changed, Item, Shown, name_of};
use places::Places;
pub(crate) use servers::{SERVER, error_foreground, machine_icon, next_try};
pub(crate) use table::TableLine;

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
/// The room at the end of the header.
pub(crate) const PADDING: f32 = 8.;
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
    let hint = GotItTooltip::new(HINT, "Open projects are shown as icons. Click to show their names.")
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
pub(crate) const SEARCH_TEXT: &str = "Search Projects";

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
    let mut entries = vec![item("OpenFile", "Open Folder\u{2026}")];
    entries.extend((!connections::machines().is_empty()).then(|| item("OpenThere", "Open Folder on a Machine\u{2026}")));
    entries.extend([
        item("Clone", "Clone Repository\u{2026}"),
        MenuEntry::Separator,
        item("NewGroup", grouping::NEW_GROUP_TEXT),
        item("Connect", "Connect to a Machine\u{2026}"),
    ]);
    entries
}

pub(crate) fn add_chosen(id: &str, cx: &mut App) {
    match id {
        "OpenFile" => crate::open_project_with_chooser(cx),
        "Clone" => projects_window::clone_repository(cx),
        "NewGroup" => projects_window::new_group(cx),
        "OpenThere" => projects_window::with_window(cx, |_, window, cx| crate::open_folder_dialog::show(None, window, cx)),
        "Connect" => projects_window::with_window(cx, |_, window, cx| crate::connect_dialog::show(window, cx)),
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

/// How a computer is called in the list.
pub(crate) fn machine_name(machine: &Machine) -> SharedString {
    match machine {
        Machine::Local => this_computer().into(),
        Machine::Server(name) => name.to_string().into(),
    }
}

/// The same within a sentence.
/// A machine in a sentence.
pub(crate) fn machine_in_text(machine: &Machine) -> SharedString {
    match machine {
        Machine::Local => this_computer_in_text().into(),
        Machine::Server(_) => machine_name(machine),
    }
}

pub(crate) fn this_computer_in_text() -> &'static str {
    match std::env::consts::OS {
        "macos" => "this Mac",
        "windows" => "this PC",
        _ => "this computer",
    }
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

pub struct ProjectSidebar {
    /// The open projects.
    rows: Vec<Row>,
    /// Those that aren't here yet.
    clones: Vec<CloneRow>,
    /// What the window shows, if not a project.
    shown: Shown,
    /// Whether it shows the scratch files, which open as a project does.
    shows_scratch: bool,
    watched_clones: Vec<Subscription>,
    /// Those that are always in the list, open or not: the ones in groups, and the pinned ones.
    groups: Groups,
    pinned: Vec<MachinePathBuf>,
    /// The other recent projects that aren't open, the last used first.
    closed: Vec<MachinePathBuf>,
    /// When the projects and worktrees were used last, in milliseconds since the epoch.
    used: HashMap<MachinePathBuf, u64>,
    /// The computers where all of those show.
    shows_all: HashSet<Machine>,
    /// This computer, the servers that the user has added, and others that projects are on.
    machines: Vec<Machine>,
    /// Counts the seconds until Jolt tries to connect again.
    counting: Option<Task<()>>,
    /// The repositories of the projects in the list, by the projects' folders, once they are read.
    repositories: HashMap<MachinePathBuf, worktrees::Repository>,
    reading: HashMap<Machine, Task<()>>,
    /// The repository's own folder for each project that is another worktree of it, and none for the others.
    mains: HashMap<MachinePathBuf, Option<MachinePathBuf>>,
    /// The projects whose worktrees show.
    expanded: BTreeSet<MachinePathBuf>,
    /// The colors of closed projects that have shown.
    colors: RefCell<HashMap<MachinePathBuf, usize>>,
    /// What the rows show of the projects.
    watched: HashMap<EntityId, Subscription>,
    /// The open list. The row that the keys are at is the folded one's too.
    tree: Entity<Tree<Item>>,
    frame: Option<SidebarFrame>,
    /// Of the folded list, as is its order's change by dragging.
    scroll: ScrollHandle,
    dragging: RowDragging,
    /// Where its lines can go, for both lists.
    places: Rc<RefCell<Places>>,
    naming: Option<Naming>,
    /// Whether the focus goes back to where it was before the group is named that will be.
    returns_after_naming: bool,
    /// The place of the project there that the keys are at.
    lead_cell: usize,
    /// The group there that the last click has collapsed.
    collapsed_by_click: Option<GroupId>,
    /// The tree's, and the folded list's.
    focus: FocusHandle,
    /// What had the focus before the list, if an action brought it here.
    came_from: Option<FocusHandle>,
    /// The field over the open list, and what its text finds while it has one. Typing in the list goes there.
    field: Entity<TextField>,
    found: Option<Found>,
    /// The computers whose projects were collapsed when the search began.
    were_shut: Vec<Machine>,
    is_open: bool,
    /// Typing in the folded list goes to the project that has the text.
    search: SpeedSearch,
    menu: ContextMenu,
    /// The line that the open menu is for.
    menu_item: Option<Item>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectSidebar {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        load(cx);
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.clear_on_escape();
            field.claim_keys(&["up", "down"]);
            field
        });
        let places: Rc<RefCell<Places>> = Rc::default();
        let tree = Self::new_tree(&field, &places, cx);
        let mut dragging = RowDragging::default();
        let known = places.clone();
        dragging.set_drops(RowDrops::placed(move |&moved: &usize, &other: &usize, at, _| {
            let known = known.borrow();
            known.place(known.cells.get(moved)?, known.cells.get(other)?, at)
        }));
        let subscriptions = vec![
            cx.subscribe(&field, |this, _, _, cx| this.find(cx)),
            cx.subscribe_in(&tree, window, Self::on_tree),
            cx.subscribe(&tree, |this, _, drop: &TreeDrop<Item>, cx| {
                if let [moved] = drop.sources.as_slice() {
                    this.dropped(moved, &drop.target, drop.place, cx);
                }
            }),
            cx.observe_in(&tree, window, Self::watch_naming),
            cx.observe_global::<OpenProjects>(Self::update),
            cx.observe_global::<WorktreesChanged>(Self::read_repositories),
            cx.observe_global::<Servers>(Self::update_servers),
            // Others may have worked on them in the meantime.
            cx.observe_global::<ApplicationActivation>(|this, cx| {
                if ApplicationActivation::is_active(cx) {
                    this.mains.clear();
                    this.update(cx);
                }
            }),
        ];
        let expanded = worktrees::stored_expanded();
        let mut this = Self {
            rows: Vec::new(),
            clones: Vec::new(),
            shown: Shown::Project,
            shows_scratch: false,
            watched_clones: Vec::new(),
            groups: Groups::default(),
            pinned: Vec::new(),
            closed: Vec::new(),
            used: HashMap::new(),
            shows_all: HashSet::new(),
            machines: vec![Machine::Local],
            counting: None,
            repositories: HashMap::new(),
            reading: HashMap::new(),
            mains: HashMap::new(),
            expanded,
            colors: RefCell::default(),
            watched: HashMap::new(),
            focus: tree.read(cx).focus_handle(cx),
            tree,
            frame: None,
            scroll: ScrollHandle::new(),
            dragging,
            places,
            naming: None,
            returns_after_naming: false,
            lead_cell: 0,
            collapsed_by_click: None,
            came_from: None,
            field,
            found: None,
            were_shut: Vec::new(),
            is_open: false,
            search: SpeedSearch::new(Comparator::DEFAULT),
            menu: ContextMenu::default(),
            menu_item: None,
            _subscriptions: subscriptions,
        };
        this.update(cx);
        this.expand_stored(cx);
        this.relist(cx);
        this
    }

    pub(crate) fn set_frame(&mut self, frame: SidebarFrame) {
        self.frame = Some(frame);
    }

    /// The projects that are being cloned, and what the window shows without a project.
    pub(crate) fn set_clones(&mut self, clones: Vec<Entity<Cloning>>, shown: Shown, cx: &mut Context<Self>) {
        let same = clones.iter().eq(self.clones.iter().map(|row| &row.cloning));
        if !same {
            self.watched_clones = clones.iter().map(|clone| cx.observe(clone, |this, _, cx| this.update_clones(cx))).collect();
        }
        self.clones = clones.into_iter().map(|cloning| CloneRow::new(cloning, &shown, cx)).collect();
        let is_other = self.shown != shown;
        self.shown = shown;
        self.relist(cx);
        if is_other && matches!(self.shown, Shown::Home(_) | Shown::Group(_) | Shown::Worktrees(_)) && self.found.is_none() {
            self.go_to_front(cx);
        }
    }

    fn update_clones(&mut self, cx: &mut Context<Self>) {
        for row in &mut self.clones {
            let clone = row.cloning.read(cx);
            let (status, state) = (clone.status(), clone.state());
            if (&row.status, &row.state) != (&status, state) {
                (row.status, row.state) = (status, state.clone());
                self.tree.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
        }
    }

    /// Reads the projects again.
    fn update(&mut self, cx: &mut Context<Self>) {
        let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.clone()).unwrap_or_default();
        // What a server told may have changed, and is quick to find.
        self.mains.retain(|root, _| root.as_local().is_some());
        self.watched.retain(|id, _| projects.iter().any(|project| project.workbench.entity_id() == *id));
        for workbench in projects.iter().filter_map(|project| project.workbench.upgrade()) {
            self.watched.entry(workbench.entity_id()).or_insert_with(|| cx.observe(&workbench, |this, _, cx| this.update_rows(cx)));
        }
        let groups = Groups::load();
        let mut pinned = crate::pinned::pinned();
        pinned.retain(|root| groups.of(root).is_none());
        // Those with an open worktree are in the list as open ones are.
        let is_open = |root: &MachinePathBuf| projects.iter().any(|project| project.root == *root || project.main.as_ref() == Some(root));
        let mut closed: Vec<MachinePathBuf> = Vec::new();
        self.used.clear();
        for recent in jolt_settings::recent_projects::recent_projects() {
            self.used.insert(recent.path.clone(), recent.activation_timestamp);
            let root = self.main_of(&recent.path).unwrap_or(recent.path);
            if !is_open(&root) && !pinned.contains(&root) && groups.of(&root).is_none() && !closed.contains(&root) {
                closed.push(root);
            }
        }
        let machines = self.known_machines(&closed, &pinned, &groups, &projects);
        if self.machines != machines {
            let new = machines.iter().filter(|machine| !self.machines.contains(machine)).cloned().map(Item::Place).collect::<Vec<_>>();
            self.machines = machines;
            self.relist(cx);
            self.tree.update(cx, |tree, cx| tree.expand_all_of(new, cx));
        }
        if self.closed != closed || self.pinned != pinned || self.groups != groups {
            // While a project is open its color may change.
            self.colors.get_mut().retain(|root, _| !is_open(root));
            self.closed = closed;
            self.pinned = pinned;
            // One that is new is expanded.
            let others = std::mem::replace(&mut self.groups, groups) != self.groups;
            self.relist(cx);
            if others {
                self.expand_stored(cx);
            }
        }
        self.update_rows(cx);
        self.read_repositories(cx);
    }

    fn known_machines(&self, closed: &[MachinePathBuf], pinned: &[MachinePathBuf], groups: &Groups, open: &[OpenProject]) -> Vec<Machine> {
        let mut machines = vec![Machine::Local];
        let projects = closed.iter().chain(pinned).chain(open.iter().map(|project| &project.root)).map(|root| root.machine());
        for machine in
            connections::machines().into_iter().chain(groups.in_order().iter().map(|group| group.machine.clone())).chain(projects)
        {
            if !machines.contains(&machine) {
                machines.push(machine);
            }
        }
        machines
    }

    /// The servers have changed, or how the connections to them stand.
    fn update_servers(&mut self, cx: &mut Context<Self>) {
        self.update(cx);
        self.relist(cx);
        let waits = |machine: &Machine, cx: &App| matches!(Standing::of(machine, cx), Standing::Lost { next: Some(_), .. });
        let waits = move |this: &Self, cx: &App| this.machines.iter().any(|machine| waits(machine, cx));
        if !waits(self, cx) {
            self.counting = None;
        } else if self.counting.is_none() {
            self.counting = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let counts = this.update(cx, |this, cx| {
                        this.tree.update(cx, |_, cx| cx.notify());
                        waits(this, cx)
                    });
                    if !counts.unwrap_or_default() {
                        break;
                    }
                }
            }));
        }
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        let projects = cx.try_global::<OpenProjects>().map(|projects| projects.0.as_slice()).unwrap_or_default();
        let (scratch, others): (Vec<_>, Vec<_>) = projects.iter().partition(|project| crate::scratches::is_place(&project.root));
        let rows: Vec<Row> = others.into_iter().filter_map(|project| Row::new(project, cx)).collect();
        let shows_scratch = scratch.iter().any(|scratch| scratch.in_front);
        if rows != self.rows || shows_scratch != self.shows_scratch {
            let before = self.front();
            self.shows_scratch = shows_scratch;
            // A worktree that opens is in view. Those that are open again after a start are as the user left them.
            let is_new = |row: &&Row| {
                let is_waiting = projects.iter().any(|project| project.is_waiting && project.root == row.root);
                !is_waiting && self.row(&row.root).is_none()
            };
            let opened: Vec<MachinePathBuf> = rows.iter().filter(is_new).filter_map(|row| row.main.clone()).collect();
            self.rows = rows;
            for main in opened {
                self.expand_project(&main, cx);
            }
            self.relist(cx);
            // What comes to the front is in view.
            if self.front() != before && self.found.is_none() {
                self.go_to_front(cx);
            }
        }
    }

    /// Gives the tree the lines that there are now.
    fn relist(&mut self, cx: &mut Context<Self>) {
        if let Some(mut found) = self.found.take() {
            found.items = self.matching(&found);
            self.found = Some(found);
        }
        *self.places.borrow_mut() = Places {
            groups: self.groups.clone(),
            pinned: self.pinned.clone(),
            open: self.rows.iter().map(|row| row.owner().clone()).collect(),
            cells: self.cells(),
            searches: self.found.is_some(),
        };
        let mut places = Vec::new();
        for machine in &self.machines {
            let items = self.items(machine);
            // While it searches, only computers with something that was found show.
            if self.found.is_some() && items.is_empty() {
                continue;
            }
            let trouble = self.trouble(machine, cx).into_iter().map(TreeNode::leaf);
            let nodes = trouble.chain(items.into_iter().map(|item| self.node(item))).collect();
            places.push(TreeNode::branch(Item::Place(machine.clone()), nodes));
        }
        if places.is_empty() {
            places.push(TreeNode::branch(Item::Place(Machine::Local), Vec::new()));
        }
        self.tree.update(cx, |tree, cx| tree.set_roots(places, cx));
        self.mark_front(cx);
        if self.tree.read(cx).selected().is_none() {
            self.go_to_front(cx);
        }
        cx.notify();
    }

    /// The tree highlights what the window shows, or the project that it is in while that is collapsed.
    fn mark_front(&mut self, cx: &mut Context<Self>) {
        let front = self.front_line(cx);
        self.tree.update(cx, |tree, cx| tree.show_opened(front, cx));
    }

    /// The line that says what is wrong with the connection to a server.
    fn trouble(&self, machine: &Machine, cx: &App) -> Option<Item> {
        let Machine::Server(name) = machine else { return None };
        Standing::of(machine, cx).is_trouble().then(|| Item::Trouble(name.clone())).filter(|_| self.found.is_none())
    }

    /// Where a line is.
    pub(crate) fn machine_of(&self, item: &Item) -> Machine {
        match item {
            Item::Place(machine) | Item::More(machine) => machine.clone(),
            Item::Trouble(name) => Machine::Server(name.clone()),
            Item::Scratch => Machine::Local,
            Item::Group(id) => self.groups.get(*id).map(|group| group.machine.clone()).unwrap_or_default(),
            Item::Project(root) | Item::Worktree(root) | Item::MoreWorktrees(root) => root.machine(),
            Item::Clone(id) => self.clone_row(*id).map(|row| row.root.machine()).unwrap_or_default(),
        }
    }

    /// The closed projects on a computer.
    fn closed_on(&self, machine: &Machine) -> Vec<MachinePathBuf> {
        self.closed.iter().filter(|root| root.machine() == *machine).cloned().collect()
    }

    /// The lines under a computer's own, without those that are in others.
    fn items(&self, machine: &Machine) -> Vec<Item> {
        let is_there = |item: &Item| self.machine_of(item) == *machine;
        if let Some(found) = &self.found {
            return found.items.iter().filter(|item| is_there(item)).cloned().collect();
        }
        let closed = self.closed_on(machine);
        let more = (closed.len() > CLOSED).then(|| Item::More(machine.clone()));
        let shown = if self.shows_all.contains(machine) { closed.len() } else { CLOSED };
        let scratch = (*machine == Machine::Local).then_some(Item::Scratch);
        let groups = self.groups.on(machine).map(|group| Item::Group(group.id));
        let ungrouped = self.ungrouped().into_iter().filter(is_there);
        let closed = closed.into_iter().take(shown).map(Item::Project);
        scratch.into_iter().chain(groups).chain(ungrouped).chain(closed).chain(more).collect()
    }

    /// The projects that are there whatever was used last: those in groups and the others.
    fn members(&self) -> Vec<Item> {
        self.groups.projects(None).into_iter().map(Item::Project).chain(self.ungrouped()).collect()
    }

    /// Those in no group: the pinned projects, the other open ones, and what is being cloned.
    fn ungrouped(&self) -> Vec<Item> {
        let mut projects = self.pinned.clone();
        for row in &self.rows {
            if !projects.contains(row.owner()) && !self.is_grouped(row.owner()) {
                projects.push(row.owner().clone());
            }
        }
        projects.into_iter().map(Item::Project).chain(self.clones.iter().map(CloneRow::item)).collect()
    }

    /// What is in the folded list, by the computers: the groups with what is in them unless they are collapsed, and the others. Worktrees
    /// that are open are beside their projects, and closed projects only show if they are pinned or in a group.
    fn cells(&self) -> Vec<Item> {
        let mut cells = Vec::new();
        for machine in &self.machines {
            cells.push(Item::Place(machine.clone()));
            cells.extend((*machine == Machine::Local).then_some(Item::Scratch));
            let groups = self.groups.on(machine).map(|group| Item::Group(group.id));
            let ungrouped = self.ungrouped().into_iter().filter(|item| self.machine_of(item) == *machine);
            groups.chain(ungrouped).for_each(|item| self.add_icons(item, &mut cells));
        }
        cells
    }

    fn add_icons(&self, item: Item, icons: &mut Vec<Item>) {
        match &item {
            Item::Group(id) => {
                icons.push(item.clone());
                let group = self.groups.get(*id).filter(|group| !group.collapsed);
                group.map(|group| self.lines_in(group)).into_iter().flatten().for_each(|line| self.add_icons(line, icons));
            }
            Item::Project(root) => {
                let shows = self.is_pinned(root) || self.is_grouped(root) || self.row(root).is_some();
                icons.extend(shows.then(|| item.clone()));
                icons.extend(self.open_worktrees(root).map(Row::item));
            }
            _ => icons.push(item),
        }
    }

    /// Those that have the text of the field.
    fn matching(&self, found: &Found) -> Vec<Item> {
        let has_scratch = found.has_place(crate::scratches::PLACE);
        let mut items: Vec<_> = has_scratch.then_some(Item::Scratch).into_iter().collect();
        for item in self.members().into_iter().chain(self.closed.iter().cloned().map(Item::Project)) {
            let has = match &item {
                Item::Project(root) => {
                    let (name, branch) = (name_of(root), self.branch_of(root));
                    let branch = branch.as_deref().filter(|branch| listing::tells_apart(branch, &name));
                    found.has(&Texts { name: &name, branch, root, group: self.group_path(root).as_deref() })
                }
                Item::Clone(id) => self.clone_row(*id).is_some_and(|row| found.has(&row.texts())),
                _ => false,
            };
            let worktrees = if let Item::Project(root) = &item { self.all_worktrees(root) } else { Vec::new() };
            items.extend(has.then_some(item));
            let has =
                |root: &MachinePathBuf| found.has_worktree(&self.name_of_worktree(root), self.branch_of_worktree(root).as_deref(), root);
            items.extend(worktrees.into_iter().filter(has).map(Item::Worktree));
        }
        items
    }

    /// Looks for what the field has now.
    fn find(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return self.end_search(cx);
        }
        if self.found.is_none() {
            self.were_shut = self.machines.iter().filter(|machine| self.is_shut(machine, cx)).cloned().collect();
        }
        self.found = Some(Found::new(&text));
        self.relist(cx);
        let best = self.found.as_ref().and_then(|found| found.best(|item| self.name_of(item).to_string()));
        let best = best.cloned().unwrap_or(Item::Place(Machine::Local));
        self.set_shut(&self.machines.clone(), false, cx);
        self.go_to(best, cx);
    }

    /// All projects show again.
    fn end_search(&mut self, cx: &mut Context<Self>) {
        if !self.field.read(cx).text().is_empty() {
            self.field.update(cx, |field, cx| field.set_text("", cx));
        }
        if self.found.take().is_some() {
            self.relist(cx);
            let were_shut = std::mem::take(&mut self.were_shut);
            self.set_shut(&were_shut, true, cx);
            self.go_to_front(cx);
        }
    }

    /// Whether the projects are collapsed under the computer's name.
    fn is_shut(&self, machine: &Machine, cx: &App) -> bool {
        !self.tree.read(cx).is_expanded(&Item::Place(machine.clone()))
    }

    fn set_shut(&self, machines: &[Machine], shut: bool, cx: &mut App) {
        self.tree.update(cx, |tree, cx| {
            machines.iter().for_each(|machine| tree.set_expanded(Item::Place(machine.clone()), !shut, cx));
        });
    }

    /// The lines that the keys go through.
    fn stops(&self, cx: &App) -> Vec<Item> {
        if self.is_open { self.tree.read(cx).rows().iter().map(|row| row.id.clone()).collect() } else { self.cells() }
    }

    /// The one that the keys are at.
    fn lead(&self, cx: &App) -> Option<Item> {
        let lead = self.tree.read(cx).selected().cloned();
        let stops = self.stops(cx);
        lead.filter(|lead| stops.contains(lead))
            .or_else(|| if self.is_open { self.front_line(cx) } else { self.front_cell() })
            .filter(|lead| stops.contains(lead))
            .or(stops.first().cloned())
    }

    /// The line of what the window shows, which may be in a collapsed one.
    fn front_line(&self, cx: &App) -> Option<Item> {
        let front = self.front()?;
        let place = Item::Place(self.machine_of(&front));
        let above = if self.found.is_some() { Vec::new() } else { self.above(&front) };
        let above = Some(place).filter(|place| *place != front).into_iter().chain(above);
        Some(above.into_iter().find(|line| !self.tree.read(cx).is_expanded(line)).unwrap_or(front.clone()))
    }

    /// The same in the folded list, where only groups collapse.
    fn front_cell(&self) -> Option<Item> {
        let front = self.front()?;
        let is_collapsed = |line: &Item| matches!(line, Item::Group(id) if self.groups.get(*id).is_some_and(|group| group.collapsed));
        Some(self.above(&front).into_iter().find(is_collapsed).unwrap_or(front))
    }

    /// What the window shows.
    fn front(&self) -> Option<Item> {
        match &self.shown {
            Shown::Home(machine) => return Some(Item::Place(machine.clone())),
            Shown::Group(id) => return Some(Item::Group(*id)),
            Shown::Worktrees(main) => return Some(self.line_of_worktrees(main)),
            Shown::Project if self.shows_scratch => return Some(Item::Scratch),
            Shown::Project | Shown::Clone(_) => {}
        }
        let row = self.rows.iter().find(|row| row.in_front).map(Row::item);
        row.or_else(|| self.clones.iter().find(|row| row.in_front).map(CloneRow::item))
    }

    fn go_to(&mut self, item: Item, cx: &mut Context<Self>) {
        if !self.is_open
            && let Some(cell) = self.cells().iter().position(|cell| *cell == item)
        {
            self.lead_cell = cell;
            self.scroll.scroll_to_item(cell);
        }
        self.tree.update(cx, |tree, cx| tree.select(Some(item), cx));
        cx.notify();
    }

    fn go_to_front(&mut self, cx: &mut Context<Self>) {
        let front = if self.is_open { self.front_line(cx) } else { self.front_cell() };
        let first = || self.machines.iter().flat_map(|machine| self.items(machine)).find(|item| *item != Item::Scratch);
        let shows = |item: &Item| !self.is_open || !self.is_shut(&self.machine_of(item), cx);
        let place = || Item::Place(Machine::Local);
        self.go_to(front.or_else(|| first().filter(shows)).unwrap_or_else(place), cx);
    }

    fn is_pinned(&self, root: &MachinePath) -> bool {
        self.pinned.iter().any(|pinned| pinned == root)
    }

    fn row(&self, root: &MachinePath) -> Option<&Row> {
        self.rows.iter().find(|row| row.root == root)
    }

    fn clone_row(&self, id: EntityId) -> Option<&CloneRow> {
        self.clones.iter().find(|row| row.cloning.entity_id() == id)
    }

    fn color_of(&self, root: &MachinePath) -> usize {
        *self.colors.borrow_mut().entry(root.to_owned()).or_insert_with(|| crate::project_widget::color_of(root))
    }

    fn name_of(&self, item: &Item) -> SharedString {
        match item {
            Item::Place(machine) => machine_name(machine),
            Item::Trouble(name) => name.to_string().into(),
            Item::Scratch => crate::scratches::PLACE.into(),
            Item::Group(id) => self.groups.get(*id).map(|group| group.name.clone()).unwrap_or_default().into(),
            Item::Project(root) => name_of(root),
            Item::Worktree(root) => self.name_of_worktree(root),
            Item::MoreWorktrees(main) => worktrees::all_text(self.all_worktrees(main).len()),
            Item::Clone(id) => self.clone_row(*id).map(|row| row.name.clone()).unwrap_or_default(),
            Item::More(machine) if self.shows_all.contains(machine) => FEWER_TEXT.into(),
            Item::More(machine) => more_text(self.closed_on(machine).len() - CLOSED),
        }
    }

    fn name_of_worktree(&self, root: &MachinePath) -> SharedString {
        let known = self.worktree(root).map(|worktree| worktree.name.clone());
        known.or_else(|| self.branch_of_worktree(root)).unwrap_or_else(|| name_of(root))
    }

    /// The list, for the debug port: a line for each, as the open one has them. A menu's line is marked, and while it searches, the one
    /// that Enter opens.
    pub fn describe(&self, cx: &App) -> Vec<String> {
        let lead = self.tree.read(cx).selected();
        let front = self.front_line(cx);
        let line = |item: Item| {
            let depth = if self.found.is_some() { 0 } else { self.above(&item).len() };
            let mark = if front.as_ref() == Some(&item) { "*" } else { " " };
            let mut line = format!("{mark} {}{}", "  ".repeat(depth), self.name_of(&item));
            match &item {
                Item::Group(id) => {
                    let count = self.groups.projects(Some(*id)).len();
                    line += "/";
                    line.extend((count > 0 && !self.tree.read(cx).is_expanded(&item)).then(|| format!(" +{count}")));
                    line += if self.is_group_active(*id) { "" } else { " (closed)" };
                }
                Item::Project(root) => {
                    line.extend(self.branch_of(root).map(|branch| format!(" {branch}")));
                    line += if self.is_pinned(root) { " (pinned)" } else { "" };
                    line += if self.row(root).is_none() { " (closed)" } else { "" };
                    let count = self.below(&item).count;
                    line.extend((count > 0 && !self.tree.read(cx).is_expanded(&item)).then(|| format!(" +{count}")));
                }
                Item::Worktree(root) => line += if self.row(root).is_none() { " (closed)" } else { "" },
                Item::Clone(id) => line.extend(self.clone_row(*id).map(|row| format!("\t{}", row.status))),
                Item::Place(machine) => {
                    line.extend(Standing::of(machine, cx).note().map(|note| format!("\t{note}")));
                    line += if self.is_shut(machine, cx) { " (shut)" } else { "" };
                }
                Item::Trouble(name) => {
                    let machine = Machine::Server(name.clone());
                    line.extend(self.trouble_text(&machine, cx).map(|(text, link)| format!("\t{text}\t{link}")));
                }
                Item::Scratch | Item::More(_) | Item::MoreWorktrees(_) => {}
            }
            line += if self.menu.is_open() && self.menu_item.as_ref() == Some(&item) { " (menu)" } else { "" };
            line + if self.found.is_some() && lead == Some(&item) { " <" } else { "" }
        };
        let mut lines = Vec::new();
        for machine in &self.machines {
            let mut items = Vec::new();
            items.extend(self.trouble(machine, cx));
            self.items(machine).into_iter().for_each(|item| self.add_with_below(item, &mut items, cx));
            let name = machine_name(machine);
            let head = match &self.found {
                Some(_) => format!("{name}, {} found", items.len()),
                None => {
                    let mark = if self.shown == Shown::Home(machine.clone()) { "* " } else { "" };
                    format!("{mark}{}", line(Item::Place(machine.clone())).trim_start_matches(['*', ' ']))
                }
            };
            lines.push(head);
            lines.extend(items.into_iter().map(line));
        }
        lines
    }

    fn add_with_below(&self, item: Item, items: &mut Vec<Item>, cx: &App) {
        items.push(item.clone());
        if self.tree.read(cx).is_expanded(&item) {
            let group = if let Item::Group(id) = item { self.groups.get(id) } else { None };
            let below = group.map_or_else(|| self.below(&item).items, |group| self.lines_in(group));
            below.into_iter().for_each(|item| self.add_with_below(item, items, cx));
        }
    }

    /// The focus comes to the list, at the project in front.
    pub(crate) fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match state(cx) {
            None => return,
            Some(SidebarState::Hidden) => set_state(Some(SidebarState::Open), cx),
            Some(_) => {}
        }
        self.update_rows(cx);
        if self.focus.is_focused(window) {
            return;
        }
        self.end_search(cx);
        let machine = self.front().map(|front| self.machine_of(&front)).unwrap_or_default();
        self.set_shut(&[machine], false, cx);
        self.remember_focus(window, cx);
        window.focus(&self.focus, cx);
        self.go_to_front(cx);
    }

    /// Whether the list or its field has the focus.
    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.field.read(cx).is_focused(window)
    }

    /// Keeps what has the focus before it comes here.
    fn remember_focus(&mut self, window: &Window, cx: &App) {
        if !self.has_focus(window, cx) {
            self.came_from = window.focused(cx);
        }
    }

    /// What the focus goes back to if the list has it, for a project that remembers its focus.
    pub(crate) fn gives_back(&mut self, window: &Window, cx: &App) -> Option<Option<FocusHandle>> {
        self.has_focus(window, cx).then(|| self.came_from.take())
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.came_from.take() {
            Some(came_from) => window.focus(&came_from, cx),
            None => projects_window::focus_shown(cx),
        }
    }

    fn on_tree(&mut self, _: &Entity<Tree<Item>>, event: &TreeEvent<Item>, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TreeEvent::Activated(item) => self.open_item(item, window, cx),
            TreeEvent::ContextMenu { id: Some(item), position } => self.show_line_menu(item, *position, window, cx),
            TreeEvent::ExpansionChanged(item) => {
                self.expansion_changed(item, cx);
                cx.notify();
            }
            TreeEvent::Edited { id: Item::Group(id), text } => self.rename_group(*id, text, cx),
            _ => {}
        }
    }

    /// Does what a click on a line does. All projects show again once one was opened.
    pub(crate) fn open_item(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if let Item::More(machine) = item {
            if !self.shows_all.remove(machine) {
                self.shows_all.insert(machine.clone());
            }
            return self.relist(cx);
        }
        if let Item::Trouble(name) = item {
            return self.trouble_clicked(name.clone(), window, cx);
        }
        self.end_search(cx);
        if self.has_focus(window, cx) {
            self.leave(window, cx);
        }
        match item {
            Item::Project(root) | Item::Worktree(root) => show(root, cx),
            Item::Clone(id) => projects_window::show_clone(*id, cx),
            Item::Place(machine) => projects_window::show_home(machine.clone(), cx),
            Item::Scratch => projects_window::show_scratch(cx),
            Item::Group(id) => projects_window::show_group(*id, cx),
            Item::MoreWorktrees(main) => projects_window::show_worktrees(main.clone(), cx),
            Item::More(_) | Item::Trouble(_) => {}
        }
    }

    /// The keys that the field leaves to the list: Up and Down go through what it finds, or else into the list, Enter opens the line
    /// they are at, and Escape goes back to where the focus was once the field is empty.
    fn field_key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let items = self.found.as_ref().map(|found| found.items.clone()).unwrap_or_default();
        let lead = self.lead(cx).and_then(|lead| items.iter().position(|item| *item == lead)).unwrap_or(0);
        match (event.keystroke.key.as_str(), self.found.is_some()) {
            (key @ ("up" | "down"), true) => {
                let to = if key == "up" { lead.saturating_sub(1) } else { (lead + 1).min(items.len().saturating_sub(1)) };
                if let Some(item) = items.get(to) {
                    self.go_to(item.clone(), cx);
                }
            }
            ("up" | "down", false) => {
                window.focus(&self.focus, cx);
                self.go_to_front(cx);
            }
            ("enter", _) => {
                if let Some(item) = items.get(lead) {
                    self.open_item(item, window, cx);
                }
            }
            ("escape", false) => self.leave(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The keys beside those of every tree: Space opens a line, Alt+Up and Alt+Down move a project or a group (`CommonShortcuts.MOVE_UP`,
    /// `MOVE_DOWN`), Delete closes the one and deletes the other, and Escape goes back to where the focus was, or first ends a search. The
    /// folded list, which isn't a tree, has Up, Down, Home, End and Enter here too, and Left and Right for its groups. While something is
    /// typed in it, the first four go through the projects that have it.
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // They are the name's then.
        if self.naming.is_some() {
            return;
        }
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let searches = self.search.is_active();
        if !searches && ActionKeystrokes::matches("$Delete", &event.keystroke, cx) {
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
        if key == "escape" {
            match self.found.is_some() {
                true => self.end_search(cx),
                false => self.leave(window, cx),
            }
            return cx.stop_propagation();
        }
        let Some(lead) = self.lead(cx) else { return };
        if moves {
            let change = self.places.borrow().step(&lead, key == "down");
            change.into_iter().for_each(|change| self.move_to(change, cx));
            return cx.stop_propagation();
        }
        if !self.is_open && matches!(key, "left" | "right") {
            self.expand_cell(&lead, key == "right", cx);
            return cx.stop_propagation();
        }
        let stops = self.stops(cx);
        let at = stops.iter().position(|item| *item == lead).unwrap_or(0);
        let to = match key {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(stops.len() - 1),
            "home" => 0,
            "end" => stops.len() - 1,
            "enter" | "space" => {
                self.open_item(&lead, window, cx);
                return cx.stop_propagation();
            }
            _ => return,
        };
        cx.stop_propagation();
        self.go_to(stops[to].clone(), cx);
    }

    /// Closes the project that the keys are at, or takes what isn't open off the list. The keys stay in the list, where they go on to the
    /// next line. A group is deleted.
    fn close_lead(&mut self, cx: &mut Context<Self>) {
        if let Some(Item::Group(id)) = self.lead(cx) {
            return self.delete_group(id, cx);
        }
        let Some(lead) = self.lead(cx).filter(|lead| matches!(lead, Item::Project(_) | Item::Worktree(_) | Item::Clone(_))) else { return };
        let stops = self.stops(cx);
        let at = stops.iter().position(|item| *item == lead).unwrap_or(0);
        // One that is pinned or in a group keeps its place, as does one with worktrees that stay open, and a worktree stays below its
        // project.
        let stays = match &lead {
            Item::Project(root) => self.is_pinned(root) || self.is_grouped(root) || self.open_worktrees(root).next().is_some(),
            Item::Worktree(_) => self.is_open,
            _ => false,
        };
        let is_more = |item: &Item| matches!(item, Item::More(_) | Item::MoreWorktrees(_));
        if !stays
            && let Some(next) = stops.get(at + 1).filter(|next| !is_more(next)).or(at.checked_sub(1).and_then(|above| stops.get(above)))
        {
            self.go_to(next.clone(), cx);
        }
        // The project that comes to the front instead of it takes the focus.
        self.close_then(&lead, cx, projects_window::focus_project_list);
    }

    /// Whether [`Self::close`] does something: a closed project stays if it is pinned, in a group or a worktree of it is open, and a closed
    /// worktree stays as long as there is one. A repository that is no project isn't in the list.
    fn can_close(&self, item: &Item) -> bool {
        match item {
            Item::Project(root) => self.row(root).is_some() || self.closed.contains(root),
            Item::Worktree(root) => self.row(root).is_some(),
            Item::Group(_) | Item::Scratch => false,
            _ => true,
        }
    }

    /// Closes an open project, and takes what isn't open off the list.
    pub(crate) fn close(&self, item: &Item, cx: &mut App) {
        self.close_then(item, cx, |_| {});
    }

    fn close_then(&self, item: &Item, cx: &mut App, then: impl FnOnce(&mut App) + 'static) {
        match item {
            _ if !self.can_close(item) => {}
            Item::Project(root) | Item::Worktree(root) if self.row(root).is_some() => {
                return projects_window::close_projects_then(vec![root.clone()], projects_window::Terminals::Ask, cx, then);
            }
            Item::Project(root) => self.forget(root, cx),
            Item::Clone(id) => projects_window::remove_clone(*id, cx),
            Item::Worktree(_)
            | Item::Place(_)
            | Item::Trouble(_)
            | Item::Scratch
            | Item::Group(_)
            | Item::More(_)
            | Item::MoreWorktrees(_) => {}
        }
        then(cx);
    }

    /// Takes a closed project out of the recent ones, and its worktrees, for which it would stay in the list.
    fn forget(&self, root: &MachinePath, cx: &mut App) {
        for worktree in self.all_worktrees(root) {
            jolt_settings::recent_projects::remove(&worktree);
        }
        crate::forget_project(root, cx);
    }

    /// The menu of a line of the list, which shows that it is for that one.
    fn show_line_menu(&mut self, item: &Item, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_menu(item, position, window, cx);
        self.menu_item = Some(item.clone());
    }

    pub(crate) fn show_menu(&mut self, item: &Item, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_item = None;
        match item {
            Item::Project(root) if self.row(root).is_some() => self.show_row_menu(root.clone(), position, window, cx),
            Item::Project(root) => self.show_closed_menu(root.clone(), position, window, cx),
            Item::Worktree(root) => self.show_worktree_menu(root.clone(), position, window, cx),
            Item::Clone(id) => self.show_clone_menu(*id, position, window, cx),
            Item::Group(id) => self.show_group_menu(*id, position, window, cx),
            Item::Scratch => self.show_scratch_menu(position, window, cx),
            Item::Place(Machine::Server(name)) | Item::Trouble(name) => self.show_server_menu(name.clone(), position, window, cx),
            Item::Place(Machine::Local) | Item::More(_) | Item::MoreWorktrees(_) => self.show_state_menu(position, window, cx),
        }
    }

    fn show_row_menu(&mut self, root: MachinePathBuf, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let text = |id: &str, text: &'static str| ActionTexts::text(id, None, cx).unwrap_or(text.into());
        let mut others = MenuItem::new("CloseOtherProjects", text("CloseOtherProjects", "Close Other Projects"));
        others.set_enabled(self.rows.len() > 1);
        let mut entries =
            vec![MenuEntry::Item(MenuItem::new("CloseProject", text("CloseProject", "Close Project"))), MenuEntry::Item(others)];
        entries.extend(self.place_entries(&root));
        entries.extend(self.worktree_entries(&root));
        entries.extend([MenuEntry::Separator, MenuEntry::Item(MenuItem::new("CopyAbsolutePath", "Copy Path"))]);
        entries.extend(context_menus::reveal_entry(&root));
        let chosen = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "CloseProject" => projects_window::close_projects(vec![root.clone()], cx),
            "CloseOtherProjects" => {
                let others = this.rows.iter().map(|row| row.root.clone()).filter(|other| *other != root).collect();
                projects_window::close_projects(others, cx);
            }
            NEW_WORKTREE => worktree_operations::new_worktree(root.clone(), None, cx),
            SHOW_WORKTREES => projects_window::show_worktrees(root.clone(), cx),
            "CopyAbsolutePath" => jolt_ui::clipboard::write(root.display().to_string(), cx),
            "RevealIn" => context_menus::reveal(&root, cx),
            place => this.place_chosen(&root, place, window, cx),
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    /// What makes a worktree of the project's repository, if it has one that git may run in, and what shows those that there are.
    fn worktree_entries(&self, root: &MachinePath) -> Vec<MenuEntry> {
        if !self.has_repository(root) {
            return Vec::new();
        }
        let mut new = MenuItem::new(NEW_WORKTREE, NEW_WORKTREE_TEXT);
        new.set_enabled(self.can_have_worktrees(root));
        let show = (!self.all_worktrees(root).is_empty()).then(|| MenuItem::new(SHOW_WORKTREES, "Show Worktrees"));
        std::iter::once(MenuEntry::Separator).chain([new].into_iter().chain(show).map(MenuEntry::Item)).collect()
    }

    fn pin_text(&self, root: &MachinePath) -> &'static str {
        if self.is_pinned(root) { "Unpin" } else { "Pin" }
    }

    fn toggle_pinned(&self, root: &MachinePath, cx: &mut App) {
        projects_window::set_pinned(root.to_owned(), !self.is_pinned(root), cx);
    }

    fn show_clone_menu(&mut self, id: EntityId, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.clone_row(id).cloned() else { return };
        let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
        let remove = item("remove", REMOVE_TEXT);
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

    fn show_closed_menu(&mut self, root: MachinePathBuf, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let item = |id: &'static str, text: &'static str| MenuEntry::Item(MenuItem::new(id, text));
        let mut entries = vec![item("open", "Open")];
        entries.extend(self.place_entries(&root));
        entries.extend(self.can_close(&Item::Project(root.clone())).then(|| item("remove", REMOVE_TEXT)));
        entries.extend(self.worktree_entries(&root));
        entries.extend([MenuEntry::Separator, item("CopyAbsolutePath", "Copy Path")]);
        entries.extend(context_menus::reveal_entry(&root));
        let chosen = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "open" => this.open_item(&Item::Project(root.clone()), window, cx),
            "remove" => this.forget(&root, cx),
            NEW_WORKTREE => worktree_operations::new_worktree(root.clone(), None, cx),
            SHOW_WORKTREES => projects_window::show_worktrees(root.clone(), cx),
            "CopyAbsolutePath" => jolt_ui::clipboard::write(root.display().to_string(), cx),
            "RevealIn" => context_menus::reveal(&root, cx),
            place => this.place_chosen(&root, place, window, cx),
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    fn show_scratch_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let new = MenuItem::new(NEW_SCRATCH_FILE, crate::scratches::new_file_text(cx));
        let reveal = MenuItem::new("RevealIn", context_menus::reveal_text());
        let entries = vec![MenuEntry::Item(new), MenuEntry::Separator, MenuEntry::Item(reveal)];
        let chosen = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            NEW_SCRATCH_FILE => projects_window::new_scratch_file(cx),
            _ => {
                if let Some(folder) = crate::scratches::place() {
                    context_menus::reveal(&folder, cx);
                }
            }
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    fn show_state_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| state_chosen(&id, cx);
        ContextMenu::show(self, |this| &mut this.menu, state_menu(cx), position, chosen, window, cx);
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
        self.is_open || self.element_count() > 0
    }

    /// What is typed in the open list goes to its field.
    fn start_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_open {
            return self.show_search(text, window, cx);
        }
        TextField::focus(&self.field, window, cx);
        self.field.update(cx, |field, cx| {
            field.move_to_end(cx);
            field.type_text(text, cx);
        });
    }

    fn element_count(&self) -> usize {
        self.cells().len()
    }

    fn element_text(&self, index: usize, _: &App) -> Option<String> {
        Some(self.name_of(self.cells().get(index)?).to_string())
    }

    fn selected_element(&self) -> Option<usize> {
        self.element_count().checked_sub(1).map(|last| self.lead_cell.min(last))
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(cell) = self.cells().into_iter().nth(index) {
            self.go_to(cell, cx);
        }
    }
}

impl Render for ProjectSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let was_open = std::mem::replace(&mut self.is_open, state(cx) == Some(SidebarState::Open));
        // A worktree has an icon there, also one that a collapsed project stood for.
        if was_open && !self.is_open && self.tree.read(cx).selected() == self.front_line(cx).as_ref() {
            cx.defer_in(window, |this, _, cx| this.go_to_front(cx));
        }
        let is_field_gone = !self.is_open && (self.found.is_some() || self.field.read(cx).is_focused(window));
        let is_gone = matches!(state(cx), None | Some(SidebarState::Hidden));
        self.menu_item.take_if(|_| !self.menu.is_open());
        self.tree.update(cx, |tree, _| tree.set_menu_row(self.menu_item.clone()));
        if is_gone && self.focus.is_focused(window) || is_field_gone {
            cx.defer_in(window, move |this, window, cx| {
                this.end_search(cx);
                if is_gone && this.focus.is_focused(window) || this.field.read(cx).is_focused(window) {
                    this.leave(window, cx);
                }
            });
        }
        if self.is_open && self.search.is_active() {
            cx.defer_in(window, |this, _, cx| this.cancel_search(cx));
        }
        let content = self.frame.clone().and_then(|frame| match state(cx)? {
            SidebarState::Open => Some(self.render_open(frame, cx)),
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
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    this.menu_item = None;
                    this.show_state_menu(event.position, window, cx);
                }),
            )
            .children(content)
            .child(canvas(|_, _, _| {}, move |_, _, window, cx| typed(window, cx)).absolute().size_0())
            .children(search)
            .children(self.menu.render(window))
    }
}

const REMOVE_TEXT: &str = "Remove from List";
pub(crate) const NEW_WORKTREE_TEXT: &str = "New Worktree\u{2026}";
pub(crate) const FEWER_TEXT: &str = "Show fewer";

/// The text of a line that shows `count` others.
pub(crate) fn more_text(count: usize) -> SharedString {
    format!("Show {count} more").into()
}

const PIN: &str = "pin";
const NEW_WORKTREE: &str = "Git.CreateNewWorkingTree";
const NEW_SCRATCH_FILE: &str = "NewScratchFile";

pub(crate) const LAPTOP: &str = "own/laptop.svg";
const SHOW_WORKTREES: &str = "worktrees";
/// Of the line that opens the page with all of them.
const ALL_WORKTREES: &str = general::MORE_HORIZONTAL;
/// `AllIcons.Vcs.Branch`.
pub(crate) const BRANCH: &str = "expui/general/vcs.svg";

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
fn show(root: &MachinePath, cx: &mut App) {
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
