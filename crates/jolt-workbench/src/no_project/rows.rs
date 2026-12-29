//! The rows of the tables that a window shows without a project.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Div, ElementId, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString, Stateful, Styled as _, div,
    px,
};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::link_label::LinkLabel;
use jolt_ui::{ActionButton, Theme};

use super::PADDING;

pub(super) const HEADER_HEIGHT: f32 = 24.;
pub(super) const ROW_HEIGHT: f32 = 28.;
/// Between the columns.
pub(super) const COLUMN_GAP: f32 = 8.;
/// Of two links.
pub(super) const CHANGES_WIDTH: f32 = 184.;
pub(super) const USED_WIDTH: f32 = 110.;

/// A row's buttons show while the mouse is over it.
const GROUP: &str = "home-row";

/// Whether there is room for one more column `width` wide, which takes it from the `room` then.
pub(super) fn takes_column(room: &mut f32, width: f32) -> bool {
    let has = *room >= COLUMN_GAP + width;
    *room -= if has { COLUMN_GAP + width } else { 0. };
    has
}

/// The colors of a row, which are a tree's.
#[derive(Clone, Copy)]
pub(super) struct RowLook {
    selection: Option<Hsla>,
    hover: Hsla,
    pub muted: Hsla,
}

impl RowLook {
    pub fn new(is_selected: bool, has_focus: bool, theme: &Theme) -> Self {
        let selection = is_selected.then(|| tree::selection_background(theme, has_focus));
        let muted = match is_selected && has_focus {
            true => tree::selection_foreground(theme, true),
            false => window_theme::info_foreground(theme),
        };
        Self { selection, hover: selection.unwrap_or(tree::hover_background(theme)), muted }
    }

    pub fn row(self, id: impl Into<ElementId>, theme: &Theme) -> Stateful<Div> {
        columns(ROW_HEIGHT)
            .id(id)
            .group(GROUP)
            .relative()
            .rounded(tree::selection_radius(theme))
            .when_some(self.selection, |row, color| row.bg(color))
            .hover(move |style| style.bg(self.hover))
    }

    /// A column after the first one.
    pub fn cell(self, width: f32) -> Div {
        div().flex_none().w(px(width)).flex().items_center().gap(px(6.)).text_color(self.muted)
    }
}

fn columns(height: f32) -> Div {
    div().h(px(height)).px(px(PADDING)).flex().items_center().gap(px(COLUMN_GAP))
}

/// The columns' names, the first of which has the room that is left. Each other one has its width, and may have no room.
pub(super) fn head(first: &'static str, others: &[(bool, &'static str, f32)], buttons: f32, theme: &Theme) -> Div {
    let title = |text: &'static str| div().truncate().child(text);
    let others = others.iter().filter(|(shows, ..)| *shows).map(|(_, text, width)| title(text).flex_none().w(px(*width)));
    columns(HEADER_HEIGHT)
        .flex_none()
        .text_color(window_theme::info_foreground(theme))
        .child(title(first).flex_1().min_w_0())
        .children(others)
        .child(div().flex_none().w(px(buttons)))
}

pub(super) fn text(text: SharedString) -> Div {
    div().min_w_0().truncate().child(text)
}

/// Around what has presses of its own: they aren't on the row.
pub(super) fn apart() -> Div {
    div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The cell with links to what is changed and what is to be pushed.
pub(super) fn links(look: RowLook, links: impl IntoIterator<Item = LinkLabel>) -> Div {
    let links = links.into_iter().map(|link| apart().flex_none().child(link.action().focusable(false)));
    look.cell(CHANGES_WIDTH).gap(px(12.)).overflow_hidden().children(links)
}

/// The buttons at a row's end.
pub(super) fn buttons(width: f32, buttons: Vec<ActionButton>) -> impl IntoElement {
    let place = apart().flex_none().w(px(width)).flex().justify_end();
    place.invisible().group_hover(GROUP, |style| style.visible()).children(buttons)
}
