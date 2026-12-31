//! What the table on this computer's home has: the projects of the list, with more about each.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{AnyElement, App, Entity, IntoElement as _, SharedString};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::listing::{Changed, Item, name_of};
use super::{ALL_WORKTREES, BRANCH, ProjectSidebar};
use crate::cloning::CloneState;
use crate::groups::GroupId;
use crate::main_toolbar::{closed_avatar, project_avatar};
use jolt_ui::icons::{general, nodes};
use jolt_ui::{ActionButton, ActiveTheme as _, icon};

/// A line of the table.
#[derive(Clone)]
pub(crate) struct TableLine {
    pub item: Item,
    pub name: SharedString,
    pub branch: Option<SharedString>,
    pub changed: Option<Changed>,
    /// When it was used last, in seconds since the epoch.
    pub used: Option<i64>,
    /// How far a clone is, instead.
    pub status: Option<(SharedString, bool)>,
    pub is_open: bool,
    /// How many worktrees a project has below it, and whether they show.
    pub below: Option<(usize, bool)>,
    /// How many projects are in a group.
    pub projects: Option<usize>,
}

impl TableLine {
    /// One that only has a name.
    pub fn named(item: Item, name: SharedString) -> Self {
        Self { item, name, branch: None, changed: None, used: None, status: None, is_open: false, below: None, projects: None }
    }

    /// The folder of its project.
    pub fn root(&self) -> Option<&MachinePathBuf> {
        if let Item::Project(root) | Item::Worktree(root) = &self.item { Some(root) } else { None }
    }

    /// The line of a repository that is no project yet.
    pub fn repository(root: MachinePathBuf, branch: Option<SharedString>, changed: i64) -> Self {
        Self { branch, used: Some(changed), ..Self::named(Item::Project(root.clone()), name_of(&root)) }
    }

    pub fn is_worktree(&self) -> bool {
        matches!(self.item, Item::Worktree(_) | Item::MoreWorktrees(_))
    }
}

impl ProjectSidebar {
    /// The lines of the table of a computer with at most `most` of the closed projects, and how many of those there are.
    pub(crate) fn table(&self, machine: &Machine, most: usize) -> (Vec<TableLine>, usize) {
        let closed = self.closed_on(machine);
        let count = closed.len();
        let members = self.members().into_iter().filter(|item| self.machine_of(item) == *machine);
        (self.lines_with_worktrees(members.chain(closed.into_iter().take(most).map(Item::Project))), count)
    }

    /// The lines of the table on a group's page: the groups and projects in it.
    pub(crate) fn group_table(&self, id: GroupId) -> Vec<TableLine> {
        let items = self.groups.get(id).map(|group| self.lines_in(group)).unwrap_or_default();
        self.lines_with_worktrees(items.into_iter())
    }

    fn lines_with_worktrees(&self, items: impl Iterator<Item = Item>) -> Vec<TableLine> {
        let mut lines = Vec::new();
        for item in items {
            let below = if let Item::Project(root) = &item { self.worktree_lines(root).items } else { Vec::new() };
            let line = self.table_line(item);
            let is_expanded = line.below.is_some_and(|(_, is_expanded)| is_expanded);
            lines.push(line);
            lines.extend(below.into_iter().filter(|_| is_expanded).map(|item| self.table_line(item)));
        }
        lines
    }

    fn table_line(&self, item: Item) -> TableLine {
        let line = TableLine::named(item.clone(), self.name_of(&item));
        match &item {
            Item::Project(root) | Item::Worktree(root) => {
                let count = if let Item::Project(main) = &item { self.worktree_lines(main).count } else { 0 };
                TableLine {
                    branch: self.branch_of(root),
                    changed: self.row(root).and_then(|row| row.changed),
                    used: self.last_used(root, self.worktree(root).and_then(|worktree| worktree.used)),
                    is_open: self.row(root).is_some(),
                    below: (count > 0).then(|| (count, self.is_expanded(root))),
                    ..line
                }
            }
            Item::Clone(id) => {
                let status = self.clone_row(*id).map(|row| (row.status.clone(), matches!(row.state, CloneState::Failed(_))));
                TableLine { status, is_open: true, ..line }
            }
            Item::Group(id) => {
                let projects = Some(self.groups.projects(Some(*id)).len()).filter(|count| *count > 0);
                TableLine { projects, is_open: self.is_group_active(*id), ..line }
            }
            _ => line,
        }
    }

    /// When the project at `root` was used last, in seconds since the epoch. Others than Jolt may have done so with a worktree, whose
    /// files were `checked_out` then.
    pub(crate) fn last_used(&self, root: &MachinePath, checked_out: Option<SystemTime>) -> Option<i64> {
        let opened = self.used.get(root).map(|time| Duration::from_millis(*time));
        let checked_out = checked_out.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        opened.max(checked_out).map(|time| time.as_secs() as i64)
    }

    /// The icon of a line, `size` large for a project.
    pub(crate) fn table_icon(&self, line: &TableLine, size: i32, cx: &App) -> AnyElement {
        let theme = cx.theme();
        match &line.item {
            Item::Project(root) => match self.row(root) {
                Some(row) => project_avatar(&line.name, row.color, size, theme).into_any_element(),
                None => closed_avatar(&line.name, self.color_of(root), size, theme).into_any_element(),
            },
            Item::Clone(id) => {
                let color = self.clone_row(*id).map_or(0, |row| row.color);
                project_avatar(&line.name, color, size, theme).into_any_element()
            }
            Item::Group(_) => icon(nodes::FOLDER).size(gpui::px(16.)).into_any_element(),
            Item::Worktree(_) => icon(BRANCH).size(gpui::px(16.)).into_any_element(),
            Item::MoreWorktrees(_) => icon(ALL_WORKTREES).size(gpui::px(16.)).into_any_element(),
            _ => icon(general::CHEVRON_DOWN).size(gpui::px(16.)).into_any_element(),
        }
    }

    /// The buttons that a line has under the mouse.
    pub(crate) fn table_buttons(list: &Entity<Self>, line: &TableLine, index: usize, cx: &App) -> Vec<ActionButton> {
        match line.item {
            Item::Group(id) => vec![Self::group_button(list, id, index)],
            _ => Self::line_buttons(list, &line.item, index, cx),
        }
    }

    /// Whether there is any in the list.
    pub(crate) fn has_projects(&self, machine: &Machine) -> bool {
        self.members().iter().any(|item| self.machine_of(item) == *machine) || !self.closed_on(machine).is_empty()
    }
}
