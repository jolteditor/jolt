//! The folded list: the projects' icons.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Point,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use jolt_ui::current_theme::{main_toolbar as toolbar_theme, tool_window::stripe, tree};
use jolt_ui::help_tooltip::{Alignment, HelpTooltip};
use jolt_ui::icons::general;
use jolt_ui::popup_menu::ActionTexts;
use jolt_ui::press::Releases;
use jolt_ui::row_dragging::{self, RowDragging, RowOwner};
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::{ActiveTheme as _, DropPlace, Theme, icon};

use super::listing::{Item, Shown, name_of};
use super::{
    ADD_TEXT, BRANCH, KEY_CONTEXT, LAPTOP, ProjectSidebar, SEARCH_TEXT, SidebarFrame, bar_button, card, pointed_at, this_computer,
    toggle_text,
};
use crate::main_toolbar::{ToolbarWidget, closed_avatar, project_avatar};
use crate::projects_window;

/// A project in the folded list.
const CELL: (f32, f32) = (36., 34.);
const CELL_ICON: i32 = 24;

/// A project's place. That of an open menu looks as if hovered.
fn cell(id: (&'static str, usize), in_front: bool, has_menu: bool, theme: &Theme) -> gpui::Stateful<Div> {
    let hover = tree::hover_background(theme);
    let cell = div().id(ElementId::from(id)).relative().flex_none().w(px(CELL.0)).h(px(CELL.1));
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

impl ProjectSidebar {
    /// What it shows: this computer's icon and those of the projects.
    pub(super) fn cells(&self) -> Vec<Item> {
        std::iter::once(Item::Place).chain(self.icons()).collect()
    }

    pub(super) fn render_rail(&mut self, frame: SidebarFrame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lead = self.focus.is_focused(window).then(|| self.lead(cx)).flatten().filter(|_| window.is_window_active());
        let cells = self.icons().into_iter().enumerate();
        let cells: Vec<_> = cells.filter_map(|(at, item)| self.render_cell(at, &item, lead.as_ref() == Some(&item), window, cx)).collect();
        let is_lead = lead == Some(Item::Place);
        let place = cell(("place", 0), self.shown == Shown::Home, self.menu_item == Some(Item::Place), cx.theme())
            .on_click(cx.listener(|this, _, window, cx| this.open_item(&Item::Place, window, cx)))
            .child(icon(LAPTOP).size(px(16.)))
            .children(is_lead.then(|| lead_ring(cx.theme())));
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

    fn render_cell(&self, at: usize, item: &Item, is_lead: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let open = |name: &str, color| project_avatar(name, color, CELL_ICON, theme).into_any_element();
        let (avatar, in_front, card) = match item {
            Item::Project(root) => match self.row(root) {
                Some(row) => (open(&row.name, row.color), self.front().as_ref() == Some(item), card::card(self, row)),
                None => {
                    let name = name_of(root);
                    let avatar = closed_avatar(&name, self.color_of(root), CELL_ICON, theme).into_any_element();
                    (avatar, self.front().as_ref() == Some(item), card::closed_card(self, name, root))
                }
            },
            Item::Worktree(root) => {
                let row = self.row(root)?;
                let main = row.owner();
                let avatar = with_branch_sign(open(&name_of(main), self.color_of(main)), theme);
                (avatar, row.in_front, card::worktree_card(self, root))
            }
            Item::Clone(id) => self.clone_row(*id).map(|row| (open(&row.name, row.color), row.in_front, card::clone_card(row)))?,
            Item::Place | Item::More | Item::MoreWorktrees(_) => return None,
        };
        let cell = cell(("project", at), in_front, self.menu_item.as_ref() == Some(item), theme).child(avatar);
        let cell = cell.children(is_lead.then(|| lead_ring(theme)));
        let (opened, shown, closed, list) = (item.clone(), item.clone(), item.clone(), cx.weak_entity());
        let cell = cell
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                if !event.modifiers().shift {
                    this.open_item(&opened, window, cx);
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

    /// The nearest one, as in a `JList`.
    fn row_under(&self, position: Point<Pixels>, cx: &App) -> Option<usize> {
        let y = f32::from(position.y - self.scroll.bounds().top());
        let last = self.icons().len().checked_sub(1)?;
        let is_above_end = |&row: &usize| {
            let (top, height) = self.row_extent(row, cx);
            y < top + height
        };
        Some((0..last).find(is_above_end).unwrap_or(last))
    }

    fn row_extent(&self, row: usize, _: &App) -> (f32, f32) {
        // After this computer's own.
        let place = self.scroll.bounds_for_item(row + 1).unwrap_or_default();
        ((place.top() + self.scroll.offset().y - self.scroll.bounds().top()).into(), place.size.height.into())
    }

    fn drop_row(&mut self, row: usize, other: usize, place: DropPlace, cx: &mut Context<Self>) {
        let icons = self.icons();
        if let (Some(Item::Project(moved)), Some(Item::Project(other))) = (icons.get(row), icons.get(other)) {
            projects_window::move_project(moved.clone(), other.clone(), place == DropPlace::Below, cx);
        }
    }
}
