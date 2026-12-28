//! What a window shows while no project is open in it: ways to open one, and those used last. A Jolt that never had one lists the
//! repositories on this computer instead. Jolt's own: IntelliJ has a window of another kind for it, the welcome screen.

use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, Entity, ExternalPaths, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, img,
    px, size,
};
use jolt_ui::button::{self, Button};
use jolt_ui::current_theme::{islands, tree, window as window_theme};
use jolt_ui::floating_menu_bar::FloatingMenuBar;
use jolt_ui::fonts::small_font_size;
use jolt_ui::icons::nodes;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::list_popup::PopupWindow;
use jolt_ui::menu_bar::MenuBar;
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::{ActiveTheme, icon};

use crate::bar_focus::{BarFocus, PassesTo};
use crate::island::IslandCorners;
use crate::main_toolbar::{self, MenuPlace, ToolbarWidget, WidgetClick};
use crate::project_sidebar::{self, ProjectSidebar, SidebarFrame, ToolbarPart};
use crate::repositories::{self, Found};
use crate::workbench::{TopRow, menu, top_rows};
use crate::{main_menu, project_widget};

/// How wide what is in the middle is, and how far below the toolbar it starts.
const WIDTH: f32 = 560.;
const TOP: f32 = 84.;
/// The room between its parts, and at the sides of each.
const GAP: f32 = 24.;
const PADDING: f32 = 8.;
const BUTTON_GAP: f32 = 8.;
const LOGO_HEIGHT: f32 = 40.;
const ROW_HEIGHT: f32 = 28.;
const ROW_ICON: f32 = 18.;
/// How many of the projects used last to list.
const LAST_USED: usize = 8;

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
    rows: Rows,
    /// Whether there are projects that the rows leave out.
    has_more: bool,
    /// The row that the arrow keys are at.
    selected: Option<usize>,
    /// What the main menu knows of the window.
    full_screen: Option<bool>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

/// What can be opened with a click.
enum Rows {
    LastUsed(Vec<Row>),
    /// The repositories, once they are found.
    Repositories(Option<Vec<Row>>, #[allow(dead_code, reason = "it ends with the view")] Task<()>),
}

struct Row {
    path: PathBuf,
    name: SharedString,
    folder: SharedString,
    branch: Option<SharedString>,
    when: SharedString,
    /// Its project's color, if it was one.
    color: Option<usize>,
}

impl Row {
    fn new(path: PathBuf, branch: Option<String>, time: i64, color: Option<usize>) -> Self {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let folder = path.parent().map(project_widget::path_to_display).unwrap_or_default();
        Self {
            name: name.into(),
            folder: folder.into(),
            branch: branch.map(Into::into),
            when: jolt_ui::date_format::pretty_day(time, &chrono::Local::now()).into(),
            color,
            path,
        }
    }
}

impl NoProject {
    pub fn new(sidebar: Entity<ProjectSidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title(jolt_settings::product_name());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        main_menu::no_project(cx);
        // One may be forgotten, or its folder gone.
        cx.observe_global::<crate::OpenProjects>(|this, cx| {
            if matches!(this.rows, Rows::LastUsed(_)) {
                this.read_rows(cx);
            }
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
            has_more: false,
            rows: Rows::LastUsed(Vec::new()),
            selected: None,
            full_screen: None,
            scrollbar: scrollbar::for_handle(&scroll, cx),
            scroll,
        };
        this.read_rows(cx);
        this
    }

    /// Reads the projects used last, or has the repositories looked for if there never was a project.
    fn read_rows(&mut self, cx: &mut Context<Self>) {
        let recent = jolt_settings::recent_projects::recent_projects();
        self.has_more = recent.len() > LAST_USED;
        self.selected = None;
        self.rows = if recent.is_empty() {
            Rows::Repositories(None, Self::look_for_repositories(cx))
        } else {
            let row = |project: jolt_settings::recent_projects::RecentProject| {
                let branch = jolt_git::Repository::locate(&project.path).and_then(|repository| repository.current_branch());
                let color = project_widget::color_of(&project.path);
                Row::new(project.path, branch, (project.activation_timestamp / 1000) as i64, Some(color))
            };
            Rows::LastUsed(recent.into_iter().take(LAST_USED).map(row).collect())
        };
        cx.notify();
    }

    fn look_for_repositories(cx: &mut Context<Self>) -> Task<()> {
        let search = cx.background_spawn(async { std::env::home_dir().map(|home| repositories::find(&home)).unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let found = search.await;
            let rows = found.into_iter().map(|found: Found| Row::new(found.path, found.branch, found.changed, None)).collect();
            this.update(cx, |this, cx| {
                if let Rows::Repositories(shown, _) = &mut this.rows {
                    *shown = Some(rows);
                    cx.notify();
                }
            })
            .ok();
        })
    }

    /// The window shows a project from now on.
    pub fn left(&mut self, cx: &mut Context<Self>) {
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
                let chosen = |_: SharedString, cx: &mut gpui::App| jolt_settings::open(None, cx);
                let origin = project_sidebar::popup_origin(bounds, window, cx);
                PopupWindow::open(None, jolt_ui::list_popup::from_menu(entries), Default::default(), origin, window, chosen, cx)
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

    fn rows(&self) -> &[Row] {
        match &self.rows {
            Rows::LastUsed(rows) => rows,
            Rows::Repositories(rows, _) => rows.as_deref().unwrap_or_default(),
        }
    }

    fn open_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) {
        if let Some(row) = self.rows().get(index) {
            // It may be gone by now.
            crate::reopen_project(row.path.clone(), window.window_handle(), cx);
        }
    }

    /// Enter opens the row that Up and Down went to, or else does what the default button does.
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
        if key.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        let last = self.rows().len().checked_sub(1);
        match key.key.as_str() {
            "down" => self.selected = last.map(|last| self.selected.map_or(0, |at| (at + 1).min(last))),
            "up" => self.selected = last.map(|last| self.selected.map_or(last, |at| at.saturating_sub(1))),
            "enter" => match self.selected {
                Some(index) => self.open_row(index, window, cx),
                None => crate::open_project_with_chooser(cx),
            },
            _ => return,
        }
        if let Some(index) = self.selected {
            self.show_row(index);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Scrolls to the row, if it is out of view.
    fn show_row(&self, index: usize) {
        let view = self.scroll.bounds();
        // The list is the last thing on the page.
        let after = self.rows().len() - index;
        let bottom = self.scroll.max_offset().y + view.size.height - px(GAP) - px(ROW_HEIGHT) * (after - 1) as f32;
        let (top, at) = (bottom - px(ROW_HEIGHT), -self.scroll.offset().y);
        let to = at.min(top).max(bottom - view.size.height).max(px(0.));
        if to != at {
            self.scroll.set_offset(gpui::point(self.scroll.offset().x, -to));
        }
    }

    fn show_row_menu(&mut self, index: usize, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows().get(index) else { return };
        let path = row.path.clone();
        let mut entries = vec![
            MenuEntry::Item(MenuItem::new("open", "Open")),
            MenuEntry::Item(MenuItem::new(
                "copy",
                ActionTexts::text("WelcomeScreen.CopyProjectPath", None, cx).unwrap_or("Copy Path".into()),
            )),
        ];
        if matches!(self.rows, Rows::LastUsed(_)) {
            entries.extend([MenuEntry::Separator, MenuEntry::Item(MenuItem::new("remove", "Remove from Recent Projects"))]);
        }
        self.selected = Some(index);
        let chosen = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match id.as_ref() {
            "open" => crate::reopen_project(path.clone(), window.window_handle(), cx),
            "copy" => jolt_ui::clipboard::write(path.display().to_string(), cx),
            _ => crate::forget_project(&path, cx),
        };
        ContextMenu::show(self, |this| &mut this.context_menu, entries, event.position, chosen, window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    /// What it shows, for the debug port.
    pub fn describe(&self) -> Vec<String> {
        let kind = match &self.rows {
            Rows::LastUsed(_) => "last used",
            Rows::Repositories(None, _) => "looking for repositories",
            Rows::Repositories(Some(_), _) => "repositories",
        };
        let row = |(index, row): (usize, &Row)| {
            let mark = if self.selected == Some(index) { "*" } else { " " };
            format!("{mark} {}\t{}\t{}\t{}", row.name, row.folder, row.branch.clone().unwrap_or_default(), row.when)
        };
        std::iter::once(kind.to_owned()).chain(self.rows().iter().enumerate().map(row)).collect()
    }

    fn render_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (rows, title) = match &self.rows {
            Rows::LastUsed(rows) => (rows, "Last used".to_owned()),
            Rows::Repositories(rows, _) => (rows.as_ref()?, format!("Repositories on {}", project_sidebar::this_computer())),
        };
        if rows.is_empty() {
            return None;
        }
        let shown: Vec<_> = rows.iter().enumerate().map(|(index, row)| self.render_row(index, row, window, cx)).collect();
        let theme = cx.theme();
        let title = div()
            .h(px(GAP))
            .px(px(PADDING))
            .text_size(small_font_size(theme.ui_font_size))
            .text_color(window_theme::info_foreground(theme))
            .child(title);
        let all = self.has_more.then(|| {
            let link = LinkLabel::new("all-projects-link", self.sidebar.read(cx).all_text()).action();
            let this = cx.weak_entity();
            let link = jolt_ui::with_bounds(div().flex().child(link), move |bounds, window, cx| {
                let popup = |this: &mut Self, cx: &mut Context<Self>| {
                    let origin = window.bounds().origin + bounds.bottom_left();
                    this.popup = Some(project_widget::open_projects(origin, false, window, cx));
                };
                this.update(cx, popup).ok();
            });
            div().h(px(ROW_HEIGHT)).px(px(PADDING - jolt_ui::link_label::ACTION_FOCUS_INSET)).flex().items_center().child(link)
        });
        Some(div().flex().flex_col().child(title).children(shown).children(all).into_any_element())
    }

    fn render_row(&self, index: usize, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        const BRANCH_WIDTH: f32 = 120.;
        const WHEN_WIDTH: f32 = 76.;
        let shown = match row.color {
            Some(color) => main_toolbar::project_avatar(&row.name, color, ROW_ICON as i32, window, cx).into_any_element(),
            None => icon(nodes::FOLDER).size(px(16.)).into_any_element(),
        };
        let theme = cx.theme();
        let (is_selected, is_focused) = (self.selected == Some(index), self.focus.is_focused(window));
        let selection = is_selected.then(|| tree::selection_background(theme, is_focused));
        let muted = match is_selected && is_focused {
            true => tree::selection_foreground(theme, true),
            false => window_theme::info_foreground(theme),
        };
        let hover = selection.unwrap_or(tree::hover_background(theme));
        let branch = div().flex_none().w(px(BRANCH_WIDTH)).flex().items_center().gap(px(6.)).text_color(muted);
        let branch = branch.when_some(row.branch.clone(), |shown, name| {
            shown.child(icon(project_sidebar::BRANCH).size(px(16.))).child(div().min_w_0().truncate().child(name))
        });
        let when = div().flex_none().w(px(WHEN_WIDTH)).flex().justify_end().whitespace_nowrap().text_color(muted).child(row.when.clone());
        // In a narrow window the names have the room.
        let room = f32::from(window.viewport_size().width - project_sidebar::width(cx));
        let text = format!("{} {}", row.name, row.folder);
        let folder = (row.name.len()..text.len(), gpui::HighlightStyle { color: Some(muted), ..Default::default() });
        div()
            .id(("open", index))
            .h(px(ROW_HEIGHT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(tree::selection_radius(theme))
            .when_some(selection, |row, color| row.bg(color))
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _, window, cx| this.open_row(index, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| this.show_row_menu(index, event, window, cx)),
            )
            .child(div().flex_none().w(px(ROW_ICON)).flex().justify_center().child(shown))
            .child(div().flex_1().min_w_0().truncate().child(gpui::StyledText::new(text).with_highlights([folder])))
            .when(room >= WIDTH, |shown| shown.child(branch))
            .when(room >= WIDTH - BRANCH_WIDTH, |shown| shown.child(when))
            .into_any_element()
    }

    fn render_middle(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // Only a Jolt that has no projects at all shows its logo.
        let logo = matches!(self.rows, Rows::Repositories(..)).then(|| {
            let (name, svg): (_, &'static [u8]) = match cx.theme().is_dark() {
                true => ("jolt-on-black", include_bytes!("../images/jolt-on-black.svg")),
                false => ("jolt-on-white", include_bytes!("../images/jolt-on-white.svg")),
            };
            /// The drawing's own size.
            const DRAWN: (f32, f32) = (256.2, 99.6);
            let area = size(px(LOGO_HEIGHT * DRAWN.0 / DRAWN.1), px(LOGO_HEIGHT));
            let image = jolt_ui::drawing_in(name, svg, area, window, cx)?;
            Some(div().px(px(PADDING)).pb(px(PADDING)).child(img(image).w(area.width).h(area.height)))
        });
        // The room that a button has around it for its focus is part of the padding and of the gap.
        let buttons = div()
            .px(px(PADDING - button::INSETS))
            .flex()
            .flex_wrap()
            .gap(px(BUTTON_GAP - 2. * button::INSETS))
            .child(
                Button::new("open-folder", "Open Folder\u{2026}")
                    .default_button(true)
                    .on_click(|_, _, cx| crate::open_project_with_chooser(cx)),
            )
            .child(Button::new("clone", "Clone Repository\u{2026}").enabled(false).unported());
        let rows = self.render_rows(window, cx);
        let content = div()
            .w(px(WIDTH))
            .max_w_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .pt(px(TOP))
            .pb(px(GAP))
            .children(logo.flatten())
            .child(buttons)
            .children(rows);
        let page = div()
            .id("no-project-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .child(content);
        scrollbar::vertical_pane(page, &self.scroll, &self.scrollbar, cx).flex_1().min_w_0()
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
        let title = jolt_settings::product_name();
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
                    main_toolbar::render_without_project(self.popup_of, row, menu, on_widget.clone(), focus, window, cx).into_any_element()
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
            .on_drop(|files: &ExternalPaths, _, cx| {
                let paths = files.paths().iter().cloned().map(Into::into).collect();
                cx.defer(move |cx| {
                    if let Err(error) = crate::open_external(paths, crate::Origin::FileManager, true, cx) {
                        crate::show_error(error, cx);
                    }
                });
            })
            .children(shown_rows.into_iter().map(|row| {
                let show_menu = |this: &mut Self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    let chosen =
                        |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| project_sidebar::state_chosen(&id, cx);
                    let entries = project_sidebar::state_menu(cx);
                    ContextMenu::show(this, |this| &mut this.context_menu, entries, event.position, chosen, window, cx);
                };
                div().flex_none().opacity(opacity).on_mouse_down(MouseButton::Right, cx.listener(show_menu)).child(row)
            }))
            .child(div().flex().flex_1().min_h_0().child(self.sidebar.clone()).child(middle))
            .children(self.context_menu.render(window))
            .child(self.menu_bar.clone())
            .children(self.floating_menu_bar.clone().map(|bar| div().absolute().top_0().left_0().w_full().child(bar)))
            .children(blocker)
            .map(|frame| jolt_ui::window_header::bordered(frame, window, cx))
            .children(resize)
    }
}
