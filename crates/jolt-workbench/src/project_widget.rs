// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/headertoolbar/ProjectToolbarWidgetAction.kt
// - platform/platform-api/src/com/intellij/openapi/ui/popup/util/PopupUtil.java (configListRendererFlexibleHeight)
// - platform/util/src/com/intellij/openapi/util/io/FileUtil.java (getLocationRelativeToUserHome)

//! The project widget's popup (`ProjectToolbarWidgetAction.createPopup`): the project widget's
//! actions, then the open projects and the recent ones, each a row of its icon, name, path and
//! branch (`ProjectWidgetRenderer`).

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{App, AppContext as _, Bounds, FontWeight, IntoElement, ParentElement, Pixels, Point, SharedString, Styled, Window, div, px};
use jolt_ui::list_popup::{CustomRow, ListEntry, ListItem, ListPopup, PopupWindow};
use jolt_ui::popup_menu::{ActionGroups, MenuEntry};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics, icon};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::main_toolbar::{ToolbarSubject, ToolbarWidget};
use crate::project_sidebar;

/// `MAX_RECENT_COUNT`.
const MAX_RECENT_COUNT: usize = 100;
/// The project icon's size (`ide.project.icon.size`) and its gap (`rowGaps.copy(right = 8)`).
const PROJECT_ICON_SIZE: f32 = 20.;
const PROJECT_ICON_GAP: f32 = 8.;
/// `rowGaps`: 2 above and below each label.
const ROW_GAP: f32 = 2.;
/// The row's border (`JBUI.Borders.empty(6, 0)`).
const ROW_BORDER_Y: f32 = 6.;
/// The branch label's icon (`AllIcons.Vcs.Branch`) and `JLabel`'s icon-text gap.
const BRANCH_ICON_SIZE: f32 = 16.;
const ICON_TEXT_GAP: f32 = 4.;

/// A project row's id prefix; the rest is its path.
const PROJECT_ROW: &str = "project:";

/// A project the popup lists.
struct Project {
    path: MachinePathBuf,
    name: String,
    branch: Option<String>,
    opened: bool,
}

/// The popup of one of the toolbar's or the list's widgets that are about projects, at `bounds`; none for another one.
pub(crate) fn open_popup(widget: ToolbarWidget, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Option<PopupWindow> {
    let place = match widget {
        // `ProjectToolbarWidgetAction`'s popup under its widget, their contents lined up (`showUnderneathOf` with the combo's
        // alignment).
        ToolbarWidget::Project => gpui::point(bounds.left() + crate::main_toolbar::popup_x_offset(cx.theme()), bounds.bottom()),
        // The button of the folded list.
        ToolbarWidget::AllProjects => project_sidebar::beside(bounds),
        ToolbarWidget::AddProject => {
            let origin = project_sidebar::popup_origin(bounds, window, cx);
            let entries = jolt_ui::list_popup::from_menu(project_sidebar::add_menu());
            let chosen = |id: SharedString, cx: &mut App| project_sidebar::add_chosen(&id, cx);
            return Some(PopupWindow::open(None, entries, jolt_ui::list_popup::ListStyle::actions(), origin, window, chosen, cx));
        }
        _ => return None,
    };
    let origin = window.bounds().origin + place;
    let listed = match widget {
        ToolbarWidget::AllProjects => Listed::All,
        _ => Listed::OfWidget,
    };
    Some(open_projects(origin, listed, window, cx))
}

/// What a popup with projects has.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Listed {
    /// What IntelliJ's has: the ways to open one, the open projects and the recent ones.
    OfWidget,
    /// The open projects and the recent ones, under a field that finds them.
    All,
}

/// The popup with the projects at `origin` on the screen.
pub(crate) fn open_projects(origin: Point<Pixels>, listed: Listed, window: &mut Window, cx: &mut App) -> PopupWindow {
    let open = crate::open_project_folders(cx);
    let entries = match listed {
        Listed::OfWidget => entries(&open, window, cx),
        Listed::All => project_entries(&open, window, cx),
    };
    let frame = window.window_handle();
    let chosen = move |id: Option<SharedString>, cx: &mut App| {
        let Some(id) = id else { return };
        if id.as_ref() == "OpenFile" {
            crate::open_project_with_chooser(cx);
        } else if let Some(path) = id.strip_prefix(PROJECT_ROW) {
            crate::reopen_project(MachinePathBuf::from(path), frame, cx);
        }
    };
    let popup = cx.new(|cx| {
        let popup = ListPopup::new(None, entries, cx);
        if listed == Listed::All { popup.searchable(project_sidebar::SEARCH_TEXT, cx) } else { popup.with_speed_search() }
    });
    PopupWindow::open_popup(popup, origin, window, chosen, cx)
}

/// The color of the project at `path`, 1 to 9, as its toolbar has it: a worktree has that of the repository's own folder.
pub(crate) fn color_of(path: &MachinePath) -> usize {
    let main = crate::git::main_of(path);
    let path = main.as_deref().unwrap_or(path);
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    crate::main_toolbar::MainToolbarModel {
        project_name: name.into(),
        branch: None,
        server: None,
        branch_place: Default::default(),
        file: None,
        gradient: false,
        subject: ToolbarSubject::Project,
        popup: None,
        stored_color: crate::main_toolbar::stored_color_index(path),
    }
    .color_index()
}

impl Project {
    fn at(path: MachinePathBuf, open: &[MachinePathBuf], branches: &HashMap<MachinePathBuf, String>) -> Self {
        Self {
            name: path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            branch: branches.get(&path).cloned(),
            opened: open.contains(&path),
            path,
        }
    }
}

/// The popup's entries: `ProjectWidget.Actions` (Open), then the open projects and the recent
/// ones under their captions (`addProjectSwitchingActions`). `open` are the open projects' roots.
fn entries(open: &[MachinePathBuf], window: &Window, cx: &mut App) -> Vec<ListEntry> {
    let mut actions = ActionGroups::entries("ProjectWidget.Actions", cx);
    for entry in &mut actions {
        if let MenuEntry::Item(item) = entry {
            // `OpenFileAction`; the other actions are not ported yet.
            item.set_enabled(item.id.as_ref() == "OpenFile");
            item.unported = item.id.as_ref() != "OpenFile";
        }
    }
    let mut entries = jolt_ui::list_popup::from_menu(actions);
    entries.extend(project_entries(open, window, cx));
    entries
}

/// The open projects and the recent ones under their captions.
fn project_entries(open: &[MachinePathBuf], window: &Window, cx: &mut App) -> Vec<ListEntry> {
    let mut entries = Vec::new();
    // `RecentProjectListActionProvider.getActions`: the recent paths, the open projects among them.
    let mut paths: Vec<MachinePathBuf> =
        jolt_settings::recent_projects::recent_projects().into_iter().map(|project| project.path).collect();
    for root in open {
        if !paths.contains(root) {
            paths.insert(0, root.clone());
        }
    }
    paths.truncate(MAX_RECENT_COUNT);
    let branches = crate::project_branches::for_popup(paths.clone(), cx);
    let projects: Vec<Project> = paths.into_iter().map(|path| Project::at(path, open, &branches)).collect();
    for (opened, caption) in [(true, "Open Projects"), (false, "Recent Projects")] {
        let group: Vec<&Project> = projects.iter().filter(|project| project.opened == opened).collect();
        if group.is_empty() {
            continue;
        }
        entries.push(ListEntry::Header(caption.into()));
        entries.extend(group.into_iter().map(|project| project_row(project, window, cx)));
    }
    entries
}

/// The user's home on the machine of a path, where `~` stands for it (`FileUtil.getLocationRelativeToUserHome`): in Windows only for
/// those who have set `HOME`, as `~` means nothing to its programs.
pub(crate) fn shown_home(path: &MachinePath) -> Option<MachinePathBuf> {
    match path.machine() {
        Machine::Local => std::env::var_os("HOME").map(Into::into),
        server => jolt_util::home::on(&server).filter(|home| home.display().to_string().starts_with('/')),
    }
}

/// `FileUtil.getLocationRelativeToUserHome`: the path with the home folder as `~`.
pub(crate) fn path_to_display(path: &MachinePath) -> String {
    let home = shown_home(path);
    match home.as_deref().and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// `ProjectWidgetRenderer.createRecentProjectPane`: the project's icon at the top, then its name,
/// its path and its branch in the medium font and the info color, each label 2 from the next, in
/// the selectable panel's insets (`configListRendererFlexibleHeight`).
fn project_row(project: &Project, window: &Window, cx: &App) -> ListEntry {
    let theme = cx.theme();
    let label = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
    // `JBFont.smallOrNewUiMedium`: the label font a point smaller.
    let medium_size = theme.ui_font_size - px(1.);
    let medium = FontMetrics::new(&theme.ui_font_family, medium_size, FontWeight::NORMAL, cx);
    let inner = theme.insets("Popup.Selection.innerInsets", jolt_ui::Insets::new(0, 8, 0, 8));
    let left_right = theme.px("Popup.Selection.leftRightInset", 8);
    let (left, right) = (f32::from(left_right) + f32::from(inner.left), f32::from(left_right) + f32::from(inner.right));
    let name_height = label.height as f32 + 2. * ROW_GAP;
    let path_height = medium.height as f32 + 2. * ROW_GAP;
    let branch_height = project.branch.as_ref().map_or(0., |_| (medium.height as f32).max(BRANCH_ICON_SIZE) + 2. * ROW_GAP);
    let height = f32::from(inner.top) + ROW_BORDER_Y + name_height + path_height + branch_height + ROW_BORDER_Y + f32::from(inner.bottom);
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let path = path_to_display(&project.path);
    let text_widths = [
        f32::from(java_string_width(&project.name, &font, theme.ui_font_size, window)),
        f32::from(java_string_width(&path, &font, medium_size, window)),
        project
            .branch
            .as_ref()
            .map_or(0., |branch| BRANCH_ICON_SIZE + ICON_TEXT_GAP + f32::from(java_string_width(branch, &font, medium_size, window))),
    ];
    let width = left + PROJECT_ICON_SIZE + PROJECT_ICON_GAP + text_widths.into_iter().fold(0., f32::max) + right;
    let color = color_of(&project.path);
    let (name, branch) = (SharedString::from(project.name.clone()), project.branch.clone().map(SharedString::from));
    let path: SharedString = path.into();
    let render = move |selected: bool, _: &mut Window, cx: &mut App| {
        let theme = cx.theme();
        let label = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let medium = FontMetrics::new(&theme.ui_font_family, medium_size, FontWeight::NORMAL, cx);
        let name_color =
            if selected { theme.color_or("List.selectionForeground", 0xD1D3D9) } else { theme.color_or("List.foreground", 0xD1D3D9) };
        let info = theme.color_or("Label.infoForeground", 0x868A91);
        let top = f32::from(inner.top) + ROW_BORDER_Y;
        let text_x = left + PROJECT_ICON_SIZE + PROJECT_ICON_GAP;
        let line = |text: SharedString, y: f32, metrics: &FontMetrics, size: gpui::Pixels, color: gpui::Hsla| {
            div()
                .absolute()
                .top(px(y) + metrics.top_for_baseline(metrics.ascent))
                .line_height(metrics.line_height())
                .text_size(size)
                .whitespace_nowrap()
                .text_color(color)
                .child(text)
        };
        // Each label's row: its top gap, the label, its bottom gap.
        let path_row = top + name_height;
        let branch_row = path_row + path_height;
        div()
            .relative()
            .size_full()
            .child(div().absolute().left(px(left)).top(px(top + ROW_GAP)).child(crate::main_toolbar::project_avatar(
                &name,
                color,
                PROJECT_ICON_SIZE as i32,
                theme,
            )))
            .child(line(name.clone(), top + ROW_GAP, &label, theme.ui_font_size, name_color).left(px(text_x)))
            .child(line(path.clone(), path_row + ROW_GAP, &medium, medium_size, info).left(px(text_x)))
            .when_some(branch.clone(), |row, branch| {
                // `IconUtil.colorize(AllIcons.Vcs.Branch, infoForeground)` (an outline icon, so its
                // strokes take the color), the text after it. `SwingUtilities.layoutCompoundLabel`
                // centers each on the other by halves, in whole pixels: the text sits
                // `icon / 2 - text / 2` below the icon's top, the pair centered in the label.
                let (icon_height, text_height) = (BRANCH_ICON_SIZE as i32, medium.height);
                let text_offset = icon_height / 2 - text_height / 2;
                let top = text_offset.min(0);
                let bottom = icon_height.max(text_offset + text_height);
                let shift = ((icon_height.max(text_height)) - (bottom - top)) / 2 - top;
                let icon_y = branch_row + ROW_GAP + shift as f32;
                let text_y = branch_row + ROW_GAP + (shift + text_offset) as f32;
                row.child(div().absolute().left(px(text_x)).top(px(icon_y)).child(icon("expui/general/vcs.svg").stroke(info)))
                    .child(line(branch, text_y, &medium, medium_size, info).left(px(text_x + BRANCH_ICON_SIZE + ICON_TEXT_GAP)))
            })
            .into_any_element()
    };
    ListEntry::Item(ListItem {
        custom: Some(CustomRow {
            height,
            width,
            // `ListPluginComponent.SELECTION_COLOR`.
            selection: Some(theme.color_or("Plugins.lightSelectionBackground", 0x464A4D)),
            inset: None,
            background: None,
            render: std::rc::Rc::new(render),
        }),
        // `ProjectWidgetSpeedsearchFilter`: the name and the path as it shows. A project here has no provider's path.
        indexed: Some(format!("{} {}", project.name, path_to_display(&project.path)).into()),
        ..ListItem::new(format!("{PROJECT_ROW}{}", project.path.display()), project.name.clone())
    })
}
