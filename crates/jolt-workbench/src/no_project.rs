//! What a window shows while it has no project in front: this computer's home, with ways to open a project and a table of those that
//! there are. For a project that is being cloned it says how far that is, and it has the pages with what is in a group and with all
//! worktrees of a project. Jolt's own: IntelliJ has a window of another kind for it, the welcome screen.

mod changes;
mod group;
mod rows;
mod scratch_files;
mod server;
mod table;
mod usage;
mod worktrees;

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, ExternalPaths, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, img, px, size,
};
use jolt_protocol::MachineDescription;
use jolt_ui::application_activation::ApplicationActivation;
use jolt_ui::button::{self, Button};
use jolt_ui::current_theme::{islands, window as window_theme};
use jolt_ui::floating_menu_bar::FloatingMenuBar;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::list_popup::PopupWindow;
use jolt_ui::menu_bar::MenuBar;
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActiveTheme, icon};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

pub(crate) use server::{connection_text, time_of_day};

use crate::bar_focus::{BarFocus, PassesTo};
use crate::cloning::{CloneState, Cloning};
use crate::groups::GroupId;
use crate::island::IslandCorners;
use crate::main_toolbar::{self, MainToolbarModel, MenuPlace, ToolbarSubject, ToolbarWidget, WidgetClick};
use crate::project_sidebar::{self, ProjectSidebar, Shown, SidebarFrame, ToolbarPart};
use crate::workbench::{TopRow, menu, top_rows};
use crate::{main_menu, project_widget, projects_window};

/// How wide the home is at most, and the room around it.
const WIDTH: f32 = 960.;
const TOP: f32 = 28.;
const PAGE_SIDE: f32 = 24.;
const PAGE_BOTTOM: f32 = 24.;
/// The same of what is said of a clone.
const CLONE_WIDTH: f32 = 560.;
const CLONE_TOP: f32 = 84.;
/// The room between the home's parts, and at the sides of each.
const GAP: f32 = 22.;
const PADDING: f32 = 8.;
const BUTTON_GAP: f32 = 8.;
const LOGO_HEIGHT: f32 = 40.;
/// The bar that tells how far a clone is, and the room between what is said of it.
const BAR_WIDTH: f32 = 360.;
const BAR_GAP: f32 = 12.;
const LINE_GAP: f32 = 6.;

/// What it is about.
enum Content {
    /// The home of a computer.
    Home(Machine),
    Group(GroupId),
    /// A project on its way here.
    Clone {
        cloning: Entity<Cloning>,
        _changes: Subscription,
    },
    Worktrees(Entity<worktrees::WorktreesPage>),
}

pub(crate) struct NoProject {
    focus: FocusHandle,
    sidebar: Entity<ProjectSidebar>,
    toolbar_focus: Entity<BarFocus>,
    menu_bar: Entity<MenuBar>,
    floating_menu_bar: Option<Entity<FloatingMenuBar>>,
    context_menu: ContextMenu,
    /// The popup of a button in the toolbar or the list of projects.
    popup: Option<PopupWindow>,
    popup_of: Option<ToolbarWidget>,
    /// Where the window's buttons are for: they are placed again as the header's height changes.
    header_height: Pixels,
    content: Content,
    /// What a server is, once it has said that.
    description: Option<(Machine, MachineDescription)>,
    table: table::Table,
    changes: changes::Changes,
    usage: usage::Usage,
    scratches: scratch_files::ScratchFiles,
    /// What the main menu knows of the window.
    full_screen: Option<bool>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

/// What something is doing, or why it has failed.
fn render_state(title: String, has_failed: bool, text: &str, cx: &App) -> gpui::Div {
    let muted = window_theme::info_foreground(cx.theme());
    div()
        .px(px(PADDING))
        .flex()
        .flex_col()
        .gap(px(LINE_GAP))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(PADDING))
                .children(has_failed.then(|| icon("expui/status/error.svg").size(px(16.))))
                .child(div().min_w_0().truncate().font_weight(FontWeight::BOLD).child(title)),
        )
        // Git's reasons are lines.
        .child(div().text_color(muted).children(text.lines().map(|line| div().child(line.to_owned()))))
}

/// The page with only that, and what can be done.
pub(crate) fn state_page(title: String, has_failed: bool, text: &str, buttons: Vec<Button>, cx: &App) -> gpui::Div {
    let buttons = (!buttons.is_empty()).then(|| {
        let row = div().pt(px(PADDING - button::INSETS)).ml(px(-button::INSETS)).flex().flex_wrap();
        row.gap(px(BUTTON_GAP - 2. * button::INSETS)).children(buttons)
    });
    let state = div().w_full().max_w(px(CLONE_WIDTH)).pt(px(CLONE_TOP)).child(render_state(title, has_failed, text, cx).children(buttons));
    div().flex_1().min_w_0().h_full().px(px(PAGE_SIDE)).flex().flex_col().items_center().child(state)
}

impl NoProject {
    pub fn new(sidebar: Entity<ProjectSidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(jolt_settings::product_name());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        main_menu::no_project(cx);
        // The table has what the list knows.
        cx.observe_in(&sidebar, window, |this, _, window, cx| {
            if matches!(this.content, Content::Group(_)) {
                window.set_window_title(&this.title(cx));
            }
            this.update_table(Task::ready(()), cx);
        })
        .detach();
        if let Some(updates) = crate::AppUpdate::get(cx) {
            cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        }
        let scroll = ScrollHandle::new();
        let mut this = Self {
            focus,
            sidebar,
            toolbar_focus: cx.new(|cx| BarFocus::new(PassesTo::SamePlace, cx)),
            menu_bar: menu::new_menu_bar(window, cx),
            floating_menu_bar: None,
            context_menu: ContextMenu::default(),
            popup: None,
            popup_of: None,
            header_height: px(0.),
            content: Content::Home(Machine::Local),
            description: None,
            table: table::Table::default(),
            changes: changes::Changes::default(),
            usage: usage::Usage::new(cx),
            scratches: scratch_files::ScratchFiles::default(),
            full_screen: None,
            scrollbar: scrollbar::for_handle(&scroll, cx),
            scroll,
        };
        cx.observe_global::<crate::workers::servers::Servers>(|this, cx| {
            this.describe_server(cx);
            cx.notify();
        })
        .detach();
        // Others may have worked on the projects in the meantime.
        cx.observe_global::<ApplicationActivation>(|this, cx| {
            if ApplicationActivation::is_active(cx) {
                this.read_changes(true, cx);
                this.read_usage(cx);
                this.read_scratches(cx);
            }
        })
        .detach();
        this.update_table(Task::ready(()), cx);
        this.read_changes(true, cx);
        this.read_usage(cx);
        this.read_scratches(cx);
        this
    }

    /// The clone that this is about.
    pub fn clone_shown(&self) -> Option<&Entity<Cloning>> {
        if let Content::Clone { cloning, .. } = &self.content { Some(cloning) } else { None }
    }

    /// The computer whose home shows.
    fn home(&self) -> Option<&Machine> {
        if let Content::Home(machine) = &self.content { Some(machine) } else { None }
    }

    /// Whether this computer's home shows.
    fn shows_home(&self) -> bool {
        self.home() == Some(&Machine::Local)
    }

    /// Whether it has a table of projects.
    fn shows_projects(&self) -> bool {
        matches!(self.content, Content::Home(_) | Content::Group(_))
    }

    /// The name of what it shows, for the window's title.
    fn title(&self, cx: &App) -> SharedString {
        match &self.content {
            Content::Home(Machine::Local) => jolt_settings::product_name().into(),
            Content::Home(machine) => project_sidebar::machine_name(machine),
            Content::Group(id) => self.sidebar.read(cx).group_names(*id).pop().unwrap_or_default(),
            Content::Clone { cloning, .. } => cloning.read(cx).name().clone(),
            Content::Worktrees(page) => project_sidebar::name_of(page.read(cx).root()),
        }
    }

    /// The same for the list of projects.
    pub fn shown(&self, cx: &App) -> Shown {
        match &self.content {
            Content::Home(machine) => Shown::Home(machine.clone()),
            Content::Group(id) => Shown::Group(*id),
            Content::Clone { cloning, .. } => Shown::Clone(cloning.entity_id()),
            Content::Worktrees(page) => Shown::Worktrees(page.read(cx).root().to_owned()),
        }
    }

    pub fn take_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = if let Content::Worktrees(page) = &self.content { page.focus_handle(cx) } else { self.focus.clone() };
        window.focus(&focus, cx);
    }

    fn set_content(&mut self, content: Content, cx: &mut Context<Self>) {
        if let Content::Worktrees(page) = std::mem::replace(&mut self.content, content) {
            page.update(cx, |page, cx| page.left(cx));
        }
    }

    /// Shows the page with all worktrees of the repository whose own folder is `main`.
    pub fn show_worktrees(&mut self, main: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown(cx) != Shown::Worktrees(main.clone()) {
            window.set_window_title(&format!("{} \u{2013} Worktrees", project_sidebar::name_of(&main)));
            let sidebar = self.sidebar.clone();
            self.set_content(Content::Worktrees(cx.new(|cx| worktrees::WorktreesPage::new(main, sidebar, cx))), cx);
        }
        self.take_focus(window, cx);
        cx.notify();
    }

    /// Shows the page with what is in a group.
    pub fn show_group(&mut self, id: GroupId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_content(Content::Group(id), cx);
        window.set_window_title(&self.title(cx));
        window.focus(&self.focus, cx);
        self.scroll.set_offset(Default::default());
        self.update_table(Task::ready(()), cx);
        self.read_usage(cx);
        cx.notify();
    }

    /// Says how far `cloning` is.
    pub fn show_clone(&mut self, cloning: Entity<Cloning>, window: &mut Window, cx: &mut Context<Self>) {
        let changes = cx.observe(&cloning, |_, _, cx| cx.notify());
        self.show(Content::Clone { cloning, _changes: changes }, Task::ready(()), window, cx);
    }

    /// Shows a computer's home. Something else has to be `ended` before that looks for repositories.
    pub fn show_home(&mut self, machine: Machine, ended: Task<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(Content::Home(machine), ended, window, cx);
        self.describe_server(cx);
    }

    fn show(&mut self, content: Content, ended: Task<()>, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.set_content(content, cx);
        window.set_window_title(&self.title(cx));
        self.scroll.set_offset(Default::default());
        self.update_table(ended, cx);
        self.read_usage(cx);
        self.read_scratches(cx);
    }

    /// The window shows a project from now on.
    pub fn left(&mut self, cx: &mut Context<Self>) {
        self.set_content(Content::Home(Machine::Local), cx);
        self.context_menu.close(cx);
        if let Some(popup) = self.popup.take() {
            popup.close(cx);
        }
    }

    fn widget_clicked(&mut self, widget: ToolbarWidget, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let popup = match widget {
            ToolbarWidget::MainMenu => return self.menu_bar.update(cx, |menu, cx| menu.toggle(window, cx)),
            ToolbarWidget::Sidebar => return project_sidebar::toggle(cx),
            ToolbarWidget::Update => return crate::workbench::app_updates::button_clicked_without_project(bounds, window, cx),
            ToolbarWidget::Settings => {
                // The rest acts on a project.
                let entries = crate::workbench::settings_entries(|id| (id == "ShowSettings").then_some(true), cx);
                let chosen = |_: SharedString, cx: &mut App| jolt_settings::open(None, cx);
                let origin = project_sidebar::popup_origin(bounds, window, cx);
                PopupWindow::open(
                    None,
                    jolt_ui::list_popup::from_menu(entries),
                    jolt_ui::list_popup::ListStyle::actions(),
                    origin,
                    window,
                    chosen,
                    cx,
                )
            }
            _ => match project_widget::open_popup(widget, bounds, window, cx) {
                Some(popup) => popup,
                None => return,
            },
        };
        self.popup = Some(popup);
        self.popup_of = Some(widget);
        cx.notify();
    }

    fn perform(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            jolt_ui::SHOW_CONTEXT_MENU if self.focus.is_focused(window) && self.shows_projects() => {
                if !self.show_selected_menu(window, cx) {
                    cx.propagate();
                }
            }
            "NextProjectWindow" | "PreviousProjectWindow" => {
                if let Some(next) = crate::open_projects::project_beside(None, id == "NextProjectWindow", cx) {
                    crate::reopen_project(next, window.window_handle(), cx);
                }
            }
            "NewScratchFile" => projects_window::new_scratch_file(cx),
            "CloseAllProjects" => crate::close_projects(crate::open_project_folders(cx), cx),
            main_menu::SHOW_MENU => self.menu_bar.update(cx, |menu, cx| menu.toggle(window, cx)),
            "ToggleFullScreen" => window.toggle_fullscreen(),
            "MinimizeCurrentWindow" if cfg!(target_os = "macos") => window.minimize_window(),
            "ZoomCurrentWindow" if cfg!(target_os = "macos") => window.zoom_window(),
            _ => match id.strip_prefix(main_menu::PROJECT_ACTION) {
                Some(path) => crate::reopen_project(path.into(), window.window_handle(), cx),
                None => cx.propagate(),
            },
        }
    }

    /// The keys of the table, or Enter for the button of a clone that failed.
    fn key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if menu::open_by_letter(&self.menu_bar, self.floating_menu_bar.as_ref(), key, window, cx) {
            return cx.stop_propagation();
        }
        if key.key == "tab" && !key.modifiers.modified() {
            window.focus_next(cx);
            return cx.stop_propagation();
        }
        if key.key == "tab" && key.modifiers == gpui::Modifiers::shift() {
            window.focus_prev(cx);
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) {
            return;
        }
        let is_taken = match &self.content {
            Content::Home(_) | Content::Group(_) => self.table_key(key, window, cx),
            Content::Worktrees(_) => false,
            Content::Clone { cloning, .. } => {
                let clone = cloning.clone();
                let starts = key.key == "enter" && !key.modifiers.modified() && matches!(clone.read(cx).state(), CloneState::Failed(_));
                if starts {
                    clone.update(cx, |clone, cx| clone.start(cx));
                }
                starts
            }
        };
        if is_taken {
            cx.stop_propagation();
        }
    }

    /// What it shows, for the debug port.
    pub fn describe(&self, cx: &App) -> Vec<String> {
        let clone = match &self.content {
            Content::Home(machine @ Machine::Server(_)) => {
                return self.describe_home(machine, cx).into_iter().chain(self.describe_table(cx)).collect();
            }
            Content::Home(_) => return self.describe_table(cx).into_iter().chain(self.describe_scratches()).collect(),
            Content::Group(_) => return self.describe_table(cx),
            Content::Worktrees(page) => return page.read(cx).describe(cx),
            Content::Clone { cloning, .. } => cloning.read(cx),
        };
        let said = match clone.state() {
            CloneState::Failed(error) => error,
            _ => clone.line(),
        };
        vec![format!("clone {} {}\t{said}", clone.name(), clone.status())]
    }

    /// How far the clone is, or why there is none.
    fn render_clone(clone: &Entity<Cloning>, cx: &mut Context<Self>) -> AnyElement {
        let id = clone.entity_id();
        let shown = clone.read(cx);
        let name = shown.name();
        let (title, text) = match shown.state() {
            CloneState::Running => (format!("Cloning {name}\u{2026}"), shown.line().clone()),
            CloneState::Failed(error) => (format!("Cannot clone {name}"), error.clone()),
            CloneState::Done => (format!("Cloned {name}"), project_widget::path_to_display(shown.folder()).into()),
        };
        let has_failed = matches!(shown.state(), CloneState::Failed(_));
        let below = match shown.state() {
            CloneState::Running => {
                let stop = LinkLabel::new("stop-clone", "Stop").action().on_click(move |_, _, cx| projects_window::remove_clone(id, cx));
                let bar = div().w(px(BAR_WIDTH)).min_w_0().child(shown.bar().clone());
                Some(div().pt(px(LINE_GAP)).flex().items_center().gap(px(BAR_GAP)).child(bar).child(stop))
            }
            CloneState::Failed(_) => {
                let (again, edited) = (clone.clone(), clone.clone());
                let again = Button::new("clone-again", "Try Again").default_button(true).on_click(move |_, _, cx| {
                    again.update(cx, |clone, cx| clone.start(cx));
                });
                let edit = Button::new("edit-clone", "Edit\u{2026}").on_click(move |_, _, cx| projects_window::edit_clone(&edited, cx));
                let buttons = div().pt(px(PADDING - button::INSETS)).ml(px(-button::INSETS)).flex().flex_wrap();
                Some(buttons.gap(px(BUTTON_GAP - 2. * button::INSETS)).child(again).child(edit))
            }
            CloneState::Done => None,
        };
        render_state(title, has_failed, &text, cx).children(below).into_any_element()
    }

    /// The logo, and what opens projects.
    fn render_top(window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (name, svg): (_, &'static [u8]) = match cx.theme().is_dark() {
            true => ("jolt-on-black", include_bytes!("../images/jolt-on-black.svg")),
            false => ("jolt-on-white", include_bytes!("../images/jolt-on-white.svg")),
        };
        /// The drawing's own size.
        const DRAWN: (f32, f32) = (256.2, 99.6);
        let area = size(px(LOGO_HEIGHT * DRAWN.0 / DRAWN.1), px(LOGO_HEIGHT));
        let image = jolt_ui::drawing_in(name, svg, area, window, cx).map(|image| img(image).w(area.width).h(area.height));
        // The room that a button has around it for its focus is part of the padding and of the gap.
        let buttons = div()
            .m(px(-button::INSETS))
            .flex()
            .flex_wrap()
            .gap(px(BUTTON_GAP - 2. * button::INSETS))
            .child(Button::new("open-folder", "Open Folder\u{2026}").on_click(|_, _, cx| crate::open_project_with_chooser(cx)))
            .child(Button::new("clone", "Clone Repository\u{2026}").on_click(|_, _, cx| projects_window::clone_repository(cx)))
            .child(
                Button::new("new-scratch-file", crate::scratches::new_file_text(cx))
                    .on_click(|_, _, cx| projects_window::new_scratch_file(cx)),
            );
        let logo = div().w(area.width).h(area.height).flex_none().children(image);
        div().px(px(PADDING)).flex().flex_wrap().items_center().justify_between().gap(px(GAP)).child(logo).child(buttons)
    }

    fn render_middle(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Content::Worktrees(page) = &self.content {
            return div().flex_1().min_w_0().h_full().child(page.clone()).into_any_element();
        }
        let room = f32::from(window.viewport_size().width - project_sidebar::width(cx)) - 2. * PAGE_SIDE;
        let room = room.min(WIDTH);
        let content = div().w_full().flex().flex_col().gap(px(GAP)).pb(px(PAGE_BOTTOM));
        let page = |content: gpui::Div| content.max_w(px(WIDTH)).pt(px(TOP));
        let content = match &self.content {
            Content::Clone { cloning, .. } => {
                content.max_w(px(CLONE_WIDTH)).pt(px(CLONE_TOP)).child(Self::render_clone(&cloning.clone(), cx))
            }
            Content::Group(id) => page(content).child(self.render_group_head(*id, cx)).child(self.render_group(room, window, cx)),
            Content::Home(machine @ Machine::Server(_)) => {
                let head = self.render_server_head(machine, cx);
                page(content).child(head).child(self.render_server(machine, room, window, cx))
            }
            Content::Home(_) | Content::Worktrees(_) => {
                let table = self.render_table(room, window, cx);
                let scratches = self.render_scratches(room, cx);
                page(content).child(Self::render_top(window, cx)).child(self.render_usage(cx)).children(table).children(scratches)
            }
        };
        let page = div()
            .id("no-project-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(PAGE_SIDE))
            .flex()
            .flex_col()
            .items_center()
            .child(content);
        scrollbar::vertical_pane(page, &self.scroll, &self.scrollbar, cx).flex_1().min_w_0().into_any_element()
    }
}

impl Render for NoProject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = crate::workbench::header_height(cx);
        if std::mem::replace(&mut self.header_height, height * jolt_ui::ide_scale::factor()) != height * jolt_ui::ide_scale::factor() {
            crate::place_window_buttons(window, height);
        }
        let full_screen = window.is_fullscreen();
        if self.full_screen.replace(full_screen) != Some(full_screen) {
            // Rebuilding the menu bar from a render would change what is being rendered.
            cx.defer(move |cx| main_menu::set_window(main_menu::WindowState { full_screen, ..Default::default() }, cx));
        }
        self.popup_of = self.popup_of.filter(|_| self.popup.as_ref().is_some_and(PopupWindow::is_open));
        let blocker = jolt_ui::dialog::input_blocker(window, cx);
        let least = size(px(crate::MIN_FRAME_SIZE.0), px(crate::MIN_FRAME_SIZE.1)).map(|side| side / jolt_ui::ide_scale::factor());
        let resize = jolt_ui::window_header::resize_handler(least, window, cx);
        let this = cx.weak_entity();
        let on_widget: WidgetClick = Rc::new(move |widget, bounds, window, cx| {
            this.update(cx, |this, cx| this.widget_clicked(widget, bounds, window, cx)).ok();
        });
        // A clone, or a project whose worktrees show, is in the toolbar like any project, and so is a group.
        let title = self.title(cx);
        let color = |root: &MachinePath| (ToolbarSubject::Project, Some(project_widget::color_of(root) - 1));
        let project = match &self.content {
            Content::Home(Machine::Local) => None,
            Content::Home(_) => Some((ToolbarSubject::Server, None)),
            Content::Group(_) => Some((ToolbarSubject::Group, None)),
            Content::Clone { cloning, .. } => Some(color(cloning.read(cx).folder())),
            Content::Worktrees(page) => Some(color(page.read(cx).root())),
        };
        let project = project.map(|(subject, stored_color)| MainToolbarModel {
            project_name: title.clone(),
            branch: None,
            server: None,
            branch_place: Default::default(),
            stored_color,
            file: None,
            gradient: false,
            subject,
            popup: self.popup_of,
        });
        let title = title.as_ref();
        let rows = top_rows(window, cx);
        let menu = rows.first().and_then(|&row| MenuPlace::new(row, None, window, cx));
        let opacity = islands::frame_opacity(cx.theme(), jolt_ui::popup_window::is_active(window, cx));
        let mut part = ToolbarPart::None;
        let mut shown_rows = Vec::new();
        for (index, &row) in rows.iter().enumerate() {
            let menu = menu.as_ref().filter(|_| index == 0);
            shown_rows.push(match row {
                TopRow::Toolbar { .. } => {
                    part = main_toolbar::sidebar_part(row, menu, cx);
                    let focus = &self.toolbar_focus;
                    let project = project.as_ref();
                    main_toolbar::render_without_project(project, self.popup_of, row, menu, on_widget.clone(), focus, window, cx)
                        .into_any_element()
                }
                TopRow::Title => main_toolbar::render_compact(title, menu, on_widget.clone(), window, cx).into_any_element(),
                TopRow::Menu { .. } | TopRow::MenuBar => main_toolbar::render_menu_row(row, menu, title, window, cx).into_any_element(),
            });
        }
        let header = menu.as_ref().map(|menu| main_toolbar::menu_header(menu, None, None, opacity, window, cx));
        self.menu_bar.update(cx, |menu, _| menu.set_header(header));
        menu::update_floating_menu_bar(&mut self.floating_menu_bar, window, cx);
        let background = window_theme::background(cx.theme());
        let frame = SidebarFrame {
            corners: IslandCorners { window: background, gradient: None },
            opacity,
            has_header: part != ToolbarPart::None,
            on_widget,
        };
        self.sidebar.update(cx, |sidebar, _| sidebar.set_frame(frame));
        let middle = self.render_middle(window, cx);
        let theme = cx.theme();
        div()
            .id("no-project")
            .key_context("NoProject")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .text_color(window_theme::foreground(theme))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| this.perform(&action.id, window, cx)))
            .on_modifiers_changed(cx.listener(|this, _, window, cx| {
                jolt_ui::mnemonic::keys_changed(window, cx);
                menu::keys_changed(&this.menu_bar, this.floating_menu_bar.as_ref(), window, cx);
            }))
            .capture_any_mouse_down(|_, _, _| jolt_ui::menu_bar::other_pressed())
            .capture_key_down(|_, _, _| jolt_ui::menu_bar::other_pressed())
            .on_key_down(cx.listener(Self::key_down))
            .on_drop(|files: &ExternalPaths, _, cx| projects_window::open_dropped(files, cx))
            .children(shown_rows.into_iter().map(|row| {
                let show_menu = |this: &mut Self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    let chosen =
                        |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| project_sidebar::state_chosen(&id, cx);
                    let entries = project_sidebar::state_menu(cx);
                    ContextMenu::show(this, |this| &mut this.context_menu, entries, event.position, chosen, window, cx);
                };
                div().flex_none().opacity(opacity).on_mouse_down(MouseButton::Right, cx.listener(show_menu)).child(row)
            }))
            .child(project_sidebar::beside_list(self.sidebar.clone(), middle, cx))
            .children(self.context_menu.render(window))
            .child(self.menu_bar.clone())
            .children(self.floating_menu_bar.clone().map(|bar| div().absolute().top_0().left_0().w_full().child(bar)))
            .children(blocker)
            .map(|frame| jolt_ui::window_header::bordered(frame, window, cx))
            .children(resize)
    }
}
