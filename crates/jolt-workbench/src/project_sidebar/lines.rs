//! The open list: the field that searches it, and its lines, which are a tree's as the project view's are.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EntityId, Focusable as _, FontWeight, HighlightStyle, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString, Styled as _, StyledText, WeakEntity, Window, div,
    px,
};
use jolt_ui::colored_text::{Fragment, IPAD_LEFT, fragments_width, search_match};
use jolt_ui::current_theme::{islands, tool_window, window as window_theme};
use jolt_ui::icons::{general, nodes};
use jolt_ui::name_matcher::MinusculeMatcher;
use jolt_ui::press::Releases;
use jolt_ui::row_dragging::RowDrops;
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::text_field::TextField;
use jolt_ui::tree::{CellState, Dragging, HORIZONTAL_SELECTION_OFFSET, Tree, TreeLayout, paint_once};
use jolt_ui::{ActionButton, ActiveTheme as _, icon};
use jolt_util::machine_path::MachinePath;

use super::found::{Texts, folder};
use super::listing::{Item, name_of};
use super::places::Places;
use super::{
    ADD_TEXT, ALL_WORKTREES, BRANCH, EDGE, LAPTOP, NEW_WORKTREE_TEXT, ProjectSidebar, REMOVE_TEXT, SEARCH_TEXT, SidebarFrame, card,
    render_header, this_computer,
};
use crate::cloning::CloneState;
use crate::island::island;
use crate::main_toolbar::{ToolbarWidget, closed_avatar, project_avatar};
use crate::scratches;
use crate::worktree_operations::new_worktree;

/// A project's icon in its line, and the room of a smaller one there.
const ICON: i32 = 18;
/// Between a line's icon and its name.
const GAP: f32 = 6.;
/// The room at the top of the island and under the field.
const TOP: f32 = 8.;
const UNDER_FIELD: f32 = 6.;
/// From a line's buttons to the end of its highlight.
const END: f32 = 2.;

/// A line's icon, name and what is at its end, up to where its highlight ends.
pub(super) fn line(state: &CellState, content: impl IntoIterator<Item = AnyElement>) -> gpui::Stateful<Div> {
    let line =
        div().id(("project-line", state.index)).size_full().relative().flex().items_center().gap(px(GAP)).line_height(px(state.row_height));
    line.pl(px(IPAD_LEFT)).pr(px(HORIZONTAL_SELECTION_OFFSET + END)).children(content)
}

/// The room of a project's icon, for a smaller one.
pub(super) fn line_icon(path: &'static str) -> AnyElement {
    div().flex_none().w(px(ICON as f32)).flex().justify_center().child(icon(path).size(px(16.))).into_any_element()
}

/// The buttons at a line's end. A press on them isn't one on the line.
pub(super) fn buttons(buttons: impl IntoIterator<Item = ActionButton>) -> AnyElement {
    let place = div().flex_none().flex().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    place.children(buttons).into_any_element()
}

/// What a line has at its end while it has no buttons there.
pub(super) fn line_end(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div().flex_none().pr(px(END)).text_color(color).child(text.into()).into_any_element()
}

/// The clicks that close things, anywhere on a line.
fn closing_clicks(state: &CellState, close: impl Fn(&mut App) + 'static) -> AnyElement {
    let place = div().absolute().top_0().bottom_0().right_0().left(px(-state.x));
    place.child(Releases::closing(("close-clicks", state.index), move |_, _, cx| close(cx))).into_any_element()
}

impl ProjectSidebar {
    /// The tree asks `places` where a line can go while it is dragged, and what a group is called that is being named.
    pub(super) fn new_tree(field: &Entity<TextField>, places: &Rc<RefCell<Places>>, cx: &mut Context<Self>) -> Entity<Tree<Item>> {
        let (list, dragged, named) = (cx.weak_entity(), places.clone(), places.clone());
        let keys = field.read(cx).focus_handle(cx);
        cx.new(|cx| {
            let draw = move |row: &jolt_ui::tree::TreeRow<Item>, state: CellState, window: &mut Window, cx: &mut App| {
                let line = Self::render_line(&list, &row.id, &state, window, cx);
                paint_once(line.unwrap_or_else(|| div().into_any_element()))
            };
            // Its card has a project's whole name.
            let mut tree = Tree::new(TreeLayout::from_theme(cx), draw, cx).hover_painting(true).expandable_items(false);
            tree.set_searched_from_field();
            tree.show_opened(None, cx);
            tree.led_from(keys);
            tree.set_double_click_toggles(|item| matches!(item, Item::Group(_)));
            tree.expand_all_of([Item::Place], cx);
            tree.set_dragging(Dragging::rows(RowDrops::placed(move |moved, other, at, _| dragged.borrow().place(moved, other, at))));
            tree.set_editable(move |item, _| match item {
                Item::Group(id) => named.borrow().groups.get(*id).map(|group| group.name.clone()),
                _ => None,
            });
            tree.set_editing_icon(IPAD_LEFT + ICON as f32 + GAP, |_, _| {
                div().pl(px(IPAD_LEFT)).child(line_icon(nodes::FOLDER)).into_any_element()
            });
            tree.set_keeps_interrupted(true);
            tree
        })
    }

    /// The projects by name.
    pub(super) fn render_open(&mut self, frame: SidebarFrame, cx: &mut Context<Self>) -> AnyElement {
        let none = self.found.as_ref().filter(|found| found.items.is_empty()).map(|_| "No matches found");
        let layout = self.tree.read(cx).layout();
        let muted = window_theme::info_foreground(cx.theme());
        // Where the first one would be.
        let none = none.map(|text| {
            let place = div().absolute().top(px(layout.inset_top + layout.row_height)).left(px(layout.renderer_x(2) + IPAD_LEFT));
            place.h(px(layout.row_height)).flex().items_center().text_color(muted).child(text)
        });
        let list = div().relative().flex_1().min_h_0().on_key_down(cx.listener(Self::key_down)).child(self.tree.clone()).children(none);
        let content = div().size_full().flex().flex_col().pt(px(TOP)).child(self.render_field(cx)).child(list);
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

    /// The field that finds projects, the closed ones too. Its border is over the ends of the lines' highlight.
    fn render_field(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // As high as a text field, inside its border too.
        let height = search_field::field_height(cx) - 2. * search_field::CONTENT_INSET;
        let nothing = self.found.as_ref().is_some_and(|found| found.items.is_empty());
        // `ListWithFilter.noHits`.
        let nothing = nothing.then(|| cx.theme().color_or("SearchField.errorBackground", 0x743A3A));
        let field = SearchFieldWithExtension::new(SEARCH_TEXT).editor(self.field.clone()).field_height(height);
        div()
            .flex_none()
            .h(px(height + 2. * (search_field::CONTENT_INSET + search_field::BORDER_INSET)))
            .mx(px(HORIZONTAL_SELECTION_OFFSET - search_field::BORDER_INSET))
            .mt(px(-search_field::BORDER_INSET))
            .mb(px(UNDER_FIELD - search_field::BORDER_INSET))
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| this.remember_focus(window, cx)))
            .capture_key_down(cx.listener(Self::field_key_down))
            .child(field.when_some(nothing, SearchFieldWithExtension::background))
    }

    /// What a line shows after its arrow.
    fn render_line(list: &WeakEntity<Self>, item: &Item, state: &CellState, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let list = list.upgrade()?;
        match item {
            Item::Place => Some(Self::render_place(&list, state, cx)),
            Item::Scratch => Some(Self::render_scratch(&list, state, window, cx)),
            Item::Group(id) => Self::render_group(&list, *id, state, cx),
            Item::Project(root) => Some(Self::render_project(&list, root, state, window, cx)),
            Item::Worktree(root) => Some(Self::render_worktree(&list, root, state, window, cx)),
            Item::Clone(id) => Self::render_clone(&list, *id, state, window, cx),
            Item::More | Item::MoreWorktrees(_) => {
                let this = list.read(cx);
                let arrow = line_icon(match item {
                    Item::MoreWorktrees(_) => ALL_WORKTREES,
                    _ if this.shows_all => general::CHEVRON_UP,
                    _ => general::CHEVRON_DOWN,
                });
                let is_front = this.front().as_ref() == Some(item);
                let text = div().child(this.name_of(item));
                let text = text.when(!is_front, |text| text.text_color(window_theme::info_foreground(cx.theme())));
                Some(line(state, [arrow, text.into_any_element()]).into_any_element())
            }
        }
    }

    /// The line over the projects of this computer.
    fn render_place(list: &Entity<Self>, state: &CellState, cx: &App) -> AnyElement {
        let name = div().flex_1().min_w_0().truncate().font_weight(FontWeight::BOLD).child(this_computer());
        let on_widget = list.read(cx).frame.as_ref().map(|frame| frame.on_widget.clone());
        let add = on_widget.filter(|_| state.hovered).map(|click| {
            let add = ActionButton::new("add-here", general::ADD).tooltip(ADD_TEXT);
            buttons([add.on_click_bounds(move |bounds, window, cx| click(ToolbarWidget::AddProject, *bounds, window, cx))])
        });
        let laptop = div().flex_none().child(icon(LAPTOP).size(px(16.)));
        line(state, [laptop.into_any_element(), name.into_any_element()].into_iter().chain(add)).into_any_element()
    }

    /// The line of the scratch files.
    fn render_scratch(list: &Entity<Self>, state: &CellState, window: &mut Window, cx: &mut App) -> AnyElement {
        let name = list.read(cx).name_text(scratches::PLACE, None, state.row_height, window, cx);
        let add = state.hovered.then(|| {
            let add = ActionButton::new("new-scratch-file", general::ADD).tooltip(scratches::new_file_text(cx));
            buttons([add.on_click(|_, _, cx| crate::projects_window::new_scratch_file(cx))])
        });
        line(state, [line_icon(scratches::PLACE_ICON), name.into_any_element()].into_iter().chain(add)).into_any_element()
    }

    /// A project, muted unless it is open.
    fn render_project(list: &Entity<Self>, root: &MachinePath, state: &CellState, window: &mut Window, cx: &mut App) -> AnyElement {
        let this = list.read(cx);
        let theme = cx.theme();
        let (name, open) = (name_of(root), this.row(root).cloned());
        let avatar = match &open {
            Some(row) => project_avatar(&name, row.color, ICON, theme).into_any_element(),
            None => closed_avatar(&name, this.color_of(root), ICON, theme).into_any_element(),
        };
        let branch = this.branch_of(root);
        let note = match &open {
            // There may be several closed ones of a name.
            None if this.found.is_some() => this.note(&name, None, root, Some(folder(root).into())),
            _ => this.note(&name, branch.as_deref(), root, branch.clone()),
        };
        let muted = window_theme::info_foreground(theme);
        let text = this.name_text(&name, note, state.row_height, window, cx).when(open.is_none(), |text| text.text_color(muted));
        let item = Item::Project(root.to_owned());
        let end = state.hovered.then(|| buttons(Self::line_buttons(list, &item, state.index, cx)));
        // How many lines it would have below it.
        let count = this.below(&item).count;
        let count = (count > 0 && !state.expanded && !state.hovered).then(|| line_end(count.to_string(), muted));
        let clicks = closing_clicks(state, Self::closes(list, &item));
        let line = line(state, [avatar, text.into_any_element()].into_iter().chain(count).chain(end).chain([clicks]));
        let card = match &open {
            Some(row) => card::card(this, row),
            None => card::closed_card(this, name, root),
        };
        card.install_on(line, ("project-card", state.index), window, cx).into_any_element()
    }

    /// Closes the line's project or takes it off the list.
    pub(super) fn closes(list: &Entity<Self>, item: &Item) -> impl Fn(&mut App) + use<> {
        let (list, item) = (list.downgrade(), item.clone());
        move |cx| {
            list.update(cx, |list, cx| list.close(&item, cx)).ok();
        }
    }

    /// The buttons that a project's or a worktree's line has under the mouse.
    pub(super) fn line_buttons(list: &Entity<Self>, item: &Item, index: usize, cx: &App) -> Vec<ActionButton> {
        let this = list.read(cx);
        let (Item::Project(root) | Item::Worktree(root)) = item else { return Vec::new() };
        let (is_project, is_open) = (matches!(item, Item::Project(_)), this.row(root).is_some());
        let new_worktree = (is_project && this.can_have_worktrees(root)).then(|| {
            let (button, root) = (ActionButton::new(("project-worktree", index), general::ADD), root.clone());
            button.tooltip(NEW_WORKTREE_TEXT).on_click(move |_, _, cx| new_worktree(root.clone(), None, cx))
        });
        let pin = (is_project && !this.is_grouped(root)).then(|| {
            // As the pin in the menu of the stripes' More button (`StripeActionGroup`).
            let icon = if this.is_pinned(root) { general::PIN_SELECTED } else { general::PIN };
            let (list, root) = (list.downgrade(), root.clone());
            ActionButton::new(("project-pin", index), icon).tooltip(this.pin_text(&root)).on_click(move |_, _, cx| {
                list.update(cx, |list, cx| list.toggle_pinned(&root, cx)).ok();
            })
        });
        let close = this.can_close(item).then(|| {
            let close = Self::closes(list, item);
            let close = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| close(cx);
            ActionButton::new(("project-close", index), general::CLOSE).tooltip(if is_open { "Close" } else { REMOVE_TEXT }).on_click(close)
        });
        [new_worktree, pin, close].into_iter().flatten().collect()
    }

    /// A worktree, muted unless it is open.
    fn render_worktree(list: &Entity<Self>, root: &MachinePath, state: &CellState, window: &mut Window, cx: &mut App) -> AnyElement {
        let this = list.read(cx);
        let is_open = this.row(root).is_some();
        let muted = window_theme::info_foreground(cx.theme());
        // What is found has no project over it.
        let project = this.found.as_ref().and_then(|_| this.main_of_worktree(root)).map(name_of);
        let name = this.name_of_worktree(root);
        let text = this.name_text(&name, project, state.row_height, window, cx).when(!is_open, |text| text.text_color(muted));
        let item = Item::Worktree(root.to_owned());
        let end = (state.hovered && is_open).then(|| buttons(Self::line_buttons(list, &item, state.index, cx)));
        let clicks = closing_clicks(state, Self::closes(list, &item));
        let line = line(state, [line_icon(BRANCH), text.into_any_element()].into_iter().chain(end).chain([clicks]));
        card::worktree_card(this, root).install_on(line, ("worktree-card", state.index), window, cx).into_any_element()
    }

    /// A project that is being cloned, with how far it is.
    fn render_clone(list: &Entity<Self>, id: EntityId, state: &CellState, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let this = list.read(cx);
        let row = this.clone_row(id)?.clone();
        let theme = cx.theme();
        let avatar = project_avatar(&row.name, row.color, ICON, theme).into_any_element();
        let text = this.name_text(&row.name, this.note(&row.name, None, &row.root, None), state.row_height, window, cx).into_any_element();
        let end = if state.hovered {
            let list = list.downgrade();
            let more = ActionButton::new(("clone-more", state.index), general::MORE_VERTICAL).on_click(move |event, window, cx| {
                list.update(cx, |list, cx| list.show_clone_menu(id, event.position(), window, cx)).ok();
            });
            let close = ActionButton::new(("clone-close", state.index), general::CLOSE);
            buttons([more, close.on_click(move |_, _, cx| crate::projects_window::remove_clone(id, cx))])
        } else {
            let color = match row.state {
                CloneState::Failed(_) => theme.color_or("Label.errorForeground", 0xF0717A),
                _ => window_theme::info_foreground(theme),
            };
            line_end(row.status.clone(), color)
        };
        let clicks = closing_clicks(state, move |cx| crate::projects_window::remove_clone(id, cx));
        let line = line(state, [avatar, text, end, clicks]);
        Some(card::clone_card(&row).install_on(line, ("clone-card", state.index), window, cx).into_any_element())
    }

    /// What follows a line's name: `usually`, or its group or the folder that it is in if the text of the field is only there.
    fn note(&self, name: &str, branch: Option<&str>, root: &MachinePath, usually: Option<SharedString>) -> Option<SharedString> {
        let group = self.found.as_ref().and_then(|_| self.group_path(root));
        let texts = Texts { name, branch, root, group: group.as_deref() };
        match &self.found {
            Some(found) if !found.is_told_by_name(&texts) => {
                Some(if found.is_told_by_group(&texts) { group.unwrap_or_default().into() } else { folder(root).into() })
            }
            _ => usually,
        }
    }

    /// A line's text, with the matches of what is typed in the field.
    fn name_text(&self, name: &str, note: Option<SharedString>, height: f32, window: &Window, cx: &App) -> Div {
        found_text(name, note, self.found.as_ref().map(|found| &found.matcher), height, window, cx)
    }
}

/// A line's text, the `note` after its name muted, with what `matcher` finds over the boxes behind those (`ColoredCell`).
pub(crate) fn found_text(
    name: &str,
    note: Option<SharedString>,
    matcher: Option<&MinusculeMatcher>,
    height: f32,
    window: &Window,
    cx: &App,
) -> Div {
    let text = note.map_or(name.to_owned(), |note| format!("{name} {note}"));
    let muted = HighlightStyle { color: Some(window_theme::info_foreground(cx.theme())), ..Default::default() };
    // In the name, if that has them.
    let found = matcher.and_then(|matcher| matcher.matching_fragments(name).or_else(|| matcher.matching_fragments(&text)));
    let found = found.map(|fragments| jolt_ui::name_matcher::byte_ranges(&text, &fragments)).unwrap_or_default();
    let color = Some(if cx.theme().is_dark() { gpui::black() } else { gpui::rgb(0x323232).into() });
    let marked = found.iter().map(|range| (range.clone(), HighlightStyle { color, ..Default::default() }));
    let width = |end: usize| fragments_width(&[Fragment::new(text[..end].to_owned(), gpui::black())], window, cx);
    let boxes = found.iter().flat_map(|range| search_match(width(range.start), width(range.end), height as i32, window.scale_factor(), cx));
    let boxes: Vec<_> = boxes.collect();
    let styles: Vec<_> = gpui::combine_highlights([(name.len()..text.len(), muted)], marked).collect();
    let place = div().relative().flex_1().min_w_0().truncate().children(boxes);
    place.child(StyledText::new(text).with_highlights(styles))
}
