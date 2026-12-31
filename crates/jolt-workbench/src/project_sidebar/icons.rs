//! The folded list: the projects' icons.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use jolt_ui::current_theme::{main_toolbar as toolbar_theme, tool_window::stripe, tree};
use jolt_ui::help_tooltip::{Alignment, HelpTooltip};
use jolt_ui::icons::{general, nodes};
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::press::Releases;
use jolt_ui::row_dragging::{self, RowDragging, RowOwner};
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::{ActiveTheme as _, DropPlace, Theme, icon};
use jolt_util::machine_path::MachinePathBuf;

use super::listing::{Item, name_of};
use super::servers::{machine_icon, trouble_dot};
use super::{ADD_TEXT, BRANCH, KEY_CONTEXT, ProjectSidebar, SEARCH_TEXT, SidebarFrame, bar_button, card, pointed_at, toggle_text};
use crate::groups::GroupId;
use crate::main_toolbar::{ToolbarWidget, closed_avatar, project_avatar};
use crate::scratches;

/// A project in the folded list.
const CELL: (f32, f32) = (36., 34.);
const CELL_ICON: i32 = 24;

/// The line over what is in an open group, which has the arrow that collapses it.
const HEAD: f32 = 18.;
/// Around the frame of an open group, above and below it and to that of the one that it is in.
const FRAME_SPACE: f32 = 2.;
/// The frame's arc, `2 * 8`.
const FRAME_RADIUS: f32 = 8.;
/// The widest that the frames of groups in groups can get, so that a project's icon has room in the innermost.
const MOST_FRAMES: usize = 4;

/// A project's place. That of an open menu looks as if hovered.
fn cell(id: (&'static str, usize), size: (f32, f32), in_front: bool, has_menu: bool, theme: &Theme) -> gpui::Stateful<Div> {
    let hover = tree::hover_background(theme);
    let cell = div().id(ElementId::from(id)).relative().flex_none().w(px(size.0)).h(px(size.1));
    let cell = cell.flex().items_center().justify_center().rounded(toolbar_theme::button_radius(theme));
    if in_front {
        cell.bg(tree::selection_background(theme, true))
    } else {
        cell.when(has_menu, |cell| cell.bg(hover)).hover(move |style| style.bg(hover))
    }
}

/// Around the cell that the keys are at.
fn lead_ring(theme: &Theme) -> impl IntoElement + use<> {
    let radius = toolbar_theme::button_radius(theme);
    jolt_ui::darcula::focus_ring(f32::from(radius) * 2., theme).top_0().left_0().size_full()
}

/// The icon of a project with the sign of a branch at its corner, for a worktree of it.
fn with_branch_sign(avatar: AnyElement, theme: &Theme) -> AnyElement {
    const SIGN: f32 = 15.;
    const ICON: f32 = 12.;
    let sign = div().absolute().right(px(-5.)).bottom(px(-4.)).size(px(SIGN)).flex().items_center().justify_center();
    let sign = sign.rounded(px(5.)).bg(jolt_ui::current_theme::window::background(theme)).child(icon(BRANCH).size(px(ICON)));
    div().relative().child(avatar).child(sign).into_any_element()
}

/// The projects of a collapsed group, up to four: a square for each in its color, or gray if it isn't open. Its outline shows on the
/// window's background and in the frame of another group.
fn tile(squares: impl Iterator<Item = AnyElement>, theme: &Theme) -> AnyElement {
    /// With the outline.
    const PADDING: f32 = 3.;
    const OUTLINE: f32 = 1.;
    let row = |squares: Vec<AnyElement>| div().flex().gap(px(SQUARE_GAP)).children(squares);
    let mut squares = squares.take(4);
    let (first, second) = (squares.by_ref().take(2).collect(), squares.collect());
    let tile = div().size(px(CELL_ICON as f32)).p(px(PADDING - OUTLINE)).rounded(px(6.));
    let tile = tile.border(px(OUTLINE)).border_color(stripe::separator(theme));
    tile.flex().flex_col().gap(px(SQUARE_GAP)).child(row(first)).child(row(second)).into_any_element()
}

const SQUARE: i32 = 8;
const SQUARE_GAP: f32 = 2.;

/// The frames around a cell.
struct Frames {
    /// Of so many open groups, each in the one before.
    depth: usize,
    /// The innermost begins with this cell.
    starts: bool,
    /// So many end with it.
    ends: usize,
}

impl Frames {
    fn cell_width(&self) -> f32 {
        CELL.0 - 2. * self.inset(self.depth.saturating_sub(1))
    }

    /// How far a frame is from the sides of the outermost.
    fn inset(&self, level: usize) -> f32 {
        FRAME_SPACE * level.min(MOST_FRAMES - 1) as f32
    }

    /// The cell with its part of each frame behind it. The parts of a frame are one below the other.
    fn around(&self, cell: impl IntoElement, theme: &Theme) -> Div {
        let first_ending = self.depth - self.ends;
        let frame = |level: usize| {
            let (starts, ends) = (self.starts && level + 1 == self.depth, level >= first_ending);
            let below = if ends { FRAME_SPACE * (level - first_ending + 1) as f32 } else { 0. };
            let part = div().absolute().left(px(self.inset(level))).right(px(self.inset(level)));
            let part = part.top(px(if starts { FRAME_SPACE } else { 0. })).bottom(px(below)).bg(tree::hover_background(theme));
            let part = part.when(starts, |part| part.rounded_t(px(FRAME_RADIUS)));
            part.when(ends, |part| part.rounded_b(px(FRAME_RADIUS)))
        };
        let place = div().relative().flex_none().w(px(CELL.0)).flex().justify_center().children((0..self.depth).map(frame));
        place.pt(px(if self.starts { FRAME_SPACE } else { 0. })).pb(px(FRAME_SPACE * self.ends as f32)).child(cell)
    }
}

impl ProjectSidebar {
    /// The open groups that a cell is in, or that it is the head of.
    fn frames_of(&self, item: &Item) -> Vec<GroupId> {
        let mut groups: Vec<_> =
            self.above(item).into_iter().filter_map(|line| if let Item::Group(id) = line { Some(id) } else { None }).collect();
        groups.extend(if let Item::Group(id) = item { Some(*id).filter(|id| self.is_group_open(*id)) } else { None });
        groups
    }

    fn frames(&self, item: &Item, next: Option<&Item>) -> Frames {
        let (groups, next) = (self.frames_of(item), next.map(|next| self.frames_of(next)).unwrap_or_default());
        Frames {
            depth: groups.len(),
            starts: matches!(item, Item::Group(id) if self.is_group_open(*id)),
            ends: groups.iter().filter(|group| !next.contains(group)).count(),
        }
    }

    /// What it shows: this computer's icon, that of the scratch files and those of the projects.
    pub(super) fn render_rail(&mut self, frame: SidebarFrame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lead = self.focus.is_focused(window).then(|| self.lead(cx)).flatten().filter(|_| window.is_window_active());
        let items = self.cells();
        let front = self.front_cell();
        let place = |at: usize, item: Item, path: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let dot = if let Item::Place(machine) = &item { trouble_dot(machine, cx) } else { None };
            let (in_front, has_menu) = (front.as_ref() == Some(&item), self.menu_item.as_ref() == Some(&item));
            let (is_lead, name, shown) = (lead.as_ref() == Some(&item), self.name_of(&item), item.clone());
            let place = cell(("place", at), CELL, in_front, has_menu, cx.theme())
                .on_click(cx.listener(move |this, _, window, cx| this.open_item(&item, window, cx)))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.show_line_menu(&shown, event.position, window, cx);
                    }),
                )
                .child(div().relative().child(icon(path).size(px(16.))).children(dot))
                .children(is_lead.then(|| lead_ring(cx.theme())));
            HelpTooltip::new(name).location(Alignment::Right).install_on(place, ("place-help", at), window, cx)
        };
        let mut cells = Vec::new();
        for (at, item) in items.iter().enumerate() {
            cells.extend(match item {
                Item::Place(machine) => Some(place(at, item.clone(), machine_icon(machine), window, cx).into_any_element()),
                Item::Scratch => Some(place(at, item.clone(), scratches::PLACE_ICON, window, cx).into_any_element()),
                _ => {
                    let frames = self.frames(item, items.get(at + 1));
                    let cell = self.render_cell(at, item, frames.cell_width(), lead.as_ref() == Some(item), window, cx);
                    cell.map(|cell| frames.around(cell, cx.theme()).into_any_element())
                }
            });
        }
        let list = div()
            .id("projects")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .items_center()
            .children(cells)
            .key_context(KEY_CONTEXT);
        // A press in it leaves the focus where it is.
        let list = Self::with_speed_search_keys(list, cx)
            .track_focus(&self.focus.clone().tab_stop(true))
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::show_lead_menu))
            .on_any_mouse_down(|_, window, _| window.prevent_default());
        let list = row_dragging::droppable(self, list, cx);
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
                    .child(button("all-projects", general::SEARCH_20, SEARCH_TEXT.into(), ToolbarWidget::AllProjects))
                    .child(button("projects-settings", general::SETTINGS_20, settings, ToolbarWidget::Settings)),
            )
            .child(div().absolute().right_0().top(px(10.)).bottom(px(10.)).w(px(1.)).bg(stripe::separator(theme)))
            .into_any_element()
    }

    /// The menu of the project that the keys are at, a quarter into it at its bottom, as a list's (`ShowPopupMenuAction`).
    fn show_lead_menu(&mut self, action: &jolt_ui::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let cells = self.cells();
        let lead = self.lead(cx).and_then(|lead| cells.iter().position(|cell| *cell == lead));
        let (jolt_ui::SHOW_CONTEXT_MENU, Some(at)) = (action.id.as_ref(), lead) else { return cx.propagate() };
        let Some(cell) = self.scroll.bounds_for_item(at) else { return };
        let corner = cell.origin + self.scroll.offset() + gpui::point(cell.size.width / 4., cell.size.height - px(1.));
        let list = self.scroll.bounds();
        let position = gpui::point(corner.x, corner.y.clamp(list.top(), list.bottom()));
        self.show_line_menu(&cells[at], position, window, cx);
    }

    fn render_cell(
        &self,
        at: usize,
        item: &Item,
        width: f32,
        is_lead: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let in_front = self.front_cell().as_ref() == Some(item);
        let mut height = CELL.1;
        let open = |name: &str, color| project_avatar(name, color, CELL_ICON, theme).into_any_element();
        let (content, card) = match item {
            Item::Group(id) => {
                let help = HelpTooltip::new(self.groups.path(*id)).location(Alignment::Right);
                if self.is_group_open(*id) {
                    height = HEAD;
                    (icon(general::CHEVRON_DOWN).size(px(16.)).into_any_element(), help)
                } else {
                    let square = |root: MachinePathBuf| match self.is_active(&root) {
                        true => project_avatar("", self.color_of(&root), SQUARE, theme).into_any_element(),
                        false => closed_avatar("", self.color_of(&root), SQUARE, theme).into_any_element(),
                    };
                    let projects = self.groups.projects(Some(*id));
                    match projects.is_empty() {
                        true => (icon(nodes::FOLDER).size(px(16.)).into_any_element(), help),
                        false => (tile(projects.into_iter().map(square), theme), help),
                    }
                }
            }
            Item::Project(root) => match self.row(root) {
                Some(row) => (open(&row.name, row.color), card::card(self, row)),
                None => {
                    let name = name_of(root);
                    let avatar = closed_avatar(&name, self.color_of(root), CELL_ICON, theme).into_any_element();
                    (avatar, card::closed_card(self, name, root))
                }
            },
            Item::Worktree(root) => {
                let row = self.row(root)?;
                let main = row.owner();
                let avatar = with_branch_sign(open(&name_of(main), self.color_of(main)), theme);
                (avatar, card::worktree_card(self, root))
            }
            Item::Clone(id) => self.clone_row(*id).map(|row| (open(&row.name, row.color), card::clone_card(row)))?,
            Item::Place(_) | Item::Trouble(_) | Item::Scratch | Item::More(_) | Item::MoreWorktrees(_) => return None,
        };
        let cell = cell(("project", at), (width, height), in_front, self.menu_item.as_ref() == Some(item), theme).child(content);
        let cell = cell.children(is_lead.then(|| lead_ring(theme)));
        let (opened, shown, closed, list) = (item.clone(), item.clone(), item.clone(), cx.weak_entity());
        let cell = cell
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                if event.modifiers().shift {
                    return;
                }
                let collapsed = this.collapsed_by_click.take();
                match (&opened, event.click_count()) {
                    // The head of an open group is its arrow.
                    (Item::Group(id), 1) if this.is_group_open(*id) => {
                        this.set_group_expanded(*id, false, cx);
                        this.collapsed_by_click = Some(*id);
                    }
                    // A double click expands one, but not if its first click was on the arrow.
                    (Item::Group(id), 2) if collapsed != Some(*id) => this.set_group_expanded(*id, true, cx),
                    (Item::Group(_), 2..) => {}
                    _ => this.open_item(&opened, window, cx),
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_line_menu(&shown, event.position, window, cx);
                }),
            )
            .child(Releases::closing("close-clicks", move |_, _, cx| {
                list.update(cx, |list, cx| list.close(&closed, cx)).ok();
            }));
        let cell = row_dragging::draggable(self, at, cell, window, cx);
        Some(card.install_on(cell, ("project-card", at), window, cx).into_any_element())
    }
}

/// Dragging a project changes its place in the folded list.
impl RowOwner for ProjectSidebar {
    fn row_dragging(&self) -> &RowDragging {
        &self.dragging
    }

    fn row_dragging_mut(&mut self) -> &mut RowDragging {
        &mut self.dragging
    }

    fn takes_rows(&self) -> bool {
        true
    }

    fn rows_view(&self) -> (Bounds<Pixels>, ScrollHandle) {
        (self.scroll.bounds(), self.scroll.clone())
    }

    /// The nearest one, as in a `JList`. What is dragged goes beside groups and projects only.
    fn row_under(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let y = f32::from(position.y - self.scroll.bounds().top());
        let cells = self.cells();
        let takes = |&row: &usize| matches!(cells[row], Item::Group(_) | Item::Project(_) | Item::Worktree(_) | Item::Clone(_));
        let is_above_end = |&row: &usize| {
            let (top, height) = self.row_extent(row, cx);
            y < top + height
        };
        let mut rows = (0..cells.len()).filter(takes);
        rows.clone().find(is_above_end).or_else(|| rows.next_back())
    }

    fn row_extent(&self, row: usize, _: &App) -> (f32, f32) {
        let place = self.scroll.bounds_for_item(row).unwrap_or_default();
        ((place.top() + self.scroll.offset().y - self.scroll.bounds().top()).into(), place.size.height.into())
    }

    fn drop_row(&mut self, row: usize, other: usize, place: DropPlace, cx: &mut Context<Self>) {
        let cells = self.cells();
        if let (Some(moved), Some(other)) = (cells.get(row), cells.get(other)) {
            self.dropped(moved, other, place, cx);
        }
    }
}
