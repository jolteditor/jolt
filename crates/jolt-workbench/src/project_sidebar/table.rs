//! What the table on this computer's home has: the projects of the list, with more about each.

use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use gpui::{AnyElement, App, Entity, IntoElement as _, SharedString};

use super::listing::{Changed, Item, name_of};
use super::{BRANCH, ProjectSidebar};
use crate::cloning::CloneState;
use crate::main_toolbar::{closed_avatar, project_avatar};
use jolt_ui::icons::general;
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
}

impl TableLine {
    /// One that only has a name.
    pub fn named(item: Item, name: SharedString) -> Self {
        Self { item, name, branch: None, changed: None, used: None, status: None, is_open: false, below: None }
    }

    /// The folder of its project.
    pub fn root(&self) -> Option<&PathBuf> {
        if let Item::Project(root) | Item::Worktree(root) = &self.item { Some(root) } else { None }
    }

    /// The line of a repository that is no project yet.
    pub fn repository(root: PathBuf, branch: Option<SharedString>, changed: i64) -> Self {
        Self { branch, used: Some(changed), ..Self::named(Item::Project(root.clone()), name_of(&root)) }
    }

    pub fn is_worktree(&self) -> bool {
        matches!(self.item, Item::Worktree(_) | Item::MoreWorktrees(_))
    }
}

impl ProjectSidebar {
    /// The lines of the table with at most `closed` of the closed projects, and how many of those there are.
    pub(crate) fn table(&self, closed: usize) -> (Vec<TableLine>, usize) {
        let shown = self.closed.len().min(closed);
        let mut lines = Vec::new();
        for item in self.members().into_iter().chain(self.closed[..shown].iter().cloned().map(Item::Project)) {
            let below = if let Item::Project(root) = &item { self.worktree_lines(root).items } else { Vec::new() };
            let line = self.table_line(item);
            let is_expanded = line.below.is_some_and(|(_, is_expanded)| is_expanded);
            lines.push(line);
            lines.extend(below.into_iter().filter(|_| is_expanded).map(|item| self.table_line(item)));
        }
        (lines, self.closed.len())
    }

    fn table_line(&self, item: Item) -> TableLine {
        let line = TableLine::named(item.clone(), self.name_of(&item));
        match &item {
            Item::Project(root) | Item::Worktree(root) => {
                let count = if let Item::Project(main) = &item { self.worktree_lines(main).count } else { 0 };
                // Jolt may never have opened a worktree.
                let checked_out = || self.worktree(root)?.used?.duration_since(UNIX_EPOCH).ok();
                let used = self.used.get(root).map(|time| Duration::from_millis(*time)).or_else(checked_out);
                TableLine {
                    branch: self.branch_of(root),
                    changed: self.row(root).and_then(|row| row.changed),
                    used: used.map(|time| time.as_secs() as i64),
                    is_open: self.row(root).is_some(),
                    below: (count > 0).then(|| (count, self.is_expanded(root))),
                    ..line
                }
            }
            Item::Clone(id) => {
                let status = self.clone_row(*id).map(|row| (row.status.clone(), matches!(row.state, CloneState::Failed(_))));
                TableLine { status, is_open: true, ..line }
            }
            _ => line,
        }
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
            Item::Worktree(_) => icon(BRANCH).size(gpui::px(16.)).into_any_element(),
            Item::MoreWorktrees(main) if self.wide.contains(main) => icon(general::CHEVRON_UP).size(gpui::px(16.)).into_any_element(),
            _ => icon(general::CHEVRON_DOWN).size(gpui::px(16.)).into_any_element(),
        }
    }

    /// The buttons that a line has under the mouse.
    pub(crate) fn table_buttons(list: &Entity<Self>, line: &TableLine, index: usize, cx: &App) -> Vec<ActionButton> {
        Self::line_buttons(list, &line.item, index, cx)
    }

    /// Whether there is any in the list.
    pub(crate) fn has_projects(&self) -> bool {
        !self.pinned.is_empty() || !self.rows.is_empty() || !self.closed.is_empty() || !self.clones.is_empty()
    }
}
