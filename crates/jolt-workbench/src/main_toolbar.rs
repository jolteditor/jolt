// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/RecentProjectIconHelper.kt (the project's icon)
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsGradientPainter.kt
// - platform/platform-impl/src/com/intellij/ide/ProjectWindowCustomizerService.kt (gradient colors)
// - platform/platform-impl/src/com/intellij/ide/ProjectColorInfoManager.kt (the stored color)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainToolbar.kt (button borders)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/FilenameToolbarWidgetAction.kt
// - platform/platform-api/src/com/intellij/ui/components/panels/HorizontalLayout.kt (the middle group)
// - platform/execution-impl/src/com/intellij/execution/ui/RedesignedRunWidget.kt (run widget layout)
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/CompressingLayoutStrategy.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainMenuWithButton.kt (recalculateWidth)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/ToolbarFrameHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/titleLabel/SimpleCustomDecorationPath.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuBarBorder.java

//! The main toolbar across the top of the frame: on macOS it shares the window title bar with
//! the traffic lights. Left: project and branch widgets; right: run widget, search, settings. The user can change which are there.

pub mod contents;

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use gpui::{
    AnyElement, App, Div, Edges, Entity, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px,
};
use jolt_protocol::{FileOnDisk, ReadFile};
use jolt_settings::{AppearanceOptions, MainMenuMode};
use jolt_ui::avatar_icon::AvatarIcon;
use jolt_ui::current_theme::{main_toolbar, popup, run_widget, window as window_theme};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::{general, run};
use jolt_ui::menu_bar::{self, BarMenu};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_ui::toolbar_combo::{ToolbarCombo, least_text_width};
use jolt_ui::{ActionButton, ActiveTheme, Theme, icon, window_header};
use jolt_util::machine_path::MachinePathBuf;

use self::contents::{ToolbarAction, ToolbarContents, ToolbarItem};
use crate::bar_focus::{BarFocus, Press, Stop};
use crate::branch_widget::BranchWidget;
use crate::main_menu::MenuNames;
use crate::project_sidebar::{self, SidebarState, ToolbarPart};
use crate::workbench::TopRow;

/// `CompactHeaderView`: the window's title (`SimpleCustomDecorationPath`) in a narrow header, in place of the toolbar.
pub fn render_compact(
    title: &str,
    menu: Option<&MenuPlace>,
    on_click: WidgetClick,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let active = jolt_ui::popup_window::is_active(window, cx);
    let height = main_toolbar::COMPACT_HEADER_HEIGHT;
    let background = main_toolbar::background(theme, active);
    let button = menu.and_then(|menu| menu_button(menu, false, &on_click, None, window, cx)).map(|(button, _)| button);
    // A header of the app's own has the title between the menu's button and the window's, or after the menus' names.
    let mut room = window_header::frame_room(window, cx).unwrap_or_default();
    room.left += px(menu.map_or(0., |menu| menu.width()));
    let left = f32::from(room.left) as i32;
    let label = if menu.is_some_and(|menu| menu.names.is_some()) {
        title_label(title, height, TITLE_INSET, |_| left, window, cx)
    } else {
        let width = f32::from(window.viewport_size().width - room.left - room.right - room.border * 2.) as i32;
        // `GridBagLayout` has the label's cell in the middle, at whole pixels, also one wider than the window.
        title_label(title, height, TITLE_INSET, |label| (width - label) / 2 + left, window, cx)
    };
    let controls = window_header::frame_controls(height, background, window, cx);
    window_header::moves_window(div().id("window-title"), window, cx)
        .relative()
        .h(height)
        .flex_none()
        .overflow_hidden()
        .bg(background)
        .child(window_header::drag_area().absolute().top_0().bottom_0().left(room.left).right(room.right))
        .children(label)
        .children(button)
        .children(controls)
}

/// The border above the title where it is in the toolbar's place (`SimpleCustomDecorationPathComponent.updateBorders`).
const TITLE_INSET: i32 = 2;

/// The window's title in the middle of a header's height below `inset`, `left` pixels into the header where that has the title's
/// width (`SimpleCustomDecorationPath`). Beside the menus' names it is grey.
fn title_label(title: &str, height: Pixels, inset: i32, left: impl Fn(i32) -> i32, window: &Window, cx: &App) -> Option<AnyElement> {
    let label = jolt_ui::gui_form::label_size(title, window, cx);
    let top = (f32::from(height) as i32 - inset - label.height) / 2 + inset;
    let bounds = jolt_ui::gui_form::Rectangle { x: left(label.width), y: top, width: label.width, height: label.height };
    let theme = cx.theme();
    let grey = window_header::has_main_menu(cx) && menu_mode(cx) != MainMenuMode::UnderButton;
    let color = if grey { popup::inactive_header_foreground(theme) } else { main_toolbar::dropdown::title_foreground(theme) };
    jolt_ui::gui_form::colored_label(title.to_owned(), Some(bounds), color, cx)
}

/// The window's header with nothing but the main menu's names (`ShowMode.MENU`), and `title` where there is no toolbar under it;
/// or the menu's own row under the title bar of the system (`IdeJMenuBar`). The names themselves are the menu bar's.
pub fn render_menu_row(row: TopRow, menu: Option<&MenuPlace>, title: &str, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    /// The gap of `ToolbarFrameHeader.createMenuBarContainer`.
    const BEFORE_TITLE: i32 = 44;
    let height = row.height(cx);
    let theme = cx.theme();
    let line = div().absolute().left_0().right_0().bottom_0().h(px(MENU_LINE)).bg(theme.color_or("MenuBar.borderColor", 0x515151));
    if row == TopRow::MenuBar {
        let background = theme.color_chain(&["MainMenu.background", "Menu.background"], 0x2B2D30);
        return div().id("menu-bar").relative().h(height).flex_none().bg(background).child(line);
    }
    let with_title = row == TopRow::Menu { title: true };
    let is_islands = theme.is_islands();
    let background = main_toolbar::background(theme, jolt_ui::popup_window::is_active(window, cx));
    let left = menu.map_or(0., |menu| f32::from(menu.bounds.left()) + menu.width()) as i32;
    let border = f32::from(window_header::border_width(window, cx)) as i32;
    let label = with_title.then(|| title_label(title, height, 0, |_| left - border + BEFORE_TITLE, window, cx)).flatten();
    let controls = window_header::frame_controls(height, background, window, cx);
    window_header::moves_window(div().id("menu-header"), window, cx)
        .relative()
        .h(height)
        .flex_none()
        .overflow_hidden()
        // With Islands the frame gradient shows through it, but for the narrow one.
        .when(!is_islands || with_title, |header| header.bg(background))
        .child(window_header::drag_area().absolute().inset_0())
        .children(label)
        .children(controls)
        // `ToolbarFrameHeader.isMainMenuBottomBorder`.
        .when(!is_islands, |header| header.child(line))
}

/// The line under the menu's names (`DarculaMenuBarBorder`, `CustomFrameTopBorder`).
pub const MENU_LINE: f32 = 1.;

/// `MainToolbar`'s left border where it isn't in the window's header (`ToolbarCreator`'s `createToolbar`).
const LEFT_BORDER: f32 = 5.;

/// `UISettings.mainMenuDisplayMode`.
pub(crate) fn menu_mode(cx: &App) -> MainMenuMode {
    cx.try_global::<AppearanceOptions>().map_or_else(MainMenuMode::default, |options| options.main_menu)
}

/// Where the main menu is in the topmost of the frame's rows.
pub struct MenuPlace {
    row: TopRow,
    /// What it unfolds over, the names and the button at its left (`ExpandableMenu`'s `headerContent`): the header between the
    /// window's icon and its buttons, or the whole main toolbar (`MenuButtonInToolbarMainToolbarFlavor`).
    bounds: gpui::Bounds<Pixels>,
    /// The menus' names, and how many of them show there; none where they are all under the button.
    names: Option<(std::rc::Rc<Vec<BarMenu>>, usize)>,
    names_width: f32,
    button_width: f32,
}

impl MenuPlace {
    /// The menu's place in `row`; none where the menu isn't, as the system has a menu bar. `model` is the toolbar's, if the
    /// window has a project.
    pub fn new(row: TopRow, model: Option<&MainToolbarModel>, window: &Window, cx: &App) -> Option<Self> {
        let mode = menu_mode(cx);
        let (viewport, height) = (window.viewport_size().width, row.height(cx));
        let place = |left: f32, height: Pixels| gpui::Bounds::new(gpui::point(px(left), px(0.)), gpui::size(viewport - px(left), height));
        let line = px(if cx.theme().is_islands() { 0. } else { MENU_LINE });
        let bounds = match row {
            TopRow::MenuBar => place(0., height - px(MENU_LINE)),
            TopRow::Menu { title } => window_header::frame_content(height - if title { px(0.) } else { line }, window, cx)?,
            _ if mode == MainMenuMode::Separate => return None,
            TopRow::Toolbar { in_header: false } if window_header::is_menu_in_toolbar(window, cx) => place(LEFT_BORDER, height),
            TopRow::Toolbar { in_header: false } => return None,
            TopRow::Toolbar { .. } | TopRow::Title => window_header::frame_content(height, window, cx)?,
        };
        let button: f32 = main_toolbar::button_size(cx.theme()).into();
        let in_button = Self { row, bounds, names: None, names_width: 0., button_width: button };
        let merged = matches!(row, TopRow::Toolbar { .. } | TopRow::Title);
        if merged && mode == MainMenuMode::UnderButton {
            return Some(in_button);
        }
        let menus = MenuNames::current(cx);
        let widths: Vec<f32> = menus.iter().map(|menu| menu_bar::item_width(&menu.text, merged, window, cx)).collect();
        let count = match row {
            TopRow::Menu { .. } | TopRow::MenuBar => widths.len(),
            _ => {
                /// `MainMenuWithButton.toolbarInsetsConst`.
                const TOOLBAR_INSETS: f32 = 20.;
                // `MainToolbar.calculatePreferredWidth`; there is none beside the title.
                let toolbar = match row {
                    TopRow::Title => 0.,
                    _ => {
                        let toggle = if ToolbarPart::new(true, cx) == ToolbarPart::Toggle { toggle_width(cx.theme()) } else { 0. };
                        let widgets = model.map_or(0, |model| ToolbarWidths::new(model, window, cx).total());
                        (widgets + 4 * LAYOUT_GAP) as f32 + TOOLBAR_INSETS + toggle
                    }
                };
                let content = if row == (TopRow::Toolbar { in_header: false }) { viewport } else { bounds.size.width };
                fitting(&widths, button, f32::from(content) - toolbar)
            }
        };
        let button_width = if count < widths.len() { button } else { 0. };
        Some(Self { names_width: widths[..count].iter().sum(), names: Some((menus, count)), button_width, ..in_button })
    }

    fn width(&self) -> f32 {
        self.names_width + self.button_width
    }

    /// Whether the menus' names are in a row that has something else too.
    fn has_names(&self) -> bool {
        self.names.is_some()
    }
}

/// `MainMenuWithButton.recalculateWidth`: how many of the names have room, at least one. The button is there for the others.
fn fitting(widths: &[f32], button: f32, room: f32) -> usize {
    if widths.iter().sum::<f32>() <= room {
        return widths.len();
    }
    let mut left = room - button;
    let fits = |width: &&f32| {
        left -= **width;
        left >= 0.
    };
    widths.iter().take_while(fits).count().max(1).min(widths.len())
}

/// `MainMenuButton`: as high as the header, its look inset by an eighth of that. None where all names have room.
/// `focus` is its focus beside a toolbar.
fn menu_button(
    menu: &MenuPlace,
    gradient: bool,
    on_click: &WidgetClick,
    focus: Option<FocusHandle>,
    window: &Window,
    cx: &App,
) -> Option<(Div, Press)> {
    /// `JBUI.CurrentTheme.Toolbar.burgerMenuButtonIconSize`.
    const ICON_SIZE: f32 = 20.;
    if menu.button_width == 0. {
        return None;
    }
    let border = window_header::border_width(window, cx);
    let theme = cx.theme();
    let height = menu.bounds.size.height;
    let inset = (height / 8.).floor();
    let help = HelpTooltip::new(bundle("IdeBundle", "main.toolbar.menu.button", &[], cx))
        .shortcut(ActionShortcuts::text(crate::main_menu::SHOW_MENU, cx));
    // `MainMenuWithButton.getButtonIcon`.
    let icon = if menu.names.is_some() { general::CHEVRON_RIGHT } else { general::WINDOWS_MENU_20 };
    let button = ActionButton::new("main-menu", icon)
        .dark_icon(is_dark_on_light(theme))
        .help(help)
        .area(gpui::size(px(menu.button_width), height - inset * 2.))
        .icon_size(px(ICON_SIZE))
        .radius(main_toolbar::button_radius(theme))
        .hover_background(main_toolbar::icon_hover_background(theme, gradient))
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient))
        .focus_ring();
    let button = focus.iter().fold(button, ActionButton::focusable);
    let (button, press) = clickable(div().child(button), ToolbarWidget::MainMenu, on_click);
    Some((div().absolute().left(menu.bounds.left() - border + px(menu.names_width)).top(inset).child(button), press))
}

/// What the menu bar needs to be in its place, with the project's gradient unless the header is the narrow one
/// (`ExpandableMenu`). `color` is the project's, where it shows. The names are as opaque as the header, `opacity`.
pub fn menu_header(
    menu: &MenuPlace,
    color: Option<usize>,
    frame: Option<FrameGradient>,
    opacity: f32,
    window: &Window,
    cx: &App,
) -> jolt_ui::menu_bar::Header {
    let border = window_header::border_width(window, cx);
    let theme = cx.theme();
    let background = main_toolbar::background(theme, jolt_ui::popup_window::is_active(window, cx));
    let left = toolbar_left(menu.row, Some(menu), window, cx);
    let gradient = color.filter(|_| menu.row != TopRow::Title).map(|color| -> jolt_ui::menu_bar::Backdrop {
        std::rc::Rc::new(move |_, cx| {
            let theme = cx.theme();
            let gradient =
                if theme.is_islands() { frame.map(FrameGradient::render) } else { header_gradient(color, left, background, theme) };
            div().absolute().left(border).top(border).size_full().children(gradient).into_any_element()
        })
    });
    jolt_ui::menu_bar::Header {
        bounds: menu.bounds,
        background,
        gradient,
        colored: color.is_some(),
        merged: menu_mode(cx) == MainMenuMode::Merged && menu.row != TopRow::MenuBar,
        full_screen: window.is_fullscreen(),
        names: menu.names.clone().map(|(menus, count)| jolt_ui::menu_bar::Names { menus, count, opacity }),
    }
}

/// Width kept free for the macOS window buttons (`macWindowButtonsGap`), which stay 52 wide whatever the UI's scale, with a gap
/// of 13 at each side.
pub(crate) fn mac_window_buttons_gap() -> f32 {
    if cfg!(target_os = "macos") { 26. + 52. / jolt_ui::ide_scale::factor() } else { 0. }
}

/// The buttons of the list of projects that `row` has, whose menu is `menu`.
pub(crate) fn sidebar_part(row: TopRow, menu: Option<&MenuPlace>, cx: &App) -> ToolbarPart {
    if matches!(row, TopRow::Toolbar { .. }) { ToolbarPart::new(menu.is_some_and(MenuPlace::has_names), cx) } else { ToolbarPart::None }
}

/// How wide the button of the list of projects is with its border.
fn toggle_width(theme: &Theme) -> f32 {
    let insets = main_toolbar::icon_insets(theme);
    f32::from(main_toolbar::button_size(theme) + insets.left + insets.right)
}

/// Where the toolbar's widgets start in `row`: after the button of the list of projects, or where the open list ends.
pub fn toolbar_left(row: TopRow, menu: Option<&MenuPlace>, window: &Window, cx: &App) -> f32 {
    let left = frame_left(row, menu, window, cx);
    match sidebar_part(row, menu, cx) {
        ToolbarPart::None => left,
        ToolbarPart::Toggle => left + toggle_width(cx.theme()),
        ToolbarPart::Header(width) => width.max(left + toggle_width(cx.theme())),
    }
}

/// Where the room for widgets starts in `row`: after the window buttons, or the window's icon and the menu.
fn frame_left(row: TopRow, menu: Option<&MenuPlace>, window: &Window, cx: &App) -> f32 {
    let menu = menu.map_or(0., MenuPlace::width);
    if row == (TopRow::Toolbar { in_header: false }) {
        // The menu is the first of the widgets.
        return LEFT_BORDER + if menu > 0. { menu + LAYOUT_GAP as f32 } else { 0. };
    }
    window_header::frame_room(window, cx).map_or_else(mac_window_buttons_gap, |room| f32::from(room.left) + menu)
}

/// `MainToolbar`'s `layoutGap`: its `HorizontalLayout` gap, of which it keeps four out of the width
/// it shares among its toolbars.
const LAYOUT_GAP: i32 = 10;

/// What the widget of the project stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarSubject {
    Project,
    Scratch,
    /// A group of projects.
    Group,
    Server,
}

impl ToolbarSubject {
    /// Its icon. A project has one in its color.
    fn icon(self) -> Option<&'static str> {
        match self {
            Self::Project => None,
            Self::Scratch => Some(crate::scratches::PLACE_ICON),
            Self::Group => Some(jolt_ui::icons::nodes::FOLDER),
            Self::Server => Some(project_sidebar::SERVER),
        }
    }
}

pub struct MainToolbarModel {
    pub project_name: SharedString,
    pub branch: Option<BranchWidget>,
    /// The server that the project is on, while there is no connection to it.
    pub server: Option<ServerWidget>,
    /// Where its widget is, once it is painted.
    pub branch_place: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<Pixels>>>>,
    /// The color the project's workspace file stores (`ProjectColorInfo.associatedIndex`), 0 to 8.
    pub stored_color: Option<usize>,
    /// The selected file, while the toolbar shows it.
    pub file: Option<FileWidget>,
    /// `ProjectWindowCustomizerService.isActive`: the project's color is behind the toolbar.
    pub gradient: bool,
    pub subject: ToolbarSubject,
    /// The combo widget whose popup is open.
    pub popup: Option<ToolbarWidget>,
}

/// The name of a server, in the color of what is wrong with the connection to it.
#[derive(Clone, PartialEq)]
pub struct ServerWidget {
    pub name: SharedString,
    pub color: gpui::Hsla,
    pub tooltip: SharedString,
}

/// `FilenameToolbarWidgetAction`: the selected file in the toolbar's middle, shown without editor tabs or with full paths
/// in the window header.
pub struct FileWidget {
    pub icon: SharedString,
    /// The color of its status, where it has one.
    pub color: Option<gpui::Hsla>,
    pub text: SharedString,
    pub tooltip: SharedString,
}

/// `RecentProjectColorPalette.COLOR_COUNT`.
const COLOR_COUNT: usize = 9;

impl MainToolbarModel {
    /// The project's color, 1 to 9 (`RecentProject.Color<n>`): the one its workspace file stores.
    /// IntelliJ hands a project without one the next color and stores it; Jolt, which doesn't write
    /// the workspace file, lets the name pick it.
    pub fn color_index(&self) -> usize {
        if let Some(index) = self.stored_color {
            return index + 1;
        }
        let hash = self.project_name.bytes().fold(0u32, |hash, b| hash.wrapping_mul(31).wrapping_add(b as u32));
        (hash % COLOR_COUNT as u32) as usize + 1
    }
}

/// The color index the project's `.idea/workspace.xml` stores: the `ProjectColorInfo` component
/// holds JSON with an `associatedIndex` (`ProjectColorInfoManager`), -1 or out of range for none.
pub fn stored_color_index(root: &jolt_util::machine_path::MachinePath) -> Option<usize> {
    /// Of the projects that were asked for, none until the worker has answered.
    static COLORS: LazyLock<Mutex<HashMap<MachinePathBuf, Option<usize>>>> = LazyLock::new(Mutex::default);
    let colors = || COLORS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(color) = colors().get(root) {
        return *color;
    }
    let of = root.to_owned();
    let answered = move |file: FileOnDisk, cx: Option<&mut App>| {
        let color = crate::files::content(file).and_then(|workspace| color_index_in(&String::from_utf8_lossy(&workspace)));
        colors().insert(of, color);
        if let Some(cx) = cx.filter(|_| color.is_some()) {
            cx.refresh_windows();
        }
    };
    let path = crate::workers::folder(&root.join(".idea/workspace.xml"));
    colors().insert(root.to_owned(), None);
    let request = ReadFile { path, most: jolt_editor::document::CONTENT_LOAD_LIMIT };
    if !crate::workers::ask_from_anywhere(&root.machine(), request, answered) {
        colors().remove(root);
    }
    colors().get(root).copied().flatten()
}

fn color_index_in(workspace: &str) -> Option<usize> {
    let start = workspace.find("<component name=\"ProjectColorInfo\">")?;
    let component = &workspace[start..];
    let component = &component[..component.find("</component>")?];
    let json = component.replace("&quot;", "\"");
    let key = json.find("\"associatedIndex\"")?;
    let value = json[key + "\"associatedIndex\"".len()..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = value.chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
    digits.parse::<i64>().ok().filter(|index| (0..COLOR_COUNT as i64).contains(index)).map(|index| index as usize)
}

/// The main toolbar's widgets and buttons that open something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarWidget {
    /// `MainMenuButton`.
    MainMenu,
    /// `ProjectToolbarWidgetAction`.
    Project,
    /// The VCS widget (`GitToolbarWidgetAction`).
    Vcs,
    /// The server of a project ([`ServerWidget`]).
    Server,
    /// `FilenameToolbarWidgetAction`.
    File,
    /// `RedesignedRunConfigurationSelector`.
    RunConfiguration,
    /// The run widget's More Actions (`MoreRunToolbarActions`).
    RunMore,
    /// `SearchEverywhereAction`.
    SearchEverywhere,
    /// `SettingsEntryPointAction`.
    Settings,
    /// The selected file's widget, clicked to close the file.
    CloseFile,
    /// `IdeUpdateToolbarWidget`.
    Update,
    /// `ShowMoreToolWindowsAction`, on a stripe.
    MoreToolWindows,
    /// Opens and folds the list of projects.
    Sidebar,
    /// The list's + button.
    AddProject,
    /// Its search field.
    AllProjects,
    /// An action that the user added, by its place ([`contents::ToolbarAction::index`]).
    Action(usize),
}

impl ToolbarWidget {
    fn id(self) -> SharedString {
        let id = match self {
            Self::MainMenu => "main menu",
            Self::Project => "project",
            Self::Vcs => "vcs",
            Self::Server => "server",
            Self::File | Self::CloseFile => "file",
            Self::RunConfiguration => "run configuration",
            Self::RunMore => "run more",
            Self::SearchEverywhere => "search everywhere",
            Self::Settings => "settings",
            Self::Update => "update",
            Self::MoreToolWindows => "more tool windows",
            Self::Sidebar => "projects",
            Self::AddProject => "add project",
            Self::AllProjects => "all projects",
            Self::Action(index) => return format!("action {index}").into(),
        };
        id.into()
    }
}

/// What a click on a widget does, given the widget's bounds in the window (its popup shows under
/// it, `showUnderneathOf`).
pub type WidgetClick = std::rc::Rc<dyn Fn(ToolbarWidget, gpui::Bounds<Pixels>, &mut Window, &mut App)>;

/// `element` with its bounds kept as it paints, clicked through `on_click`, and what a key does there.
fn clickable(element: Div, widget: ToolbarWidget, on_click: &WidgetClick) -> (Div, Press) {
    let click = on_click.clone();
    jolt_ui::with_bounds_and_press(element, move |bounds, window, cx| click(widget, *bounds, window, cx))
}

/// The main toolbar in `row`, with the menu if it is there. `focus` is that of its widgets (`MainToolbarFocusSupport`).
pub fn render(
    model: &MainToolbarModel,
    row: TopRow,
    menu: Option<&MenuPlace>,
    on_click: WidgetClick,
    focus: &Entity<BarFocus>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let in_header = row == TopRow::Toolbar { in_header: true };
    let room = if in_header { window_header::frame_room(window, cx) } else { None }.unwrap_or_default();
    let left = toolbar_left(row, menu, window, cx);
    let border = window_header::border_width(window, cx);
    let placed = PlacedItems::new(model, window.viewport_size().width - room.right - border * 2. - px(left), window, cx);
    let handle = |widget: ToolbarWidget, cx: &App| focus.read(cx).handle(widget.id(), cx);
    let height = main_toolbar::height(cx.theme());
    // `LinuxFrameButton.updateUI`: the icons are for the active window's background.
    let background = main_toolbar::background(cx.theme(), true);
    let controls = in_header.then(|| window_header::frame_controls(height, background, window, cx)).flatten();
    let header = div().id("main-toolbar");
    let header = if in_header { window_header::moves_window(header, window, cx) } else { header };
    let menu_focus = handle(ToolbarWidget::MainMenu, cx);
    let (sidebar, sidebar_left) = (sidebar_part(row, menu, cx), frame_left(row, menu, window, cx));
    let menu = menu.and_then(|menu| menu_button(menu, model.gradient, &on_click, Some(menu_focus), window, cx));
    let on_dark = is_dark_on_light(cx.theme());
    let click = on_click.clone();
    let update =
        crate::app_update::popup::button(on_dark, move |bounds, window, cx| click(ToolbarWidget::Update, bounds, window, cx), window, cx);
    let app = cx;
    let cx: &App = app;
    let theme = cx.theme();
    // Out of the header it has the background of an active window's (`ToolbarCreator`).
    let active = !in_header || jolt_ui::popup_window::is_active(window, cx);
    let list = ListButtons::new(sidebar, sidebar_left, model.gradient, model.popup, &|widget| handle(widget, cx), &on_click, cx);
    // Run and Debug are disabled. The button for updates is none that takes the focus (`isToolbarFocusableType`).
    let stop = |widget: ToolbarWidget, press: Option<Press>| Stop {
        focus: handle(widget, cx),
        is_enabled: true,
        press,
        has_arrow: widget == ToolbarWidget::RunConfiguration,
    };
    let mut stops = Vec::new();
    let mut section = |index: usize| {
        placed.sections[index]
            .iter()
            .map(|(item, width)| {
                let (element, presses) = render_item(item, *width, model, &placed, &on_click, &|widget| handle(widget, cx), window, cx);
                stops.extend(presses.into_iter().map(|(widget, press)| stop(widget, press)));
                element
            })
            .collect::<Vec<_>>()
    };
    let (left_items, middle_items, right_items) = (section(0), section(1), section(2));
    let middle = placed.middle.map(|x| div().absolute().top_0().bottom_0().left(px(x as f32)).flex().items_center().children(middle_items));
    // `ToolbarFrameHeaderFocusTraversalPolicy`: the menu's button is between the last widget and the first.
    let (menu, open_menu) = menu.unzip();
    stops.extend(open_menu.map(|press| stop(ToolbarWidget::MainMenu, Some(press))));
    stops.extend(list.presses.into_iter().map(|(widget, press)| stop(widget, Some(press))));

    let toolbar = div()
        .relative()
        .h_full()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        // The left toolbar (`MainToolbarLeft`), its widgets side by side.
        .children(left_items)
        // `HorizontalLayout.layoutContainer`: with too little room, two gaps stay at both sides of the middle toolbar, and what
        // is right of it runs out of the window.
        .child(empty_middle(&placed).flex_1().min_w(px((placed.widths[1] + 4 * LAYOUT_GAP) as f32)))
        .children(middle)
        // The right toolbar (`MainToolbarRight`), flush with the window's edge.
        .children(right_items)
        .children(update);
    let content = header
        .relative()
        .h(height)
        .flex_none()
        .flex()
        // With Islands the frame gradient shows through the toolbar.
        .when(!theme.is_islands(), |d| {
            let background = main_toolbar::background(theme, active);
            d.bg(background).children(model.gradient.then(|| header_gradient(model.color_index(), left, background, theme)).flatten())
        })
        .text_color(main_toolbar::foreground(theme))
        .text_size(main_toolbar::font_size(theme))
        // The header leaves `macWindowButtonsGap` free, or the room for the window's own icon and buttons.
        .child(div().w(px(left)).flex_none())
        .child(toolbar)
        .children(list.place)
        .children(menu)
        .child(div().w(room.right).flex_none())
        .children(controls)
        .on_key_down({
            let focus = focus.clone();
            move |event, window, cx| focus.update(cx, |focus, cx| focus.key_down(event, window, cx))
        });
    focus.update(app, |focus, cx| focus.set_stops(stops, window, cx));
    let scope = focus.read(app).scope().clone();
    jolt_ui::focus_scope::focus_scope(&scope, content)
}

/// An item of the toolbar, `width` wide, and what a key does to its parts that take the focus.
#[allow(clippy::too_many_arguments, reason = "each is another part of the toolbar")]
fn render_item(
    item: &ToolbarItem,
    width: i32,
    model: &MainToolbarModel,
    placed: &PlacedItems,
    on_click: &WidgetClick,
    handle: &dyn Fn(ToolbarWidget) -> FocusHandle,
    window: &Window,
    cx: &App,
) -> (AnyElement, Vec<(ToolbarWidget, Option<Press>)>) {
    let theme = cx.theme();
    let widget = match item {
        ToolbarItem::Separator => {
            let color = main_toolbar::split_dropdown::separator_color(theme);
            let color = color.unwrap_or_else(|| jolt_ui::current_theme::action_button::separator(theme));
            return (
                jolt_ui::action_toolbar::separator(jolt_ui::current_theme::action_button::size(theme).into(), color).into_any_element(),
                Vec::new(),
            );
        }
        ToolbarItem::Action(action) => {
            let widget = ToolbarWidget::Action(action.index);
            let (button, press) = clickable(added_button(action, model, &handle(widget), cx), widget, on_click);
            let press = action.state(cx).enabled.then(|| (widget, Some(press)));
            return (button.into_any_element(), press.into_iter().collect());
        }
        ToolbarItem::Widget(widget) => *widget,
    };
    let element = match widget {
        ToolbarWidget::Project => project_combo(model, width, on_click, handle(widget), cx).into_any_element(),
        ToolbarWidget::Vcs => {
            let place = model.branch_place.clone();
            let record = gpui::canvas(move |bounds, _, _| place.set(Some(bounds)), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
            let branch = branch_widget(model, width, on_click, handle(widget), cx);
            div().relative().flex_none().children(branch.map(|branch| div().child(branch).child(record))).into_any_element()
        }
        ToolbarWidget::Server => div().flex_none().children(server_widget(model, width, on_click, handle(widget), cx)).into_any_element(),
        ToolbarWidget::File => div().flex_none().children(file_widget(model, width, on_click, handle(widget), cx)).into_any_element(),
        ToolbarWidget::RunConfiguration => return run_widget_parts(model, placed, on_click, handle, window, cx),
        ToolbarWidget::SearchEverywhere => {
            let search = main_toolbar_action("search-everywhere", general::SEARCH_20, model.gradient, theme, search_everywhere_tooltip(cx));
            let search = cell(main_toolbar::icon_insets(theme), search.focusable(&handle(widget)));
            let (search, press) = clickable(search, widget, on_click);
            return (search.into_any_element(), vec![(widget, Some(press))]);
        }
        _ => {
            let settings = settings_button(model.gradient, model.popup, &handle(ToolbarWidget::Settings), on_click, cx);
            let (settings, press) = settings.unzip();
            return (div().flex_none().children(settings).into_any_element(), vec![(ToolbarWidget::Settings, press)]);
        }
    };
    (element, vec![(widget, None)])
}

/// The button of an action that the user has added.
fn added_button(action: &ToolbarAction, model: &MainToolbarModel, focus: &FocusHandle, cx: &App) -> Div {
    let theme = cx.theme();
    let state = action.state(cx);
    let shortcut = jolt_ui::popup_menu::ActionShortcuts::text(&action.id, cx);
    let help = HelpTooltip::new(action.text.clone()).shortcut(shortcut);
    let large = action.icon.replace(".svg", "@20x20.svg");
    let icon = if jolt_icons::load(&large, false).is_some() { large.into() } else { action.icon.clone() };
    let is_open = model.popup == Some(ToolbarWidget::Action(action.index));
    let button = main_toolbar_action(("added", action.index), icon, model.gradient, theme, help)
        .selected(state.selected || is_open, main_toolbar::icon_pressed_background(theme, model.gradient), None)
        .disabled(!state.enabled)
        .dropdown(action.menu.is_some())
        .focusable(focus);
    let button = if action.is_unported(cx) { button.unported() } else { button };
    cell(main_toolbar::icon_insets(theme), button)
}

/// The run widget (`RunToolbarMainActionGroup`): its selector and buttons.
fn run_widget_parts(
    model: &MainToolbarModel,
    placed: &PlacedItems,
    on_click: &WidgetClick,
    handle: &dyn Fn(ToolbarWidget) -> FocusHandle,
    window: &Window,
    cx: &App,
) -> (AnyElement, Vec<(ToolbarWidget, Option<Press>)>) {
    let theme = cx.theme();
    let run_color = run_widget::run_icon_color(theme);
    let icon_color = run_widget::icon_color(theme);
    let (run_configuration, open_configurations) = clickable(
        run_configuration_selector(
            model.gradient,
            theme,
            placed.run_configuration.clone(),
            placed.run_configuration_width,
            &handle(ToolbarWidget::RunConfiguration),
            window,
            cx,
        ),
        ToolbarWidget::RunConfiguration,
        on_click,
    );
    let more_focus = handle(ToolbarWidget::RunMore);
    let (run_more, open_run_more) = clickable(
        // `MoreRunToolbarActions`.
        run_widget_button("run-more", general::MORE_VERTICAL, model.gradient, theme, |b| {
            let help = HelpTooltip::new(bundle("IdeBundle", "inline.actions.more.actions.text", &[], cx));
            b.stroke(icon_color).help(help).focusable(&more_focus)
        }),
        ToolbarWidget::RunMore,
        on_click,
    );
    let tooltip = placed.run_configuration_tooltip.clone();
    let parts = div()
        .flex()
        .flex_none()
        .pr(run_widget::TOOLBAR_RIGHT_INSET)
        .child(jolt_ui::help_tooltip::tipped("run-configuration-tooltip", tooltip, run_configuration))
        // Nothing is runnable yet, so Run and Debug show disabled, as they do for a file that
        // cannot run. The run widget draws its icons as strokes.
        .child(run_widget_button("run", run::RUN, model.gradient, theme, |b| {
            b.stroke(run_color).disabled(true).unported().help(not_runnable_tooltip("Run", cx))
        }))
        .child(run_widget_button("debug", run::DEBUG, model.gradient, theme, |b| {
            b.stroke(run_color).disabled(true).unported().help(not_runnable_tooltip("Debug", cx))
        }))
        .child(run_more)
        // `InactiveStopActionPlaceholder`: an empty button as large as Stop, so the widget does
        // not change width when something starts.
        .child(cell(
            run_widget::button_insets(theme),
            div().w(run_widget::button_size(theme).width).h(run_widget::button_size(theme).height),
        ));
    let presses = [(ToolbarWidget::RunConfiguration, open_configurations), (ToolbarWidget::RunMore, open_run_more)];
    (parts.into_any_element(), presses.map(|(widget, press)| (widget, Some(press))).into())
}

/// The buttons of the list of projects in the toolbar, and what a key does to press them.
struct ListButtons {
    place: Option<Div>,
    presses: Vec<(ToolbarWidget, Press)>,
}

impl ListButtons {
    /// Those of `part`, from `left` on. `popup` is the one whose popup is open.
    fn new(
        part: ToolbarPart,
        left: f32,
        gradient: bool,
        popup: Option<ToolbarWidget>,
        handle: &dyn Fn(ToolbarWidget) -> FocusHandle,
        on_click: &WidgetClick,
        cx: &App,
    ) -> Self {
        let theme = cx.theme();
        let header = match part {
            ToolbarPart::None => return Self { place: None, presses: Vec::new() },
            ToolbarPart::Toggle => None,
            ToolbarPart::Header(width) => Some(width),
        };
        let toggle = project_sidebar::bar_button("projects-toggle", general::LAYOUT, theme, gradient)
            .dark_icon(is_dark_on_light(theme))
            .focus_ring()
            .focusable(&handle(ToolbarWidget::Sidebar))
            .help(HelpTooltip::new(project_sidebar::toggle_text(cx)));
        let (toggle, press) = clickable(cell(main_toolbar::icon_insets(theme), toggle), ToolbarWidget::Sidebar, on_click);
        let mut presses = vec![(ToolbarWidget::Sidebar, press)];
        let toggle = project_sidebar::pointed_at(toggle, cx);
        let place = div().absolute().top_0().bottom_0().left(px(left)).flex().items_center().child(toggle);
        let Some(width) = header else { return Self { place: Some(place), presses } };
        // The others are at the list's right end.
        let mut button = |id: &'static str, path: &'static str, help: HelpTooltip, widget: ToolbarWidget| {
            let button = ActionButton::new(id, path)
                .dark_icon(is_dark_on_light(theme))
                .focus_ring()
                .focusable(&handle(widget))
                .hover_background(main_toolbar::icon_hover_background(theme, gradient))
                .pressed_background(main_toolbar::icon_pressed_background(theme, gradient))
                .selected(popup == Some(widget), main_toolbar::icon_pressed_background(theme, gradient), None)
                .help(help);
            let (button, press) = clickable(div().child(button), widget, on_click);
            presses.push((widget, press));
            button
        };
        let add = button("add-project", general::ADD, HelpTooltip::new(project_sidebar::ADD_TEXT), ToolbarWidget::AddProject);
        let settings = button("projects-settings", general::SETTINGS, settings_tooltip(cx), ToolbarWidget::Settings);
        let place = place
            .w(px(width - left - project_sidebar::PADDING))
            .child(window_header::drag_area().flex_1().h_full())
            .child(add)
            .child(settings);
        Self { place: Some(place), presses }
    }
}

fn settings_tooltip(cx: &App) -> HelpTooltip {
    HelpTooltip::new(bundle("ActionsBundle", "group.SettingsEntryPoint.text", &[], cx))
}

/// The button for the settings at the toolbar's right end, if it is there.
fn settings_button(
    gradient: bool,
    popup: Option<ToolbarWidget>,
    focus: &FocusHandle,
    on_click: &WidgetClick,
    cx: &App,
) -> Option<(Div, Press)> {
    let theme = cx.theme();
    let button = main_toolbar_action("settings", general::SETTINGS_20, gradient, theme, settings_tooltip(cx))
        // `SettingsEntryPointAction.createPopup`: selected while its popup shows (`PopupUtil.addToggledStateListener`).
        .selected(popup == Some(ToolbarWidget::Settings), main_toolbar::icon_pressed_background(theme, gradient), None)
        .focusable(focus);
    has_settings(cx).then(|| clickable(cell(main_toolbar::icon_insets(theme), button), ToolbarWidget::Settings, on_click))
}

/// The toolbar of a window without a project: the main menu, the buttons of the list of projects, and those that need none; and
/// the widget of `project`, one that isn't here yet, or else this computer's name.
#[allow(clippy::too_many_arguments, reason = "each is another part of the window")]
pub(crate) fn render_without_project(
    project: Option<&MainToolbarModel>,
    popup: Option<ToolbarWidget>,
    row: TopRow,
    menu: Option<&MenuPlace>,
    on_click: WidgetClick,
    focus: &Entity<BarFocus>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let in_header = row == TopRow::Toolbar { in_header: true };
    let room = if in_header { window_header::frame_room(window, cx) } else { None }.unwrap_or_default();
    let (left, list_left) = (toolbar_left(row, menu, window, cx), frame_left(row, menu, window, cx));
    let height = main_toolbar::height(cx.theme());
    let background = main_toolbar::background(cx.theme(), true);
    let controls = in_header.then(|| window_header::frame_controls(height, background, window, cx)).flatten();
    let header = div().id("main-toolbar");
    let header = if in_header { window_header::moves_window(header, window, cx) } else { header };
    let click = on_click.clone();
    let on_dark = is_dark_on_light(cx.theme());
    let update =
        crate::app_update::popup::button(on_dark, move |bounds, window, cx| click(ToolbarWidget::Update, bounds, window, cx), window, cx);
    let app = cx;
    let cx: &App = app;
    let theme = cx.theme();
    let handle = |widget: ToolbarWidget| focus.read(cx).handle(widget.id(), cx);
    let part = sidebar_part(row, menu, cx);
    let menu = menu.and_then(|menu| menu_button(menu, false, &on_click, Some(handle(ToolbarWidget::MainMenu)), window, cx));
    let list = ListButtons::new(part, list_left, false, popup, &handle, &on_click, cx);
    let search = main_toolbar_action("search-everywhere", general::SEARCH_20, false, theme, search_everywhere_tooltip(cx));
    let search = cell(main_toolbar::icon_insets(theme), search.disabled(true).unported());
    let (settings, open_settings) = settings_button(false, popup, &handle(ToolbarWidget::Settings), &on_click, cx).unzip();
    let (menu, open_menu) = menu.unzip();
    let project = project.and_then(|model| {
        let placed = PlacedItems::new(model, window.viewport_size().width - room.right - px(left), window, cx);
        let project = ToolbarItem::Widget(ToolbarWidget::Project);
        let (_, width) = placed.sections.iter().flatten().find(|(item, _)| *item == project)?;
        Some(project_combo(model, *width, &on_click, handle(ToolbarWidget::Project), cx))
    });
    let place = project.is_none().then(|| place_title(theme));
    let presses = open_settings.map(|press| (ToolbarWidget::Settings, press)).into_iter();
    let presses = presses.chain(open_menu.map(|press| (ToolbarWidget::MainMenu, press))).chain(list.presses);
    let first = project.is_some().then_some((ToolbarWidget::Project, None));
    let stops = first.into_iter().chain(presses.map(|(widget, press)| (widget, Some(press))));
    let stops = stops.map(|(widget, press)| Stop { focus: handle(widget), is_enabled: true, press, has_arrow: false }).collect();
    let active = !in_header || jolt_ui::popup_window::is_active(window, cx);
    let content = header
        .relative()
        .h(height)
        .flex_none()
        .flex()
        .items_center()
        .when(!theme.is_islands(), |header| header.bg(main_toolbar::background(theme, active)))
        .text_color(main_toolbar::foreground(theme))
        .text_size(main_toolbar::font_size(theme))
        .child(div().w(px(left)).flex_none())
        .children(project)
        .child(window_header::drag_area().flex_1().h_full().flex().items_center().children(place))
        .children(update)
        .child(search)
        .children(settings)
        .children(list.place)
        .children(menu)
        .child(div().w(room.right).flex_none())
        .children(controls)
        .on_key_down({
            let focus = focus.clone();
            move |event, window, cx| focus.update(cx, |focus, cx| focus.key_down(event, window, cx))
        });
    focus.update(app, |focus, cx| focus.set_stops(stops, window, cx));
    let scope = focus.read(app).scope().clone();
    jolt_ui::focus_scope::focus_scope(&scope, content)
}

/// Whether the toolbar has the button for the settings and the project's widget a chevron: while the list of projects isn't beside
/// it.
fn has_settings(cx: &App) -> bool {
    matches!(project_sidebar::state(cx), None | Some(SidebarState::Hidden))
}

/// `ProjectToolbarWidgetAction`, its text `width` wide.
fn project_combo(model: &MainToolbarModel, width: i32, on_click: &WidgetClick, focus: FocusHandle, cx: &App) -> ToolbarCombo {
    let theme = cx.theme();
    let size = main_toolbar::icon_size(theme);
    let widget = ToolbarCombo::button("project-widget", model.project_name.clone());
    let widget = match model.subject.icon() {
        Some(icon) => widget.left_icon(header_icon(icon, theme).size(px(ICON as f32)), ICON),
        None => widget.left_icon(project_avatar(&model.project_name, model.color_index(), size, theme), size),
    };
    let widget = widget
        // The projects are in the list beside it.
        .chevron(has_settings(cx));
    combo(widget, ToolbarWidget::Project, width, model, on_click, focus, theme)
}

/// This computer's name, over its home, as a project's widget without anything to click.
fn place_title(theme: &Theme) -> ToolbarCombo {
    ToolbarCombo::button("place-title", project_sidebar::this_computer())
        .left_icon(header_icon(project_sidebar::LAPTOP, theme).size(px(ICON as f32)), ICON)
        .chevron(false)
        .in_row(f32::from(main_toolbar::height(theme)) as i32)
        .border(main_toolbar::icon_insets(theme))
        .least_height(f32::from(main_toolbar::button_size(theme)) as i32)
        .font_size(main_toolbar::font_size(theme))
}

/// The toolbar's part without widgets, which moves the window: at both sides of the middle toolbar.
fn empty_middle(placed: &PlacedItems) -> Div {
    let Some(x) = placed.middle else { return window_header::drag_area().h_full() };
    let before = (x - placed.widths[0]) as f32;
    let side = || window_header::drag_area().absolute().top_0().bottom_0();
    let after = px(before + placed.widths[1] as f32);
    div().relative().h_full().child(side().left_0().w(px(before))).child(side().left(after).right_0())
}

/// The repository's widget (`GitBranchToolbarComboButton`), with its description as the tooltip.
fn branch_widget(model: &MainToolbarModel, width: i32, on_click: &WidgetClick, focus: FocusHandle, cx: &App) -> Option<ToolbarCombo> {
    let branch = model.branch.as_ref()?;
    let theme = cx.theme();
    let widget = ToolbarCombo::button("vcs-widget", branch.text.clone()).left_icon(header_icon(branch.icon, theme), ICON);
    let widget = combo(widget, ToolbarWidget::Vcs, width, model, on_click, focus, theme);
    Some(match branch.tooltip.clone() {
        Some(tooltip) => widget.tooltip(HelpTooltip::new(tooltip)),
        None => widget,
    })
}

/// The server's widget, whose icon says that there is no connection.
fn server_widget(model: &MainToolbarModel, width: i32, on_click: &WidgetClick, focus: FocusHandle, cx: &App) -> Option<ToolbarCombo> {
    let server = model.server.as_ref()?;
    let theme = cx.theme();
    let widget = ToolbarCombo::button("server-widget", server.name.clone())
        .left_icon(header_icon("own/disconnected.svg", theme), ICON)
        .foreground(server.color)
        .tooltip(HelpTooltip::new(server.tooltip.clone()))
        .chevron(false);
    Some(combo(widget, ToolbarWidget::Server, width, model, on_click, focus, theme))
}

/// The selected file's widget. A middle click or a click with Shift
/// (`UIUtil.isCloseClick`) closes the file.
fn file_widget(model: &MainToolbarModel, width: i32, on_click: &WidgetClick, focus: FocusHandle, cx: &App) -> Option<Div> {
    let file = model.file.as_ref()?;
    let theme = cx.theme();
    let widget = ToolbarCombo::button("file-widget", file.text.clone())
        .left_icon(header_icon(file.icon.clone(), theme), ICON)
        .foreground(file.color.unwrap_or_else(|| main_toolbar::foreground(theme)))
        .tooltip(HelpTooltip::new(file.tooltip.clone()));
    let widget = combo(widget, ToolbarWidget::File, width, model, on_click, focus, theme);
    let close = on_click.clone();
    let place = div().flex().flex_none().items_center().child(widget);
    Some(place.on_mouse_up(MouseButton::Middle, move |_, window, cx| close(ToolbarWidget::CloseFile, Default::default(), window, cx)))
}

/// A widget's icon, its dark version on a dark header in a light theme (`adjustIconForHeader`).
fn header_icon(path: impl Into<SharedString>, theme: &Theme) -> jolt_ui::Icon {
    let icon = icon(path);
    if is_dark_on_light(theme) { icon.dark() } else { icon }
}

/// `forceDarkColors`: whether a light theme has a dark header.
fn is_dark_on_light(theme: &Theme) -> bool {
    !theme.is_dark() && has_dark_background(theme)
}

/// `isDarkToolbar`.
pub fn has_dark_background(theme: &Theme) -> bool {
    jolt_ui::color_util::is_dark(main_toolbar::background(theme, true))
}

/// A message of one of the bundled message bundles.
pub(crate) fn bundle(name: &str, key: &str, args: &[&str], cx: &App) -> String {
    ActionTexts::message(&format!("messages.{name}"), key, args, cx).unwrap_or_default().to_string()
}

/// Run's and Debug's tooltip while the editor's file can't run (`ExecutorAction`'s status for the
/// current file, with no run configuration for it), and the executor action's shortcut.
fn not_runnable_tooltip(action: &str, cx: &App) -> HelpTooltip {
    HelpTooltip::new(bundle("ExecutionBundle", "run.button.on.toolbar.tooltip.current.file.not.runnable", &[], cx))
        .shortcut(ActionShortcuts::text(action, cx))
}

/// `SearchEverywhereAction`'s button: its text, the double Shift gesture
/// (`KeymapTextContext.getModifierDoubleClickText`: the key twice) and what it searches, the
/// classes under their plural name (`GotoClassPresentationUpdater.getActionTitlePluralized`).
fn search_everywhere_tooltip(cx: &App) -> HelpTooltip {
    let classes = bundle("IdeBundle", "go.to.class.kind.text.pluralized", &[], cx);
    HelpTooltip::new(ActionTexts::text("SearchEverywhere", Some("MainToolbar"), cx).unwrap_or_default())
        .shortcut(Some(jolt_ui::keymap_text::double_shift_text().into()))
        .description(bundle("IdeBundle", "search.everywhere.action.tooltip.description.text", &[&classes], cx))
}

/// Where the frame gradient peaks (`ProjectWidgetGradientLocationService`):
/// `WidgetPositionListeners.updatePosition` takes the widget's x, its margin and half the project
/// icon, leaving out the widget's border, so the peak is that far left of the icon's center.
fn project_icon_center(toolbar_left: f32, theme: &Theme) -> Pixels {
    px(toolbar_left) + main_toolbar::dropdown::border_insets(theme).left + px(main_toolbar::icon_size(theme) as f32 / 2.)
}

/// The Islands frame gradient (`IslandsGradientPainter.doGradientPaint`): behind the toolbar and
/// the stripes, the window color brightens toward the project color, which peaks below the
/// project icon and fades out to the right over `RecentProject.MainToolbarGradient.width` and
/// downward over its `height`.
///
/// IntelliJ renders this into an image per pixel (`renderFrameGradientImage`): each pixel is the
/// horizontal two-segment ramp blended toward the window color by its height. Here the ramp is two
/// horizontal gradients and the downward fade a vertical gradient over them, which is the same
/// interpolation.
#[derive(Clone, Copy)]
pub struct FrameGradient {
    /// The window color, and the brightest one.
    main: Hsla,
    blended: Hsla,
    /// Where it is brightest, and how far it goes to the right of there and down.
    center_x: Pixels,
    length: Pixels,
    height: Pixels,
}

impl FrameGradient {
    /// The gradient of the project's color, for a toolbar that starts at `left`. In a window that isn't active it is painted at `opacity` over the window color.
    pub fn new(model: &MainToolbarModel, left: f32, opacity: f32, theme: &Theme) -> Option<Self> {
        let center = theme.color_opt(&format!("RecentProject.Color{}.MainToolbarGradientStart", model.color_index()))?;
        let main = window_theme::background(theme);
        let blended = jolt_ui::color_util::blend_colors_in_rgb(main, center, 0.85 * f64::from(center.a));
        Some(Self {
            main,
            blended: jolt_ui::color_util::alpha_blending(blended.opacity(opacity), main),
            center_x: project_icon_center(left, theme),
            length: px(theme.int("RecentProject.MainToolbarGradient.width", 700) as f32),
            height: px(theme.int("RecentProject.MainToolbarGradient.height", 200) as f32),
        })
    }

    /// Its color at a point of the window.
    pub fn color_at(&self, at: Point<Pixels>) -> Hsla {
        let along = if at.x < self.center_x { at.x / self.center_x } else { 1. - (at.x - self.center_x) / self.length };
        let strength = along.clamp(0., 1.) * (1. - at.y / self.height).clamp(0., 1.);
        jolt_ui::color_util::mix(self.main, self.blended, f64::from(strength))
    }

    pub fn render(self) -> AnyElement {
        let Self { main, blended, center_x, length, height } = self;
        let layer = || div().absolute().top_0().h(height);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(layer().left_0().w(center_x).bg(linear_gradient(90., linear_color_stop(main, 0.), linear_color_stop(blended, 1.))))
            .child(layer().left(center_x).w(length).bg(linear_gradient(90., linear_color_stop(blended, 0.), linear_color_stop(main, 1.))))
            .child(layer().left_0().w(center_x + length).bg(linear_gradient(
                180.,
                linear_color_stop(main.opacity(0.), 0.),
                linear_color_stop(main, 1.),
            )))
            .into_any_element()
    }
}

/// The gradient of the themes without islands (`ProjectWindowCustomizerService.paint`): the header's background turns into
/// the project's color toward the project icon and back within `ide.colorful.toolbar.gradient.radius` of it.
fn header_gradient(color: usize, left: f32, background: gpui::Hsla, theme: &Theme) -> Option<AnyElement> {
    const RADIUS: f32 = 300.;
    const SATURATION: f64 = 0.85;
    let color = theme.color_opt(&format!("RecentProject.Color{color}.MainToolbarGradientStart"))?;
    let blended = jolt_ui::color_util::blend_colors_in_rgb(background, color, SATURATION * f64::from(color.a));
    let offset = f32::from(project_icon_center(left, theme));
    let left = (offset - RADIUS).max(0.).trunc();
    let center = left + (offset - left).trunc();
    let ramp = |x: f32, width: f32, from: gpui::Hsla, to: gpui::Hsla| {
        let gradient = linear_gradient(90., linear_color_stop(from, 0.), linear_color_stop(to, 1.));
        div().absolute().top_0().h_full().left(px(x)).w(px(width)).bg(gradient)
    };
    let gradient = div().absolute().top_0().left_0().size_full();
    Some(gradient.child(ramp(left, center - left, background, blended)).child(ramp(center, RADIUS, blended, background)).into_any_element())
}

/// The toolbar's items and how wide they are once it is fitted to the window, with their borders.
struct PlacedItems {
    /// Those of the left, the middle and the right toolbar.
    sections: [Vec<(ToolbarItem, i32)>; 3],
    widths: [i32; 3],
    /// Where the middle toolbar starts, if there is one.
    middle: Option<i32>,
    run_configuration: SharedString,
    /// The selector's tooltip (`RedesignedRunConfigurationSelector.getToolTipText`), with the name if that is cut.
    run_configuration_tooltip: SharedString,
    /// The run configuration's text width, as the selector measures it (fractional metrics), and the room its toolbar gives it.
    run_configuration_width: (i32, i32),
}

/// The icon of a branch or a file.
const ICON: i32 = 16;
/// The only run configuration there is.
const RUN_CONFIGURATION: &str = "Current File";

/// How wide an item of the toolbar is.
#[derive(Clone, Default)]
struct ItemWidth {
    /// The text that can be cut, and the item's width without it.
    text: String,
    frame: i32,
    preferred: i32,
    minimum: i32,
    /// What else the item has, beside the part with the text.
    rest: i32,
}

impl ItemWidth {
    fn fixed(width: i32) -> Self {
        Self { frame: width, preferred: width, minimum: width, ..Self::default() }
    }

    fn is_resizable(&self) -> bool {
        self.minimum < self.preferred
    }
}

/// How wide the toolbar's items are.
struct ToolbarWidths {
    sections: [Vec<(ToolbarItem, ItemWidth)>; 3],
    /// The button for updates, at the end.
    update: i32,
}

impl ToolbarWidths {
    fn new(model: &MainToolbarModel, window: &Window, cx: &App) -> Self {
        let theme = cx.theme();
        let measures = TextMeasures::new(window, cx);
        let measure = |text: &str| measures.toolbar(text);
        let px_i = |p: Pixels| f32::from(p) as i32;
        let icon_insets = main_toolbar::icon_insets(theme);
        // The combo widgets keep 4 characters and "..." (`computeTextComponentMinimumSize`).
        let combo = |text: &str, icon: i32, chevron: bool| {
            let frame = px_i(icon_insets.left + icon_insets.right) + ToolbarCombo::frame_width(icon, chevron, theme);
            let (preferred, minimum) = (frame + measure(text), frame + least_text_width(text, &measure));
            ItemWidth { text: text.to_owned(), frame, preferred, minimum, rest: 0 }
        };
        let width = |item: &ToolbarItem| match item {
            ToolbarItem::Widget(ToolbarWidget::Project) => {
                let icon = model.subject.icon().map_or(main_toolbar::icon_size(theme), |_| ICON);
                combo(&model.project_name, icon, has_settings(cx))
            }
            ToolbarItem::Widget(ToolbarWidget::Vcs) => combo(model.branch.as_ref().map_or("", |branch| &branch.text), ICON, true),
            ToolbarItem::Widget(ToolbarWidget::Server) => combo(model.server.as_ref().map_or("", |server| &server.name), ICON, false),
            ToolbarItem::Widget(ToolbarWidget::File) => combo(model.file.as_ref().map_or("", |file| &file.text), ICON, true),
            ToolbarItem::Widget(ToolbarWidget::RunConfiguration) => Self::run_widget(&measures, theme),
            ToolbarItem::Separator => ItemWidth::fixed(jolt_ui::action_toolbar::SEPARATOR_WIDTH as i32),
            ToolbarItem::Widget(_) | ToolbarItem::Action(_) => {
                ItemWidth::fixed(px_i(main_toolbar::button_size(theme) + icon_insets.left + icon_insets.right))
            }
        };
        let shown = ToolbarContents::get(cx).shown(model, cx);
        let sections = shown.map(|items| items.into_iter().map(|item| (item.clone(), width(&item))).collect());
        Self { sections, update: crate::app_update::popup::button_width(window, cx).unwrap_or_default() as i32 }
    }

    /// The run configuration's selector and the buttons after it.
    fn run_widget(measures: &TextMeasures, theme: &Theme) -> ItemWidth {
        let px_i = |p: Pixels| f32::from(p) as i32;
        let insets = run_widget::button_insets(theme);
        let margin = run_widget::selector_margins(theme);
        // The selector's icon is `ActionButtonWithText.getFallbackIcon`, `EmptyIcon.ICON_0`: no width,
        // but the label layout still puts `iconTextSpace` (`gapAfterLeftIcons`) before the text.
        let frame =
            px_i(insets.left + insets.right + margin.left + margin.right) + SELECTOR_ICON_TEXT_GAP + TEXT_ARROW_SPACE + ARROW_ICON_SIZE;
        // The selector (`RedesignedRunConfigurationSelectorButton`) wants its text's fractional width;
        // its minimum (`getMinimumSize`) keeps 5 characters and the ellipsis, by the component's
        // integer metrics.
        let text = RUN_CONFIGURATION;
        let preferred = frame + measures.selector(text);
        let minimum = match text.chars().count() <= SELECTOR_MIN_LENGTH {
            true => preferred,
            false => {
                let kept: String = text.chars().take(SELECTOR_MIN_LENGTH).collect();
                preferred - (measures.selector_integer(text) - measures.selector_integer(&format!("{kept}{ELLIPSIS}")))
            }
        };
        let buttons = 4 * px_i(run_widget::button_size(theme).width + insets.left + insets.right);
        ItemWidth { text: text.to_owned(), frame, preferred, minimum, rest: buttons + px_i(run_widget::TOOLBAR_RIGHT_INSET) }
    }

    fn items(&self) -> impl Iterator<Item = &ItemWidth> {
        self.sections.iter().flatten().map(|(_, width)| width)
    }

    /// What can't be cut takes.
    fn fixed(&self) -> i32 {
        self.update + self.items().map(|item| item.rest + if item.is_resizable() { 0 } else { item.preferred }).sum::<i32>()
    }

    /// The preferred width of all its toolbars.
    fn total(&self) -> i32 {
        self.update + self.items().map(|item| item.rest + item.preferred).sum::<i32>()
    }
}

/// How the widgets measure their texts.
struct TextMeasures<'a> {
    window: &'a Window,
    font: gpui::Font,
    size: Pixels,
    fractional_font: gpui::Font,
    selector_size: Pixels,
}

impl<'a> TextMeasures<'a> {
    fn new(window: &'a Window, cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            window,
            font: jolt_ui::fonts::ui_font(&theme.ui_font_family),
            size: main_toolbar::font_size(theme),
            fractional_font: jolt_ui::fonts::fractional_ui_font(&theme.ui_font_family),
            selector_size: run_widget::selector_font_size(theme),
        }
    }

    fn toolbar(&self, text: &str) -> i32 {
        f32::from(jolt_ui::text_metrics::java_string_width(text, &self.font, self.size, self.window)) as i32
    }

    /// The run configuration selector lays its text out with `GraphicsUtil.fontMetrics`, whose metrics are fractional.
    fn selector(&self, text: &str) -> i32 {
        f32::from(jolt_ui::text_metrics::fractional_string_width(text, &self.fractional_font, self.selector_size, self.window)) as i32
    }

    fn selector_integer(&self, text: &str) -> i32 {
        f32::from(jolt_ui::text_metrics::integer_string_width(text, &self.font, self.selector_size, self.window)) as i32
    }
}

/// `MainToolbar` gives its toolbars its width less four layout gaps, and `CompressingLayoutStrategy`
/// shares what the fixed components leave among the resizable ones: the combo widgets whose text can
/// be cut. Each starts at its least width and the narrowest grows first, up to its preferred width.
/// A widget narrower than preferred cuts its text (`DefaultCutStrategy`).
/// `width` is the toolbar's.
impl PlacedItems {
    fn new(model: &MainToolbarModel, width: Pixels, window: &Window, cx: &App) -> Self {
        let measures = TextMeasures::new(window, cx);
        let fractional = |text: &str| measures.selector(text);
        let widths = ToolbarWidths::new(model, window, cx);
        let toolbar_width = f32::from(width) as i32 - 4 * LAYOUT_GAP;
        let resizable: Vec<_> = widths.items().filter(|item| item.is_resizable()).map(|item| (item.minimum, item.preferred)).collect();
        let mut shared = distribute(toolbar_width - widths.fixed(), &resizable).into_iter();
        let update = widths.update;
        let mut selector = None;
        let sections = widths.sections.map(|items| {
            let place = |(item, width): (ToolbarItem, ItemWidth)| {
                let compressed = if width.is_resizable() { shared.next().unwrap_or(width.preferred) } else { width.preferred };
                let rest = width.rest;
                if item == ToolbarItem::Widget(ToolbarWidget::RunConfiguration) {
                    selector = Some((width, compressed));
                }
                (item, compressed + rest)
            };
            items.into_iter().map(place).collect::<Vec<_>>()
        });
        let (run_configuration, tooltip, run_configuration_width) = match selector {
            Some((item, width)) => {
                // `layout`'s room for the text leaves out the arrow and its button rect, but not the gap before the arrow.
                let text = match item.is_resizable() {
                    true => trim_run_configuration_name(&item.text, width - (item.frame - TEXT_ARROW_SPACE), &fractional),
                    false => item.text.clone(),
                };
                let bundle = "messages.ExecutionBundle";
                let name = jolt_ui::notification_balloon::escape_html(&item.text);
                let tooltip = match text != item.text {
                    true => {
                        let key = "choose.run.configuration.action.new.ui.button.description.long";
                        crate::main_menu::message(bundle, key, &[&name], cx)
                    }
                    false => crate::main_menu::message(bundle, "choose.run.configuration.action.new.ui.button.description", &[], cx),
                };
                let widths = (fractional(&text), width - item.frame);
                (text, tooltip, widths)
            }
            None => Default::default(),
        };
        let widths = sections.each_ref().map(|items| items.iter().map(|(_, width)| width).sum::<i32>());
        let toolbars = (widths[0], widths[1], widths[2] + update);
        let middle = (!sections[1].is_empty()).then(|| middle_start(toolbar_width + 4 * LAYOUT_GAP, toolbars));
        Self {
            sections,
            widths,
            middle,
            run_configuration: run_configuration.into(),
            run_configuration_tooltip: tooltip.into(),
            run_configuration_width,
        }
    }
}

/// `HorizontalLayout.layoutContainer`: where the middle one of toolbars this wide starts in `width`. It is in the middle,
/// unless one of the others would be closer to it than two gaps.
fn middle_start(width: i32, (left, middle, right): (i32, i32, i32)) -> i32 {
    let least = left + 2 * LAYOUT_GAP;
    let most = (width - right).max(least) - middle - 2 * LAYOUT_GAP;
    ((width - middle) / 2).min(most).max(least)
}

/// The file's name as its widget shows it (`StringUtil.shortenTextWithEllipsis(filename, 60, 30)`).
pub fn shorten_file_name(name: &str) -> String {
    const MOST: usize = 60;
    const SUFFIX: usize = 30;
    const DOTS: &str = "...";
    let count = name.chars().count();
    if count <= MOST {
        return name.to_string();
    }
    name.chars().take(MOST - SUFFIX - DOTS.len()).chain(DOTS.chars()).chain(name.chars().skip(count - SUFFIX)).collect()
}

/// The characters the run configuration selector keeps at its narrowest, and its ellipsis
/// (`StringUtil.ELLIPSIS`).
const SELECTOR_MIN_LENGTH: usize = 5;
const ELLIPSIS: &str = "\u{2026}";
/// `ActionButtonWithText.TEXT_ARROW_SPACE`: between the text and the arrow.
const TEXT_ARROW_SPACE: i32 = 2;
/// The arrow's size: `getDownArrowIcon`, `AllIcons.General.ChevronDown`, a 16x16 icon.
const ARROW_ICON_SIZE: i32 = 16;
/// `RedesignedRunConfigurationSelectorButton.iconTextSpace`: `ToolbarComboWidgetUiSizes.gapAfterLeftIcons`.
const SELECTOR_ICON_TEXT_GAP: i32 = 6;

/// `trimRunConfigurationName`: the longest cut of `text` within `max_width`, found by a binary
/// search over the characters kept, which `split_char_count` shares between its two ends.
fn trim_run_configuration_name(text: &str, max_width: i32, measure: &impl Fn(&str) -> i32) -> String {
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |count: usize| -> String {
        let (prefix, suffix) = split_char_count(count);
        if prefix + suffix >= chars.len() {
            return text.to_owned();
        }
        let head: String = chars[..prefix].iter().collect();
        let tail: String = chars[chars.len() - suffix..].iter().collect();
        format!("{head}{ELLIPSIS}{tail}")
    };
    // `binarySearch` over 0..len: the last length whose cut still fits.
    let (mut low, mut high) = (0usize, chars.len());
    while low < high {
        let middle = (low + high) / 2;
        if measure(&cut(middle)) <= max_width {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    cut(low.saturating_sub(1))
}

/// `splitCharCount`: past 16 characters the end keeps 8 and the start the rest; from 9 to 16 the
/// start keeps 8 and the end the rest; up to 8, all at the start.
fn split_char_count(count: usize) -> (usize, usize) {
    match count {
        16.. => (count - 8, 8),
        9..=15 => (8, count - 8),
        _ => (count, 0),
    }
}

/// `calculateResizableComponentWidths`: `available` shared among components given as
/// (minimum, preferred) widths.
fn distribute(available: i32, components: &[(i32, i32)]) -> Vec<i32> {
    let preferred_sum: i32 = components.iter().map(|c| c.1).sum();
    if available >= preferred_sum {
        return components.iter().map(|c| c.1).collect();
    }
    let mut widths: Vec<i32> = components.iter().map(|c| c.0).collect();
    let mut sum: i32 = widths.iter().sum();
    loop {
        // The narrowest compressible component, the one with most room to grow among equals.
        let mut queue: Vec<usize> = (0..components.len()).filter(|&i| widths[i] < components[i].1).collect();
        if sum >= available || queue.is_empty() {
            break;
        }
        queue.sort_by_key(|&i| (widths[i], -components[i].1));
        let first = queue[0];
        let max_allowed = widths[first] + (available - sum);
        let new_width = match queue.get(1) {
            None => components[first].1.min(max_allowed),
            Some(&next) => (widths[next] + 1).min(max_allowed).min(components[first].1),
        };
        sum += new_width - widths[first];
        widths[first] = new_width;
    }
    widths
}

/// A toolbar component with an empty `border` around its inner area, which its hover background
/// fills.
fn cell(border: Edges<Pixels>, inner: impl IntoElement) -> Div {
    div().flex().flex_none().pt(border.top).pb(border.bottom).pl(border.left).pr(border.right).child(inner)
}

/// A widget of the main toolbar, `width` wide with its border, as `MyActionToolbarImpl` sets it up. Its border is
/// `MainToolbar.Icon.insets`: the toolbar zeroes a copy's sides, but `JBEmptyBorder` reads the theme value again, so the sides stay.
fn combo(
    combo: ToolbarCombo,
    widget: ToolbarWidget,
    width: i32,
    model: &MainToolbarModel,
    on_click: &WidgetClick,
    focus: FocusHandle,
    theme: &Theme,
) -> ToolbarCombo {
    let hover = match widget {
        ToolbarWidget::File => main_toolbar::dropdown::file_hover_background(theme, model.gradient),
        _ => main_toolbar::dropdown::hover_background(theme, model.gradient),
    };
    let click = on_click.clone();
    combo
        .in_row(f32::from(main_toolbar::height(theme)) as i32)
        .border(main_toolbar::icon_insets(theme))
        .least_height(f32::from(main_toolbar::button_size(theme)) as i32)
        .font_size(main_toolbar::font_size(theme))
        .width(width)
        .hover_background(hover)
        .popup_shown(model.popup == Some(widget))
        .focus_handle(focus)
        .on_click(move |bounds, window, cx| click(widget, *bounds, window, cx))
}

/// `AbstractPopup.calcHorizontalAlignment` for a toolbar combo: a popup under it lines its content
/// up with the combo's (`ToolbarComboButton.getLeftGap`: its border and margin, less the popup's
/// selection insets).
pub fn popup_x_offset(theme: &Theme) -> Pixels {
    let left_gap = main_toolbar::icon_insets(theme).left + main_toolbar::dropdown::border_insets(theme).left;
    left_gap - jolt_ui::popup_window::content_left(theme)
}

/// The run configuration selector (`RedesignedRunConfigurationSelector`, an `ActionButtonWithText`):
/// the run widget button border, its own margins, the text and the chevron. The text takes the width
/// the layout measured and sits on the label baseline of the button's inner height; the button
/// paints it after `UISettings.setupAntialiasing`, so with the painter font.
fn run_configuration_selector(
    gradient: bool,
    theme: &Theme,
    text: SharedString,
    (text_width, room): (i32, i32),
    focus: &FocusHandle,
    window: &Window,
    cx: &App,
) -> Div {
    const BEFORE_CHEVRON_GAP: f32 = TEXT_ARROW_SPACE as f32;
    let height = run_widget::button_size(theme).height;
    let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, run_widget::selector_font_size(theme), FontWeight::NORMAL, cx);
    let baseline = metrics.label_baseline(0, f32::from(height) as i32);
    // `RunWidgetButtonLook.getStateBackground`.
    let colors = (main_toolbar::icon_hover_background(theme, gradient), main_toolbar::icon_pressed_background(theme, gradient));
    let margin = run_widget::selector_margins(theme);
    let combo = div()
        .id("run-configuration")
        .h(height)
        .flex()
        .flex_none()
        .items_center()
        .pl(margin.left)
        .pr(margin.right)
        .rounded(main_toolbar::dropdown::radius(theme))
        .hover(move |s| s.bg(colors.0))
        .active(move |s| s.bg(colors.1))
        // A click doesn't drag the window, nor take the focus.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_any_mouse_down(|_, window, _| window.prevent_default())
        .track_focus(focus)
        .relative()
        .when(jolt_ui::popup_window::has_focus(focus, window), |combo| {
            // `HeaderToolbarButtonLook.paintLookBorder`.
            let ring = jolt_ui::darcula::focus_ring(f32::from(main_toolbar::button_radius(theme)) * 2., theme);
            combo.child(ring.top_0().left_0().size_full())
        })
        // The empty fallback icon's gap.
        .child(div().flex_none().w(px(SELECTOR_ICON_TEXT_GAP as f32)))
        .child(
            div().relative().flex_none().w(px(text_width as f32)).h(height).child(
                div()
                    .absolute()
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .font(jolt_ui::fonts::painter_font(&theme.ui_font_family))
                    .text_size(run_widget::selector_font_size(theme))
                    .child(text),
            ),
        )
        .child(div().w(px(BEFORE_CHEVRON_GAP)).flex_none())
        // `paintComponent`: the arrow at `textRect.y + (textRect.height - arrowIcon.iconHeight) / 2 + 1`,
        // the text rect being the label layout's (its top the baseline less the ascent, as tall as
        // the font's height).
        .child(
            // The arrow follows the text, whatever room is left after it.
            div().relative().flex_none().w(px((ARROW_ICON_SIZE + room - text_width) as f32)).h(height).child(
                div()
                    .absolute()
                    .top(px((baseline - metrics.ascent + (metrics.height - ARROW_ICON_SIZE) / 2 + 1) as f32))
                    .child(icon(general::CHEVRON_DOWN)),
            ),
        );
    cell(run_widget::button_insets(theme), combo)
}

/// A run widget button: the `RunWidget` button size inside the run widget button border.
fn run_widget_button(
    id: &'static str,
    path: &'static str,
    gradient: bool,
    theme: &Theme,
    configure: impl FnOnce(ActionButton) -> ActionButton,
) -> Div {
    let button = ActionButton::new(id, path)
        .focus_ring()
        .size(run_widget::button_size(theme).height)
        .radius(main_toolbar::button_radius(theme))
        .hover_background(main_toolbar::icon_hover_background(theme, gradient))
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient));
    cell(run_widget::button_insets(theme), configure(button))
}

/// A main toolbar button (`MyActionToolbarImpl`): as large as the toolbar's minimum button size, with the toolbar's icon size
/// (`HeaderToolbarButtonLook`). It goes inside `MainToolbar.Icon.insets`.
fn main_toolbar_action(
    id: impl Into<gpui::ElementId>,
    path: impl Into<SharedString>,
    gradient: bool,
    theme: &Theme,
    help: HelpTooltip,
) -> ActionButton {
    let icon_size = main_toolbar::icon_size(theme);
    ActionButton::new(id, jolt_ui::icon_of_size(path.into(), icon_size))
        .focus_ring()
        .dark_icon(is_dark_on_light(theme))
        .help(help)
        .size(main_toolbar::button_size(theme))
        .icon_size(px(icon_size as f32))
        .radius(main_toolbar::button_radius(theme))
        .hover_background(main_toolbar::icon_hover_background(theme, gradient))
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient))
}

/// The icon of the project `name`, with the project's color.
pub(crate) fn project_avatar(name: &str, color: usize, size: i32, theme: &Theme) -> AvatarIcon {
    AvatarIcon::new(name, project_colors(color, theme), size).arc_ratio(PROJECT_ARC)
}

fn project_colors(color: usize, theme: &Theme) -> (Hsla, Hsla) {
    let color = |end: &str, default| theme.color_or(&format!("RecentProject.Color{color}.Avatar.{end}"), default);
    (color("Start", 0xCE443C), color("End", 0xE77E41))
}

/// The icon of a project that isn't open: gray, and half as opaque.
pub(crate) fn closed_avatar(name: &str, color: usize, size: i32, theme: &Theme) -> Div {
    let gray = |color: Hsla| {
        let color = color.to_rgb();
        // The luminance of its sRGB values, as CSS's `grayscale` has it.
        let light = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
        Hsla::from(gpui::Rgba { r: light, g: light, b: light, a: color.a })
    };
    let (start, end) = project_colors(color, theme);
    div().flex_none().opacity(0.55).child(AvatarIcon::new(name, (gray(start), gray(end)), size).arc_ratio(PROJECT_ARC))
}

/// `RecentProjectIconHelper`'s ratio of the arc to the icon's size.
const PROJECT_ARC: f32 = 0.4;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_menus_show_as_have_room() {
        let widths = [35., 37., 43., 67.];
        assert_eq!(fitting(&widths, 30., 182.), 4);
        // The button takes room as soon as one has none.
        assert_eq!(fitting(&widths, 30., 181.), 3);
        assert_eq!(fitting(&widths, 30., 144.), 2);
        assert_eq!(fitting(&widths, 30., 102.), 2);
        // One stays.
        assert_eq!(fitting(&widths, 30., -50.), 1);
        assert_eq!(fitting(&[], 30., 10.), 0);
        assert_eq!(fitting(&[], 30., -10.), 0);
    }

    #[test]
    fn the_middle_group_makes_room_for_its_neighbours() {
        let gaps = 2 * LAYOUT_GAP;
        assert_eq!(middle_start(1000, (100, 200, 100)), 400);
        // The left toolbar reaches past where the middle one would start.
        assert_eq!(middle_start(1000, (450, 200, 100)), 450 + gaps);
        assert_eq!(middle_start(1000, (100, 200, 450)), 1000 - 450 - 200 - gaps);
        // Without room for all three it stays right of the left one.
        assert_eq!(middle_start(500, (200, 200, 200)), 200 + gaps);
    }

    #[test]
    fn long_file_names_lose_their_middle() {
        assert_eq!(shorten_file_name("main.rs"), "main.rs");
        let name = "a".repeat(40) + &"b".repeat(21);
        assert_eq!(shorten_file_name(&name[1..]), name[1..]);
        assert_eq!(shorten_file_name(&name), "a".repeat(27) + "..." + &"a".repeat(9) + &"b".repeat(21));
    }
}

#[cfg(test)]
mod compression_tests {
    use super::*;

    #[test]
    fn distribute_keeps_preferred_widths_when_they_fit() {
        assert_eq!(distribute(500, &[(50, 100), (60, 120)]), vec![100, 120]);
    }

    #[test]
    fn distribute_grows_the_narrowest_first() {
        // 150 to share: both start at their minimum (sum 110); the narrower grows past the other,
        // then they take turns.
        let widths = distribute(150, &[(50, 100), (60, 120)]);
        assert_eq!(widths.iter().sum::<i32>(), 150);
        assert!((widths[0] - widths[1]).abs() <= 1);
    }

    #[test]
    fn trims_run_configurations_in_the_middle() {
        let measure = |text: &str| text.chars().count() as i32 * 10;
        assert_eq!(split_char_count(20), (12, 8));
        assert_eq!(split_char_count(12), (8, 4));
        assert_eq!(split_char_count(5), (5, 0));
        assert_eq!(trim_run_configuration_name("Current File", 200, &measure), "Current File");
        // 14 characters fit: 13 kept with the ellipsis, 8 at the start and 5 at the end.
        assert_eq!(trim_run_configuration_name("A very long configuration name", 140, &measure), "A very l\u{2026} name");
        assert_eq!(trim_run_configuration_name("A very long configuration name", 60, &measure), "A ver\u{2026}");
    }

    #[test]
    fn reads_the_stored_project_color() {
        let workspace = |index: &str| {
            format!(
                "<project version=\"4\">\n  <component name=\"ProjectColorInfo\">{{\n  &quot;associatedIndex&quot;: {index},\n  &quot;fromUser&quot;: false\n}}</component>\n</project>\n"
            )
        };
        assert_eq!(color_index_in(&workspace("2")), Some(2));
        assert_eq!(color_index_in(&workspace("-1")), None);
        assert_eq!(color_index_in(&workspace("9")), None);
        assert_eq!(color_index_in(""), None);
    }

    /// A window with the toolbar, and the widgets that were clicked in it.
    struct Bar {
        model: MainToolbarModel,
        focus: Entity<BarFocus>,
        clicked: std::rc::Rc<std::cell::RefCell<Vec<gpui::SharedString>>>,
    }

    impl gpui::Render for Bar {
        fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
            let clicked = self.clicked.clone();
            let on_click: WidgetClick = std::rc::Rc::new(move |widget, _, _, _| clicked.borrow_mut().push(widget.id()));
            div().size_full().child(render(&self.model, TopRow::Toolbar { in_header: false }, None, on_click, &self.focus, window, cx))
        }
    }

    #[gpui::test]
    fn the_keyboard_goes_through_the_widgets(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let clicked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let file = FileWidget { icon: "expui/fileTypes/text.svg".into(), color: None, text: "a.txt".into(), tooltip: "a.txt".into() };
        let window = cx.add_window(|_, cx| Bar {
            model: MainToolbarModel {
                project_name: "Jolt".into(),
                branch: None,
                server: None,
                branch_place: Default::default(),
                stored_color: None,
                file: Some(file),
                gradient: false,
                subject: ToolbarSubject::Project,
                popup: None,
            },
            focus: cx.new(|cx| BarFocus::new(crate::bar_focus::PassesTo::SamePlace, cx)),
            clicked: clicked.clone(),
        });
        let draw = |cx: &mut gpui::TestAppContext| {
            for _ in 0..2 {
                cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
                cx.run_until_parked();
            }
        };
        let press = |keys: &str, cx: &mut gpui::TestAppContext| {
            draw(cx);
            cx.simulate_keystrokes(window.into(), keys);
            clicked.borrow_mut().pop()
        };
        // The window's own Tab doesn't get into it.
        draw(cx);
        window.update(cx, |_, window, cx| window.focus_next(cx)).unwrap();
        assert_eq!(press("enter", cx), None);
        window.update(cx, |bar, window, cx| bar.focus.update(cx, |focus, cx| focus.focus_first(window, cx))).unwrap();
        let all = ["project", "file", "run configuration", "run more", "search everywhere", "settings", "project"];
        for expected in all {
            assert_eq!(press("enter", cx).as_deref(), Some(expected));
            assert_eq!(press("space", cx).as_deref(), Some(expected));
            // Those with an arrow open by it, too.
            let has_arrow = matches!(expected, "project" | "file" | "run configuration");
            assert_eq!(press("down", cx).as_deref(), has_arrow.then_some(expected));
            press("tab", cx);
        }
        // From the file's, which goes away.
        assert_eq!(press("enter", cx).as_deref(), Some("file"));
        window.update(cx, |bar, _, cx| (bar.model.file, _) = (None, cx.notify())).unwrap();
        assert_eq!(press("enter", cx).as_deref(), Some("run configuration"));
        assert_eq!(press("left", cx), None);
        assert_eq!(press("enter", cx).as_deref(), Some("project"));
    }
}
