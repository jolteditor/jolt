//! The projects on this computer's home: those of the list, which may be folded or hidden, with more about each. A Jolt that never had
//! a project has the repositories on the computer there instead.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, canvas, div, px,
};
use jolt_ui::current_theme::{tree, window as window_theme};
use jolt_ui::icons::general;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::press::Releases;
use jolt_ui::{ActiveTheme as _, icon};

use super::{NoProject, PADDING, PAGE_BOTTOM, changes};
use crate::project_sidebar::{self, FEWER_TEXT, Item, ProjectSidebar, TableLine, folder, more_text};
use crate::repositories::{self, Found};

const HEADER_HEIGHT: f32 = 24.;
const ROW_HEIGHT: f32 = 28.;
const ICON: i32 = 18;
/// The room of the arrow before a project with worktrees, and how much farther in those are.
const ARROW: f32 = 18.;
const WORKTREE_INDENT: f32 = 26.;
/// Between the columns.
const COLUMN_GAP: f32 = 8.;
const BRANCH_WIDTH: f32 = 150.;
/// Of two links.
const CHANGES_WIDTH: f32 = 184.;
const MEMORY_WIDTH: f32 = 90.;
const USED_WIDTH: f32 = 110.;
/// Of up to three buttons.
const BUTTONS_WIDTH: f32 = 66.;
/// The name keeps this much, and the other columns go before it has less.
const LEAST_NAME: f32 = 180.;
/// How many closed projects show at first, the last used first.
const CLOSED: usize = 8;

/// A row's buttons show while the mouse is over it.
const ROW_GROUP: &str = "home-row";

#[derive(Default)]
pub(super) struct Table {
    /// The row that the arrow keys are at.
    selected: Option<Item>,
    /// Where that row is.
    selected_place: Rc<Cell<Bounds<Pixels>>>,
    shows_all: bool,
    /// Those on the computer, while there is no project to list.
    repositories: Option<Repositories>,
}

struct Repositories {
    found: Option<Vec<Found>>,
    _search: Task<()>,
}

/// The columns that there is room for beside the name and the buttons.
#[derive(Clone, Copy)]
struct Columns {
    branch: bool,
    changes: bool,
    memory: bool,
    used: bool,
}

impl Columns {
    fn new(room: f32, is_repositories: bool) -> Self {
        let mut room = room - 2. * PADDING - LEAST_NAME - COLUMN_GAP - BUTTONS_WIDTH;
        let mut has = |width: f32| {
            let has = room >= COLUMN_GAP + width;
            room -= if has { COLUMN_GAP + width } else { 0. };
            has
        };
        let branch = has(BRANCH_WIDTH);
        // Nothing is known of a repository that isn't a project.
        let changes = !is_repositories && has(CHANGES_WIDTH);
        let used = has(USED_WIDTH);
        Self { branch, changes, used, memory: changes && used && has(MEMORY_WIDTH) }
    }
}

impl NoProject {
    /// Has the repositories looked for if there is no project to list, once something else has `ended`.
    pub(super) fn update_table(&mut self, ended: Task<()>, cx: &mut Context<Self>) {
        // While something is being cloned, there will be a project.
        if self.clone.is_some() || self.sidebar.read(cx).has_projects() {
            self.table.repositories = None;
        } else if self.table.repositories.is_none() {
            let search = cx.background_spawn(async {
                ended.await;
                std::env::home_dir().map(|home| repositories::find(&home)).unwrap_or_default()
            });
            let search = cx.spawn(async move |this, cx| {
                let found = search.await;
                this.update(cx, |this, cx| {
                    if let Some(repositories) = &mut this.table.repositories {
                        repositories.found = Some(found);
                        cx.notify();
                    }
                })
                .ok();
            });
            self.table.repositories = Some(Repositories { found: None, _search: search });
        }
        self.read_changes(false, cx);
        cx.notify();
    }

    /// The rows, the one that shows the other closed projects too.
    pub(super) fn lines(&self, cx: &App) -> Vec<TableLine> {
        if let Some(repositories) = &self.table.repositories {
            let line = |found: &Found| TableLine::repository(found.path.clone(), found.branch.clone().map(Into::into), found.changed);
            return repositories.found.iter().flatten().map(line).collect();
        }
        let shown = if self.table.shows_all { usize::MAX } else { CLOSED };
        let (mut lines, closed) = self.sidebar.read(cx).table(shown);
        if closed > CLOSED {
            lines.push(TableLine::named(Item::More, if self.table.shows_all { FEWER_TEXT.into() } else { more_text(closed - CLOSED) }));
        }
        lines
    }

    /// Does what a click on a row does.
    fn open_line(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if *item == Item::More {
            self.table.shows_all = !self.table.shows_all;
            self.read_changes(false, cx);
            return cx.notify();
        }
        self.sidebar.update(cx, |list, cx| list.open_item(item, window, cx));
    }

    /// Up and Down go through the rows, Enter and Space open one, Left and Right collapse and expand a project with worktrees, and Delete closes
    /// one. Whether the key was for the table.
    pub(super) fn table_key(&mut self, key: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let lines = self.lines(cx);
        let at = self.table.selected.as_ref().and_then(|selected| lines.iter().position(|line| line.item == *selected));
        let selected = at.map(|at| lines[at].clone());
        if jolt_ui::popup_menu::ActionKeystrokes::matches("$Delete", key, cx) {
            let Some(line) = selected else { return false };
            // The next one is selected then, if this one goes away.
            let next = at.and_then(|at| lines.get(at + 1).or(at.checked_sub(1).and_then(|above| lines.get(above))));
            self.sidebar.update(cx, |list, cx| list.close(&line.item, cx));
            if !line.is_open {
                self.table.selected = next.map(|next| next.item.clone());
            }
            cx.notify();
            return true;
        }
        if key.modifiers.modified() {
            return false;
        }
        let Some(last) = lines.len().checked_sub(1) else { return false };
        let below = selected.as_ref().and_then(|line| line.below);
        let to = match (key.key.as_str(), &selected) {
            ("down", _) => at.map_or(0, |at| (at + 1).min(last)),
            ("up", _) => at.map_or(last, |at| at.saturating_sub(1)),
            ("home", _) => 0,
            ("end", _) => last,
            ("enter" | "space", Some(line)) => {
                self.open_line(&line.item, window, cx);
                return true;
            }
            ("left", Some(line)) if line.is_worktree() => {
                lines[..at.unwrap_or(0)].iter().rposition(|line| !line.is_worktree()).unwrap_or(0)
            }
            (key @ ("left" | "right"), Some(line)) if below.is_some_and(|(_, is_expanded)| is_expanded == (key == "left")) => {
                self.toggle_line(line, cx);
                return true;
            }
            _ => return false,
        };
        self.table.selected = Some(lines[to].item.clone());
        self.show_line(lines.len() - to);
        cx.notify();
        true
    }

    fn toggle_line(&mut self, line: &TableLine, cx: &mut Context<Self>) {
        if let Some(root) = line.root() {
            self.sidebar.update(cx, |list, cx| list.toggle_expanded(root, cx));
        }
        cx.notify();
    }

    /// Where a row's top is in the page; `from_end` is 1 for the last row. The table is the last thing on the page.
    fn line_top(&self, from_end: usize) -> Pixels {
        let height = self.scroll.max_offset().y + self.scroll.bounds().size.height;
        height - px(PAGE_BOTTOM) - px(ROW_HEIGHT) * from_end as f32
    }

    /// Scrolls to a row, if it is out of view.
    fn show_line(&self, from_end: usize) {
        let (top, at) = (self.line_top(from_end), -self.scroll.offset().y);
        let to = at.min(top).max(top + px(ROW_HEIGHT) - self.scroll.bounds().size.height).max(px(0.));
        if to != at {
            self.scroll.set_offset(gpui::point(self.scroll.offset().x, -to));
        }
    }

    /// The menu of the row that the keys are at, a quarter into it at its bottom, as a list's (`ShowPopupMenuAction`).
    pub(super) fn show_selected_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let lines = self.lines(cx);
        let Some(at) = lines.iter().position(|line| Some(&line.item) == self.table.selected.as_ref()) else { return false };
        let (view, row) = (self.scroll.bounds(), self.table.selected_place.get());
        let y = row.bottom() - px(1.);
        let position = gpui::point(row.left() + row.size.width / 4., y.clamp(view.top(), view.bottom()));
        self.show_line_menu(&lines[at].item.clone(), position, window, cx);
        true
    }

    fn show_line_menu(&mut self, item: &Item, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if *item == Item::More {
            return;
        }
        self.table.selected = Some(item.clone());
        self.sidebar.update(cx, |list, cx| list.show_menu(item, position, window, cx));
        cx.notify();
    }

    /// The table, `room` wide.
    pub(super) fn render_table(&self, room: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let lines = self.lines(cx);
        if lines.is_empty() {
            return None;
        }
        let is_repositories = self.table.repositories.is_some();
        let columns = Columns::new(room, is_repositories);
        // The arrows have a column if there are any.
        let indent = if lines.iter().any(|line| line.below.is_some()) { ARROW } else { 0. };
        let of_name = |name: &SharedString| lines.iter().filter(|line| line.name == *name && !line.is_worktree()).count();
        let rows: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                // There may be several of a name.
                let is_unclear = !line.is_worktree() && of_name(&line.name) > 1;
                self.render_line(index, line, is_unclear, indent, columns, window, cx)
            })
            .collect();
        let muted = window_theme::info_foreground(cx.theme());
        let title = |text: &'static str| div().truncate().child(text);
        let head = div()
            .h(px(HEADER_HEIGHT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(COLUMN_GAP))
            .text_color(muted)
            .child(title(if is_repositories { "Repository" } else { "Project" }).flex_1().min_w_0())
            .when(columns.branch, |head| head.child(title("Branch").flex_none().w(px(BRANCH_WIDTH))))
            .when(columns.changes, |head| head.child(title("Changes").flex_none().w(px(CHANGES_WIDTH))))
            .when(columns.memory, |head| head.child(title("Memory").flex_none().w(px(MEMORY_WIDTH))))
            .when(columns.used, |head| {
                head.child(title(if is_repositories { "Last changed" } else { "Last used" }).flex_none().w(px(USED_WIDTH)))
            })
            .child(div().flex_none().w(px(BUTTONS_WIDTH)));
        Some(div().flex().flex_col().child(head).children(rows).into_any_element())
    }

    #[allow(clippy::too_many_arguments, reason = "each is another part of the row")]
    fn render_line(
        &self,
        index: usize,
        line: &TableLine,
        is_unclear: bool,
        indent: f32,
        columns: Columns,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = self.sidebar.clone();
        let picture = list.read(cx).table_icon(line, ICON, cx);
        let buttons = ProjectSidebar::table_buttons(&list, line, index, cx);
        let theme = cx.theme();
        let is_selected = self.table.selected.as_ref() == Some(&line.item);
        let has_focus = self.focus.is_focused(window);
        let selection = is_selected.then(|| tree::selection_background(theme, has_focus));
        let muted = match is_selected && has_focus {
            true => tree::selection_foreground(theme, true),
            false => window_theme::info_foreground(theme),
        };
        let hover = selection.unwrap_or(tree::hover_background(theme));
        let cell = |width: f32| div().flex_none().w(px(width)).flex().items_center().gap(px(6.)).text_color(muted);
        let text = |text: SharedString| div().min_w_0().truncate().child(text);

        let arrow = line.below.map(|(_, is_expanded)| {
            let line = line.clone();
            let path = if is_expanded { general::CHEVRON_DOWN } else { general::CHEVRON_RIGHT };
            // A press on it isn't one on the row.
            div()
                .id("arrow")
                .size_full()
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_line(&line, cx);
                }))
                .child(icon(path).size(px(16.)))
        });
        let before = if line.is_worktree() { indent + WORKTREE_INDENT } else { indent };
        // How many worktrees are below it, or which one of that name it is.
        let count = line.below.filter(|(_, is_expanded)| !is_expanded).map(|(count, _)| SharedString::from(count.to_string()));
        let place = line.root().filter(|_| is_unclear).map(|root| SharedString::from(folder(root)));
        let is_more = matches!(line.item, Item::More | Item::MoreWorktrees(_));
        let name = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(before > 0., |name| name.child(div().flex_none().w(px(before - 8.)).h_full().children(arrow)))
            .child(div().flex_none().w(px(ICON as f32)).flex().justify_center().child(picture))
            .child(text(line.name.clone()).when(!line.is_open || is_more, |name| name.text_color(muted)))
            .children(place.or(count).map(|note| text(note).text_color(muted)));
        // A worktree mostly has the name of its branch.
        let head = line.branch.clone().filter(|branch| *branch != line.name);
        let branch =
            cell(BRANCH_WIDTH).when_some(head, |cell, branch| cell.child(icon(project_sidebar::BRANCH).size(px(16.))).child(text(branch)));
        let used = match &line.status {
            Some((status, has_failed)) => {
                let error = theme.color_or("Label.errorForeground", 0xF0717A);
                cell(USED_WIDTH).when(*has_failed, |cell| cell.text_color(error)).child(text(status.clone()))
            }
            None => cell(USED_WIDTH).children(line.used.map(|time| text(used_text(time)))),
        };
        // A press on a link or button isn't one on the row.
        let apart = || div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let links = changes::texts(changes::pending(line, cx)).into_iter().zip([false, true]);
        let links = links.filter_map(|(text, commits)| {
            let (root, id) = (line.root()?.clone(), if commits { "home-commits" } else { "home-files" });
            let link = LinkLabel::new((id, index), text?).action().focusable(false);
            Some(apart().flex_none().child(link.on_click(move |_, _, cx| changes::show(root.clone(), commits, cx))))
        });
        let changes = cell(CHANGES_WIDTH).gap(px(12.)).overflow_hidden().children(links);
        let memory = cell(MEMORY_WIDTH).children(line.root().and_then(|root| self.usage.of_project(root)).map(text));
        let place = is_selected.then(|| {
            let place = self.table.selected_place.clone();
            canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
        });
        let buttons = apart()
            .flex_none()
            .w(px(BUTTONS_WIDTH))
            .flex()
            .justify_end()
            .invisible()
            .group_hover(ROW_GROUP, |style| style.visible())
            .children(buttons);
        let (opened, shown) = (line.item.clone(), line.item.clone());
        let closes = line.item.clone();
        div()
            .id(("home-row", index))
            .group(ROW_GROUP)
            .relative()
            .h(px(ROW_HEIGHT))
            .px(px(PADDING))
            .flex()
            .items_center()
            .gap(px(COLUMN_GAP))
            .rounded(tree::selection_radius(theme))
            .when_some(selection, |row, color| row.bg(color))
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if !event.modifiers().shift {
                    this.open_line(&opened, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_line_menu(&shown, event.position, window, cx);
                }),
            )
            .children(place)
            .child(name)
            .when(columns.branch, |row| row.child(branch))
            .when(columns.changes, |row| row.child(changes))
            .when(columns.memory, |row| row.child(memory))
            .when(columns.used, |row| row.child(used))
            .child(buttons)
            .child(Releases::closing(("home-close-clicks", index), move |_, _, cx| list.update(cx, |list, cx| list.close(&closes, cx))))
            .into_any_element()
    }

    /// The table, for the debug port.
    pub(super) fn describe_table(&self, cx: &App) -> Vec<String> {
        let kind = match &self.table.repositories {
            None => "home",
            Some(Repositories { found: None, .. }) => "looking for repositories",
            Some(_) => "repositories",
        };
        let row = |line: TableLine| {
            let mark = if self.table.selected.as_ref() == Some(&line.item) { "*" } else { " " };
            let inner = if line.is_worktree() { "  " } else { "" };
            let count = line.below.filter(|(_, is_expanded)| !is_expanded).map(|(count, _)| format!(" +{count}")).unwrap_or_default();
            let closed = if line.is_open || line.root().is_none() { "" } else { " (closed)" };
            let changes = changes::texts(changes::pending(&line, cx)).into_iter().flatten().collect::<Vec<_>>().join(", ");
            let memory = line.root().and_then(|root| self.usage.of_project(root)).unwrap_or_default();
            let used = line.status.map(|(status, _)| status).or(line.used.map(used_text)).unwrap_or_default();
            format!("{mark} {inner}{}{count}{closed}\t{}\t{changes}\t{memory}\t{used}", line.name, line.branch.unwrap_or_default())
        };
        std::iter::once(kind.to_owned()).chain(self.lines(cx).into_iter().map(row)).collect()
    }
}

/// The minutes within the last hour, or else the day.
fn used_text(time: i64) -> SharedString {
    let now = chrono::Local::now();
    let is_recent = (0..=60 * 60).contains(&(now.timestamp() - time));
    let text = if is_recent { jolt_ui::date_format::pretty_date } else { jolt_ui::date_format::pretty_day };
    text(time, &now).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_that_have_room() {
        let shown = |room: f32, is_repositories: bool| {
            let columns = Columns::new(room, is_repositories);
            let names = [("branch", columns.branch), ("changes", columns.changes), ("memory", columns.memory), ("used", columns.used)];
            names.into_iter().filter(|(_, shows)| *shows).map(|(name, _)| name).collect::<Vec<_>>().join(" ")
        };
        for (room, names) in [
            (960., "branch changes memory used"),
            (800., "branch changes used"),
            (640., "branch changes"),
            (560., "branch used"),
            (440., "branch"),
            (300., ""),
        ] {
            assert_eq!(shown(room, false), names, "{room}");
        }
        assert_eq!(shown(960., true), "branch used");
    }
}
