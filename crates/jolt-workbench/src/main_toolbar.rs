// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/ui/src/com/intellij/util/ui/AvatarUtils.kt (project initials and avatar)
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsGradientPainter.kt
// - platform/platform-impl/src/com/intellij/ide/ProjectWindowCustomizerService.kt (gradient colors)
// - platform/platform-impl/src/com/intellij/ide/ProjectColorInfoManager.kt (the stored color)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/ToolbarComboButtonUI.kt (widget layout)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainToolbar.kt (button borders)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/FilenameToolbarWidgetAction.kt
// - platform/platform-api/src/com/intellij/ui/components/panels/HorizontalLayout.kt (the middle group)
// - platform/execution-impl/src/com/intellij/execution/ui/RedesignedRunWidget.kt (run widget layout)
// - platform/editor-ui-api/src/com/intellij/openapi/actionSystem/toolbarLayout/CompressingLayoutStrategy.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/DefaultCutStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/MainMenuWithButton.kt (recalculateWidth)
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/toolbar/ToolbarFrameHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/customFrameDecorations/header/titleLabel/SimpleCustomDecorationPath.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaMenuBarBorder.java

//! The main toolbar across the top of the frame: on macOS it shares the window title bar with
//! the traffic lights. Left: project and branch widgets; right: run widget, search, settings.

use gpui::{
    AnyElement, App, Div, Edges, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient,
    prelude::FluentBuilder as _, px,
};
use jolt_settings::{AppearanceOptions, MainMenuMode};
use jolt_ui::current_theme::{main_toolbar, popup, run_widget, window as window_theme};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::{general, run};
use jolt_ui::menu_bar::{self, BarMenu};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_ui::{ActionButton, ActiveTheme, Theme, icon, window_header};

use crate::branch_widget::BranchWidget;
use crate::main_menu::MenuNames;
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
    let button = menu.and_then(|menu| menu_button(menu, false, &on_click, window, cx));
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
    /// The menu's place in `row`; none where the menu isn't, as the system has a menu bar.
    pub fn new(row: TopRow, model: &MainToolbarModel, window: &Window, cx: &App) -> Option<Self> {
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
                    _ => (ToolbarWidths::new(model, window, cx).total() + 4 * LAYOUT_GAP) as f32 + TOOLBAR_INSETS,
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
fn menu_button(menu: &MenuPlace, gradient: bool, on_click: &WidgetClick, window: &Window, cx: &App) -> Option<Div> {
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
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient));
    let button = clickable(div().child(button), ToolbarWidget::MainMenu, on_click);
    Some(div().absolute().left(menu.bounds.left() - border + px(menu.names_width)).top(inset).child(button))
}

/// What the menu bar needs to be in its place, with the project's gradient unless the header is the narrow one
/// (`ExpandableMenu`). The names are as opaque as the header, `opacity`.
pub fn menu_header(
    menu: &MenuPlace,
    model: &MainToolbarModel,
    frame: Option<FrameGradient>,
    opacity: f32,
    window: &Window,
    cx: &App,
) -> jolt_ui::menu_bar::Header {
    let border = window_header::border_width(window, cx);
    let theme = cx.theme();
    let background = main_toolbar::background(theme, jolt_ui::popup_window::is_active(window, cx));
    let (color, left) = (model.color_index(), toolbar_left(menu.row, Some(menu), window, cx));
    let gradient = (model.gradient && menu.row != TopRow::Title).then(|| -> jolt_ui::menu_bar::Backdrop {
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
        colored: model.gradient,
        merged: menu_mode(cx) == MainMenuMode::Merged && menu.row != TopRow::MenuBar,
        names: menu.names.clone().map(|(menus, count)| jolt_ui::menu_bar::Names { menus, count, opacity }),
    }
}

/// Width kept free for the macOS window buttons (`macWindowButtonsGap`), which stay 52 wide whatever the UI's scale, with a gap
/// of 13 at each side.
pub(crate) fn mac_window_buttons_gap() -> f32 {
    if cfg!(target_os = "macos") { 26. + 52. / jolt_ui::ide_scale::factor() } else { 0. }
}

/// Where the toolbar's widgets start in `row`: after the window buttons, or the window's icon and the menu.
pub fn toolbar_left(row: TopRow, menu: Option<&MenuPlace>, window: &Window, cx: &App) -> f32 {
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

pub struct MainToolbarModel {
    pub project_name: SharedString,
    pub branch: Option<BranchWidget>,
    /// The color the project's workspace file stores (`ProjectColorInfo.associatedIndex`), 0 to 8.
    pub stored_color: Option<usize>,
    /// The selected file, while the toolbar shows it.
    pub file: Option<FileWidget>,
    /// `ProjectWindowCustomizerService.isActive`: the project's color is behind the toolbar.
    pub gradient: bool,
    /// The combo widget whose popup is open.
    pub popup: Option<ToolbarWidget>,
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

/// How a combo widget looks under the pointer or with its popup open (`ExpandableComboAction.MyPopupModel.isSelected`).
#[derive(Clone, Copy)]
struct ComboState {
    background: gpui::Hsla,
    popup: bool,
}

impl MainToolbarModel {
    fn combo_state(&self, widget: ToolbarWidget, theme: &Theme) -> ComboState {
        let background = match widget {
            ToolbarWidget::File => main_toolbar::dropdown::file_hover_background(theme, self.gradient),
            _ => main_toolbar::dropdown::hover_background(theme, self.gradient),
        };
        ComboState { background, popup: self.popup == Some(widget) }
    }
}

/// The color index the project's `.idea/workspace.xml` stores: the `ProjectColorInfo` component
/// holds JSON with an `associatedIndex` (`ProjectColorInfoManager`), -1 or out of range for none.
pub fn stored_color_index(root: &std::path::Path) -> Option<usize> {
    let workspace = std::fs::read_to_string(root.join(".idea/workspace.xml")).ok()?;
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
}

/// What a click on a widget does, given the widget's bounds in the window (its popup shows under
/// it, `showUnderneathOf`).
pub type WidgetClick = std::rc::Rc<dyn Fn(ToolbarWidget, gpui::Bounds<Pixels>, &mut Window, &mut App)>;

/// `element` with its bounds kept as it paints, clicked through `on_click`.
fn clickable(element: Div, widget: ToolbarWidget, on_click: &WidgetClick) -> Div {
    let click = on_click.clone();
    jolt_ui::with_bounds(element, move |bounds, window, cx| click(widget, *bounds, window, cx))
}

/// The main toolbar in `row`, with the menu if it is there.
pub fn render(
    model: &MainToolbarModel,
    row: TopRow,
    menu: Option<&MenuPlace>,
    on_click: WidgetClick,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let in_header = row == TopRow::Toolbar { in_header: true };
    let room = if in_header { window_header::frame_room(window, cx) } else { None }.unwrap_or_default();
    let left = toolbar_left(row, menu, window, cx);
    let border = window_header::border_width(window, cx);
    let texts = compressed_texts(model, window.viewport_size().width - room.right - border * 2. - px(left), window, cx);
    let file = file_widget(model, &texts, &on_click, window, cx);
    let branch = branch_widget(model, &texts, &on_click, window, cx);
    let height = main_toolbar::height(cx.theme());
    // `LinuxFrameButton.updateUI`: the icons are for the active window's background.
    let background = main_toolbar::background(cx.theme(), true);
    let controls = in_header.then(|| window_header::frame_controls(height, background, window, cx)).flatten();
    let header = div().id("main-toolbar");
    let header = if in_header { window_header::moves_window(header, window, cx) } else { header };
    let menu = menu.and_then(|menu| menu_button(menu, model.gradient, &on_click, window, cx));
    let on_dark = is_dark_on_light(cx.theme());
    let click = on_click.clone();
    let update =
        crate::app_update::popup::button(on_dark, move |bounds, window, cx| click(ToolbarWidget::Update, bounds, window, cx), window, cx);
    let cx: &App = cx;
    let theme = cx.theme();
    // Out of the header it has the background of an active window's (`ToolbarCreator`).
    let active = !in_header || jolt_ui::popup_window::is_active(window, cx);
    let run_color = run_widget::run_icon_color(theme);
    let icon_color = run_widget::icon_color(theme);

    let toolbar = div()
        .relative()
        .h_full()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        // The left toolbar (`MainToolbarLeft`), its widgets side by side.
        .child(clickable(
            combo_cell(
                "project-widget",
                model.combo_state(ToolbarWidget::Project, theme),
                theme,
                Some(
                    project_avatar(&model.project_name, model.color_index(), main_toolbar::icon_size(theme), window, cx).into_any_element(),
                ),
                texts.project.clone(),
                window,
                cx,
            ),
            ToolbarWidget::Project,
            &on_click,
        ))
        .children(branch)
        // `HorizontalLayout.layoutContainer`: with too little room, two gaps stay at both sides of the middle toolbar, and what
        // is right of it runs out of the window.
        .child(empty_middle(&texts).flex_1().min_w(px((texts.middle_width + 4 * LAYOUT_GAP) as f32)))
        .children(file)
        // The right toolbar (`MainToolbarRight`): the run widget (`RunToolbarMainActionGroup`) first,
        // then the right-aligned Search Everywhere and Settings buttons, flush with the window edge.
        .child(
            div()
                .flex()
                .flex_none()
                .pr(run_widget::TOOLBAR_RIGHT_INSET)
                .child(clickable(
                    run_configuration_selector(model.gradient, theme, texts.run_configuration.clone(), texts.run_configuration_width, cx),
                    ToolbarWidget::RunConfiguration,
                    &on_click,
                ))
                // Nothing is runnable yet, so Run and Debug show disabled, as they do for a file that
                // cannot run. The run widget draws its icons as strokes.
                .child(run_widget_button("run", run::RUN, model.gradient, theme, |b| {
                    b.stroke(run_color).disabled(true).unported().help(not_runnable_tooltip("Run", cx))
                }))
                .child(run_widget_button("debug", run::DEBUG, model.gradient, theme, |b| {
                    b.stroke(run_color).disabled(true).unported().help(not_runnable_tooltip("Debug", cx))
                }))
                .child(clickable(
                    // `MoreRunToolbarActions`.
                    run_widget_button("run-more", general::MORE_VERTICAL, model.gradient, theme, |b| {
                        b.stroke(icon_color).help(HelpTooltip::new(bundle("IdeBundle", "inline.actions.more.actions.text", &[], cx)))
                    }),
                    ToolbarWidget::RunMore,
                    &on_click,
                ))
                // `InactiveStopActionPlaceholder`: an empty button as large as Stop, so the widget does
                // not change width when something starts.
                .child(cell(
                    run_widget::button_insets(theme),
                    div().w(run_widget::button_size(theme).width).h(run_widget::button_size(theme).height),
                )),
        )
        .child(clickable(
            main_toolbar_button("search-everywhere", general::SEARCH_20, model.gradient, theme, search_everywhere_tooltip(cx)),
            ToolbarWidget::SearchEverywhere,
            &on_click,
        ))
        .child(clickable(
            main_toolbar_button(
                "settings",
                general::SETTINGS_20,
                model.gradient,
                theme,
                HelpTooltip::new(bundle("ActionsBundle", "group.SettingsEntryPoint.text", &[], cx)),
            ),
            ToolbarWidget::Settings,
            &on_click,
        ))
        .children(update);
    header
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
        .children(menu)
        .child(div().w(room.right).flex_none())
        .children(controls)
}

/// The toolbar's part without widgets, which moves the window: at both sides of the selected file's.
fn empty_middle(texts: &CompressedTexts) -> Div {
    let Some((_, x)) = texts.file else { return window_header::drag_area().h_full() };
    let file = (x - texts.left_width) as f32;
    let side = || window_header::drag_area().absolute().top_0().bottom_0();
    let after = px(file + texts.middle_width as f32);
    div().relative().h_full().child(side().left_0().w(px(file))).child(side().left(after).right_0())
}

/// The repository's widget (`GitBranchToolbarComboButton`), with its description as the tooltip.
fn branch_widget(
    model: &MainToolbarModel,
    texts: &CompressedTexts,
    on_click: &WidgetClick,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (branch, text) = (model.branch.as_ref()?, texts.branch.clone()?);
    let theme = cx.theme();
    let icon = header_icon(branch.icon, theme).into_any_element();
    let combo = combo("vcs-widget", model.combo_state(ToolbarWidget::Vcs, theme), theme, Some(icon), text, window, cx);
    let combo = match branch.tooltip.clone() {
        Some(tooltip) => HelpTooltip::new(tooltip).install_on(combo, "vcs-widget-tooltip", window, cx),
        None => combo,
    };
    Some(clickable(cell(main_toolbar::icon_insets(cx.theme()), combo), ToolbarWidget::Vcs, on_click).into_any_element())
}

/// The selected file's widget, where the toolbar's layout puts it. A middle click or a click with Shift
/// (`UIUtil.isCloseClick`) closes the file.
fn file_widget(
    model: &MainToolbarModel,
    texts: &CompressedTexts,
    on_click: &WidgetClick,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (file, (text, x)) = (model.file.as_ref()?, texts.file.clone()?);
    let theme = cx.theme();
    let icon = header_icon(file.icon.clone(), theme);
    let foreground = main_toolbar::foreground(theme);
    let combo = combo("file-widget", model.combo_state(ToolbarWidget::File, theme), theme, Some(icon.into_any_element()), text, window, cx)
        .text_color(file.color.unwrap_or(foreground));
    let close = on_click.clone();
    let combo =
        combo.on_mouse_up(MouseButton::Middle, move |_, window, cx| close(ToolbarWidget::CloseFile, Default::default(), window, cx));
    let combo = HelpTooltip::new(file.tooltip.clone()).install_on(combo, "file-widget-tooltip", window, cx);
    let widget = clickable(cell(main_toolbar::icon_insets(cx.theme()), combo), ToolbarWidget::File, on_click);
    Some(div().absolute().top_0().bottom_0().left(px(x as f32)).flex().items_center().child(widget).into_any_element())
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

/// The texts the combo widgets show once the toolbar is fitted to the window.
struct CompressedTexts {
    project: ComboText,
    branch: Option<ComboText>,
    /// The selected file's, and where its widget starts in the toolbar.
    file: Option<(ComboText, i32)>,
    left_width: i32,
    middle_width: i32,
    run_configuration: SharedString,
    /// The run configuration's text width, as the selector measures it (fractional metrics), and the room its toolbar gives it.
    run_configuration_width: (i32, i32),
}

/// A combo widget's text as it shows, and the room it has.
#[derive(Clone)]
struct ComboText {
    text: SharedString,
    room: i32,
}

/// How wide the toolbar's combo widgets and buttons are.
struct ToolbarWidths {
    /// The texts of the combo widgets, and their widths without them. The last is the run configuration selector.
    combos: Vec<(String, i32)>,
    preferred: Vec<i32>,
    minimum: Vec<i32>,
    run_buttons: i32,
    icon_buttons: i32,
}

impl ToolbarWidths {
    fn new(model: &MainToolbarModel, window: &Window, cx: &App) -> Self {
        const ICON_TEXT_GAP: i32 = 6;
        const BEFORE_CHEVRON_GAP: i32 = 2;
        const CHEVRON: i32 = 16;
        let theme = cx.theme();
        let measures = TextMeasures::new(window, cx);
        let (measure, fractional, integer) =
            (|text: &str| measures.toolbar(text), |text: &str| measures.selector(text), |text: &str| measures.selector_integer(text));
        let px_i = |p: Pixels| f32::from(p) as i32;
        let icon_insets = main_toolbar::icon_insets(theme);
        let margin = main_toolbar::dropdown::border_insets(theme);
        let run_insets = run_widget::button_insets(theme);
        let run_margin = run_widget::selector_margins(theme);
        let combo_frame = px_i(icon_insets.left + icon_insets.right + margin.left + margin.right) + BEFORE_CHEVRON_GAP + CHEVRON;
        // The selector's icon is `ActionButtonWithText.getFallbackIcon`, `EmptyIcon.ICON_0`: no width,
        // but the label layout still puts `iconTextSpace` (`gapAfterLeftIcons`) before the text.
        let selector_frame = px_i(run_insets.left + run_insets.right + run_margin.left + run_margin.right)
            + SELECTOR_ICON_TEXT_GAP
            + BEFORE_CHEVRON_GAP
            + CHEVRON;

        // (text, width without the text)
        let mut combos: Vec<(String, i32)> =
            vec![(model.project_name.to_string(), combo_frame + main_toolbar::icon_size(theme) + ICON_TEXT_GAP)];
        if let Some(branch) = &model.branch {
            combos.push((branch.text.to_string(), combo_frame + 16 + ICON_TEXT_GAP));
        }
        if let Some(file) = &model.file {
            combos.push((file.text.to_string(), combo_frame + 16 + ICON_TEXT_GAP));
        }
        combos.push(("Current File".to_string(), selector_frame));
        let selector = combos.len() - 1;

        // The selector (`RedesignedRunConfigurationSelectorButton`) wants its text's fractional width;
        // its minimum (`getMinimumSize`) keeps 5 characters and the ellipsis, by the component's
        // integer metrics. The combo widgets keep 4 and "..." (`computeTextComponentMinimumSize`).
        let preferred: Vec<i32> = combos
            .iter()
            .enumerate()
            .map(|(i, (text, frame))| frame + if i == selector { fractional(text) } else { measure(text) })
            .collect();
        let minimum: Vec<i32> = combos
            .iter()
            .enumerate()
            .zip(&preferred)
            .map(|((i, (text, frame)), pref)| {
                if i == selector {
                    if text.chars().count() <= SELECTOR_MIN_LENGTH {
                        return *pref;
                    }
                    let kept: String = text.chars().take(SELECTOR_MIN_LENGTH).collect();
                    return pref - (integer(text) - integer(&format!("{kept}{ELLIPSIS}")));
                }
                if text.chars().count() <= CUT_MIN_LENGTH { *pref } else { frame + measure(&cut_prefix(text)) }
            })
            .collect();
        let run_buttons = 4 * px_i(run_widget::button_size(theme).width + run_insets.left + run_insets.right);
        let icon_buttons = 2 * px_i(main_toolbar::button_size(theme) + icon_insets.left + icon_insets.right)
            + crate::app_update::popup::button_width(window, cx).unwrap_or_default() as i32;
        Self { combos, preferred, minimum, run_buttons, icon_buttons }
    }

    /// What the widgets that can't be cut take, and those that can.
    fn fixed(&self) -> (i32, Vec<usize>) {
        let (resizable, others): (Vec<usize>, Vec<usize>) = (0..self.combos.len()).partition(|&i| self.minimum[i] < self.preferred[i]);
        let inset = f32::from(run_widget::TOOLBAR_RIGHT_INSET) as i32;
        (self.run_buttons + inset + self.icon_buttons + others.iter().map(|&i| self.preferred[i]).sum::<i32>(), resizable)
    }

    /// The preferred width of all its toolbars.
    fn total(&self) -> i32 {
        let (fixed, resizable) = self.fixed();
        fixed + resizable.iter().map(|&i| self.preferred[i]).sum::<i32>()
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
fn compressed_texts(model: &MainToolbarModel, width: Pixels, window: &Window, cx: &App) -> CompressedTexts {
    let measures = TextMeasures::new(window, cx);
    let (measure, fractional) = (|text: &str| measures.toolbar(text), |text: &str| measures.selector(text));
    let widths = ToolbarWidths::new(model, window, cx);
    let (fixed, resizable) = widths.fixed();
    let ToolbarWidths { combos, preferred, minimum, run_buttons, icon_buttons } = widths;
    let selector = combos.len() - 1;
    let toolbar_width = f32::from(width) as i32 - 4 * LAYOUT_GAP;
    let shared = distribute(toolbar_width - fixed, &resizable.iter().map(|&i| (minimum[i], preferred[i])).collect::<Vec<_>>());
    let mut widths = preferred;
    for (width, &i) in shared.into_iter().zip(&resizable) {
        widths[i] = width;
    }

    let shown = |i: usize| {
        let (text, frame) = &combos[i];
        ComboText { text: cut_text(text, widths[i] - frame, &measure).into(), room: widths[i] - frame }
    };
    // `layout`'s room for the text leaves out the arrow and its button rect, but not the gap before the arrow.
    let (name, frame) = &combos[selector];
    let run_configuration: SharedString = match resizable.contains(&selector) {
        true => trim_run_configuration_name(name, widths[selector] - (frame - TEXT_ARROW_SPACE), &fractional).into(),
        false => name.clone().into(),
    };
    let run_configuration_width = (fractional(&run_configuration), widths[selector] - frame);
    let left = 1 + usize::from(model.branch.is_some());
    let left_width = widths[..left].iter().sum();
    let file = model.file.as_ref().map(|_| {
        let right_width = widths[selector] + run_buttons + f32::from(run_widget::TOOLBAR_RIGHT_INSET) as i32 + icon_buttons;
        let toolbars = (left_width, widths[left], right_width);
        (shown(left), middle_start(toolbar_width + 4 * LAYOUT_GAP, toolbars))
    });
    let middle_width = if model.file.is_some() { widths[left] } else { 0 };
    let branch = model.branch.as_ref().map(|_| shown(1));
    CompressedTexts { project: shown(0), branch, file, left_width, middle_width, run_configuration, run_configuration_width }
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

/// `DefaultCutStrategy.MIN_TEXT_LENGTH`.
const CUT_MIN_LENGTH: usize = 4;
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

fn cut_prefix(text: &str) -> String {
    format!("{}...", text.chars().take(CUT_MIN_LENGTH).collect::<String>())
}

/// `DefaultCutStrategy.calcShownText`: drop characters from the end until the text and "..." fit,
/// keeping at least four.
fn cut_text(text: &str, max_width: i32, measure: &impl Fn(&str) -> i32) -> String {
    if measure(text) <= max_width {
        return text.to_owned();
    }
    let mut chars: Vec<char> = text.chars().collect();
    loop {
        if chars.len() <= CUT_MIN_LENGTH {
            break;
        }
        chars.pop();
        let candidate: String = chars.iter().collect();
        if measure(&format!("{candidate}...")) <= max_width {
            break;
        }
    }
    format!("{}...", chars.iter().collect::<String>())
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

/// A main toolbar combo widget (`ToolbarComboButton` with `ToolbarComboButtonUI`). Its border is
/// `MainToolbar.Icon.insets`: `MyActionToolbarImpl` zeroes a copy's sides, but `JBEmptyBorder`
/// reads the theme value again, so the sides stay. Inside, the margin is
/// `MainToolbar.Dropdown.margin`, then the left icon, the text `iconTextGap` (6) after it and the
/// chevron `BEFORE_CHEVRON_GAP` (2) after the text.
fn combo_cell(
    id: &'static str,
    state: ComboState,
    theme: &Theme,
    left_icon: Option<AnyElement>,
    text: ComboText,
    window: &Window,
    cx: &App,
) -> Div {
    cell(main_toolbar::icon_insets(theme), combo(id, state, theme, left_icon, text, window, cx))
}

fn combo(
    id: &'static str,
    state: ComboState,
    theme: &Theme,
    left_icon: Option<AnyElement>,
    text: ComboText,
    window: &Window,
    cx: &App,
) -> Stateful<Div> {
    const ICON_TEXT_GAP: f32 = 6.;
    let margin = main_toolbar::dropdown::border_insets(theme);
    // The widget has no look of its own while pressed.
    let colors = (state.background, state.background);
    let mut combo = dropdown(id, theme, colors, margin, main_toolbar::button_size(theme));
    if state.popup {
        combo = combo.bg(state.background);
    }
    if let Some(left_icon) = left_icon {
        combo = combo.child(left_icon).child(div().w(px(ICON_TEXT_GAP)).flex_none());
    }
    with_chevron(combo, text, window, cx)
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
fn run_configuration_selector(gradient: bool, theme: &Theme, text: SharedString, (text_width, room): (i32, i32), cx: &App) -> Div {
    const BEFORE_CHEVRON_GAP: f32 = TEXT_ARROW_SPACE as f32;
    let height = run_widget::button_size(theme).height;
    let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, run_widget::selector_font_size(theme), FontWeight::NORMAL, cx);
    let baseline = metrics.label_baseline(0, f32::from(height) as i32);
    // `RunWidgetButtonLook.getStateBackground`.
    let colors = (main_toolbar::icon_hover_background(theme, gradient), main_toolbar::icon_pressed_background(theme, gradient));
    let combo = dropdown("run-configuration", theme, colors, run_widget::selector_margins(theme), height)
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

fn with_chevron(combo: Stateful<Div>, ComboText { text, room }: ComboText, window: &Window, cx: &App) -> Stateful<Div> {
    const BEFORE_CHEVRON_GAP: f32 = 2.;
    let theme = cx.theme();
    let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), main_toolbar::font_size(theme));
    let (height, insets) = (main_toolbar::button_size(theme), main_toolbar::icon_insets(theme));
    // `AbstractToolbarComboUI.drawText`: the text in the middle of its room, measured by the graphics, which has integer
    // metrics. The baseline is a label's in the whole component.
    let width = px(room as f32);
    let drawn = jolt_ui::text_metrics::integer_string_width(&text, &font, size, window);
    let x = ((width - drawn) / 2.).max(px(0.)).floor();
    let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx);
    let baseline = metrics.label_baseline(0, f32::from(height + insets.top + insets.bottom) as i32) - f32::from(insets.top) as i32;
    let text =
        div().absolute().left(x).top(metrics.top_for_baseline(baseline)).line_height(metrics.line_height()).whitespace_nowrap().child(text);
    combo
        .child(div().relative().flex_none().w(width).h(height).child(text))
        .child(div().w(px(BEFORE_CHEVRON_GAP)).flex_none())
        .child(icon(general::CHEVRON_DOWN))
}

/// The inner area of a combo widget: rounded hover background, `margin` padding. Clicks on it do
/// not drag the window.
fn dropdown(
    id: &'static str,
    theme: &Theme,
    (hover, pressed): (gpui::Hsla, gpui::Hsla),
    margin: Edges<Pixels>,
    height: Pixels,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(height)
        .flex()
        .flex_none()
        .items_center()
        .pl(margin.left)
        .pr(margin.right)
        .rounded(main_toolbar::dropdown::radius(theme))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(pressed))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        .size(run_widget::button_size(theme).height)
        .radius(main_toolbar::button_radius(theme))
        .hover_background(main_toolbar::icon_hover_background(theme, gradient))
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient));
    cell(run_widget::button_insets(theme), configure(button))
}

/// A main toolbar button (`MyActionToolbarImpl`): the toolbar's minimum button size inside
/// `MainToolbar.Icon.insets`, with the toolbar's icon size (`HeaderToolbarButtonLook`).
fn main_toolbar_button(id: &'static str, path: &'static str, gradient: bool, theme: &Theme, help: HelpTooltip) -> Div {
    let icon_size = main_toolbar::icon_size(theme);
    let button = ActionButton::new(id, jolt_ui::icon_of_size(path, icon_size))
        .dark_icon(is_dark_on_light(theme))
        .help(help)
        .size(main_toolbar::button_size(theme))
        .icon_size(px(icon_size as f32))
        .radius(main_toolbar::button_radius(theme))
        .hover_background(main_toolbar::icon_hover_background(theme, gradient))
        .pressed_background(main_toolbar::icon_pressed_background(theme, gradient));
    cell(main_toolbar::icon_insets(theme), button)
}

/// The project icon (`AvatarUtils.generateColoredAvatar`): a square with corners of 0.4 of its
/// size, a diagonal gradient from the bottom left (the palette's end color) to the top right (its
/// start color), and the initials in white monospace at 13/20 of the size.
pub(crate) fn project_avatar(name: &str, color: usize, size: i32, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let start = theme.color_or(&format!("RecentProject.Color{color}.Avatar.Start"), 0xCE443C);
    let end = theme.color_or(&format!("RecentProject.Color{color}.Avatar.End"), 0xE77E41);
    let size = size as f32;
    // `AvatarUtils.generateColoredAvatar`: JetBrains Mono at 13/20 of the size (`getNewUiFont`),
    // with fractional metrics (`applyQualityRenderingHints`), placed by
    // `UIUtil.drawCenteredString`: its width less a pixel centered, the baseline two fifths of the
    // ascent below the middle, each halved as an integer. `getNewUiFont` asks for
    // `WEIGHT_DEMIBOLD`, but a Java `Font` is bold only from `WEIGHT_BOLD`, so the regular face
    // draws it.
    let font_size = px((13. * size / 20.).floor());
    // Drawn into the avatar's image (a `BufferedImage`), so without the font smoothing of text on
    // screen.
    let font = jolt_ui::fonts::image_text_font(gpui::Font {
        weight: FontWeight::NORMAL,
        ..jolt_ui::fonts::fractional_ui_font(&theme.editor_font_family)
    });
    let metrics = jolt_ui::FontMetrics::new(&theme.editor_font_family, font_size, FontWeight::NORMAL, cx);
    let text = initials(name);
    let text_width = f32::from(jolt_ui::text_metrics::fractional_string_width(&text, &font, font_size, window)) as i32 - 1;
    let x = ((size as i32 - text_width) / 2).max(0);
    let baseline = (size as i32 / 2 + metrics.ascent * 2 / 5).max(0);
    div()
        .size(px(size))
        .flex_none()
        .relative()
        .rounded(px(size * 0.4 / 2.))
        .bg(jolt_ui::java2d::gradient_paint((size, size), (0., size), end, (size, 0.), start))
        .child(
            div()
                .absolute()
                .left(px(x as f32))
                .top(metrics.top_for_baseline(baseline))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(gpui::white())
                .font(font)
                .text_size(font_size)
                .child(text),
        )
}

/// Port of `AvatarUtils.initials`: two camel-case initials (`MyProject` is `MP`), else the first
/// letters of the first and last words split on spaces, commas, dashes, underscores or dots
/// (`intellij-community` is `IC`), else the single initial (`jolt` is `J`).
fn initials(text: &str) -> String {
    let filtered = text.trim();
    let camel_case = from_camel_case(text);
    if camel_case.chars().count() == 2 {
        return camel_case;
    }
    let delimiters: [&[char]; 6] = [&[' '], &[','], &['-'], &['_'], &['.'], &['`', '\'', '"']];
    let words = delimiters.iter().find_map(|delimiters| split_at_least_two_non_empty(filtered, delimiters));
    match words {
        Some(words) => {
            let first = words.first().and_then(|w| w.chars().next());
            let last = words.last().and_then(|w| w.chars().next());
            first.into_iter().chain(last).collect::<String>().to_uppercase()
        }
        None => camel_case,
    }
}

fn split_at_least_two_non_empty(text: &str, delimiters: &[char]) -> Option<Vec<String>> {
    let words: Vec<String> = text
        .split(delimiters)
        .map(|word| word.chars().filter(|c| c.is_alphanumeric()).collect::<String>())
        .filter(|word| !word.is_empty())
        .collect();
    (words.len() >= 2).then_some(words)
}

/// `generateFromCamelCase`: from the first letter, the run of letters and digits, keeping the
/// first character and the upper-case ones, at most two.
fn from_camel_case(text: &str) -> String {
    text.chars()
        .skip_while(|c| !c.is_alphabetic())
        .take_while(|c| c.is_alphanumeric())
        .enumerate()
        .filter(|(index, c)| *index == 0 || c.is_uppercase())
        .map(|(_, c)| c)
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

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
    fn initials_follow_avatar_utils() {
        assert_eq!(initials("jolt"), "J");
        assert_eq!(initials("MyProject"), "MP");
        assert_eq!(initials("intellij-community"), "IC");
        assert_eq!(initials("John-Smith-Harris"), "JH");
        assert_eq!(initials("My-Project"), "MP");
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
    fn cut_keeps_four_characters() {
        let measure = |text: &str| text.chars().count() as i32 * 10;
        assert_eq!(cut_text("master", 100, &measure), "master");
        assert_eq!(cut_text("master", 50, &measure), "mast...");
        assert_eq!(cut_text("Current File", 90, &measure), "Curren...");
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
        let dir = std::env::temp_dir().join(format!("jolt-color-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".idea")).unwrap();
        let workspace = |index: &str| {
            format!(
                "<project version=\"4\">\n  <component name=\"ProjectColorInfo\">{{\n  &quot;associatedIndex&quot;: {index},\n  &quot;fromUser&quot;: false\n}}</component>\n</project>\n"
            )
        };
        std::fs::write(dir.join(".idea/workspace.xml"), workspace("2")).unwrap();
        assert_eq!(stored_color_index(&dir), Some(2));
        std::fs::write(dir.join(".idea/workspace.xml"), workspace("-1")).unwrap();
        assert_eq!(stored_color_index(&dir), None);
        std::fs::write(dir.join(".idea/workspace.xml"), workspace("9")).unwrap();
        assert_eq!(stored_color_index(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(stored_color_index(&dir), None);
    }
}
