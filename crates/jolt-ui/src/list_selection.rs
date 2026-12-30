// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/ScrollingUtil.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/table/VcsLogNewUiCellWrapper.kt

//! A table's or list's rows selection as Swing keeps it (`ListSelectionModel` in
//! `MULTIPLE_INTERVAL_SELECTION`: selected rows, an anchor and a lead), changed the way a `JTable`
//! changes it on clicks (`changeSelection`) and keys (`BasicTableUI`'s actions), and by
//! `ScrollingUtil`'s moves, which IntelliJ installs on its tables (`installActions`) with the
//! viewport's scrolling (`JViewport.scrollRectToVisible`) that follows them.
//!
//! The Swing rules are those of the reference build, as its inspection port reports the
//! selection, anchor, lead and view after each click and key.

use std::collections::BTreeSet;

use gpui::{App, KeyBinding, SharedString};

/// The key context of a component with `ScrollingUtil`'s actions installed, where the keymap's
/// caret moves (`ACTIONS`) and the keys `maybeInstallDefaultShortcuts` adds are bound.
pub const SCROLLING_KEY_CONTEXT: &str = "ScrollingUtil";

/// The key context of a table's own keys (`BasicTableUI`'s `Table.ancestorInputMap`), around the
/// focused table so that `ScrollingUtil`'s bindings take a key first.
pub const TABLE_KEY_CONTEXT: &str = "JTable";

/// The keymap actions `ScrollingUtil.installActions` registers on a table, by their shortcuts
/// (`CommonShortcuts.getMoveUp` and the rest), and the action of the table's action map each
/// performs.
pub const ACTIONS: [(&str, &str); 6] = [
    ("EditorUp", "selectPreviousRow"),
    ("EditorDown", "selectNextRow"),
    ("EditorPageUp", "scrollUp"),
    ("EditorPageDown", "scrollDown"),
    ("EditorLineStart", "MOVE_HOME"),
    ("EditorLineEnd", "MOVE_END"),
];

/// A key that performs an action of a table's action map (`ActionMap`), by the action's name.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub struct TableKey {
    pub action: SharedString,
}

/// A table's own keys that select several rows (`BasicTableUI`).
pub(crate) const TABLE_KEYS: [(&str, &str); 10] = [
    (if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, "selectAll"),
    // Basic's, which macOS has as well.
    ("ctrl-a", "selectAll"),
    ("ctrl-home", "selectFirstRow"),
    ("ctrl-end", "selectLastRow"),
    ("shift-up", "selectPreviousRowExtendSelection"),
    ("shift-down", "selectNextRowExtendSelection"),
    ("shift-pageup", "scrollUpExtendSelection"),
    ("shift-pagedown", "scrollDownExtendSelection"),
    ("ctrl-shift-home", "selectFirstRowExtendSelection"),
    ("ctrl-shift-end", "selectLastRowExtendSelection"),
];

/// The keys of a table with `ScrollingUtil`'s actions: those `maybeInstallDefaultShortcuts` puts in
/// its focused input map and the plain arrows `installActions` registers, in
/// `SCROLLING_KEY_CONTEXT`; and the table's own (`BasicTableUI`), as the reference's
/// `Table.ancestorInputMap` has them, in `TABLE_KEY_CONTEXT`. Only the selection's keys are
/// bound: copying is in `copied_rows`, pasting goes through the keymap's action, and the column moves don't apply
/// to a table that selects rows.
pub fn bind_keys(cx: &mut App) {
    let scrolling = [
        ("pageup", "scrollUp"),
        ("pagedown", "scrollDown"),
        ("up", "selectPreviousRow"),
        ("down", "selectNextRow"),
        ("home", "selectFirstRow"),
        ("end", "selectLastRow"),
        ("left", "MOVE_HOME"),
        ("right", "MOVE_END"),
    ];
    let bindings = scrolling
        .into_iter()
        .map(|(key, action)| KeyBinding::new(key, TableKey { action: action.into() }, Some(SCROLLING_KEY_CONTEXT)))
        .chain(TABLE_KEYS.map(|(key, action)| KeyBinding::new(key, TableKey { action: action.into() }, Some(TABLE_KEY_CONTEXT))));
    cx.bind_keys(bindings.collect::<Vec<_>>());
}

/// The action a keymap action performs in a table with `ScrollingUtil`'s actions, if it is one of
/// them.
pub fn scrolling_action(id: &str) -> Option<&'static str> {
    ACTIONS.iter().find(|(keymap, _)| *keymap == id).map(|(_, action)| *action)
}

/// The rows selected, with an anchor and a lead (`DefaultListSelectionModel`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListSelection {
    rows: BTreeSet<usize>,
    anchor: Option<usize>,
    lead: Option<usize>,
}

/// Where a selected row sits in a run of selected rows (`VcsLogNewUiCellWrapper.SelectedRowType`),
/// which rounds the run's outer corners only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowShape {
    Single,
    Top,
    Middle,
    Bottom,
}

impl ListSelection {
    pub fn new() -> Self {
        Self::default()
    }

    /// One row selected, the anchor and lead.
    pub fn single(row: usize) -> Self {
        let mut selection = Self::new();
        selection.set_interval(row, row);
        selection
    }

    /// These rows added one after the other, and then another anchor (`setAnchorSelectionIndex`).
    pub fn of(rows: impl IntoIterator<Item = usize>, anchor: usize) -> Self {
        let rows: BTreeSet<usize> = rows.into_iter().collect();
        Self { lead: rows.last().copied(), rows, anchor: Some(anchor) }
    }

    /// These rows with an anchor and a lead, wherever those are.
    pub fn with_ends(rows: impl IntoIterator<Item = usize>, anchor: Option<usize>, lead: Option<usize>) -> Self {
        Self { rows: rows.into_iter().collect(), anchor, lead }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn contains(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }

    /// The selected rows from the top (`getSelectedRows`).
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.rows.iter().copied()
    }

    /// The only selected row, if one is.
    pub fn single_row(&self) -> Option<usize> {
        (self.rows.len() == 1).then(|| self.rows.first().copied()).flatten()
    }

    pub fn min(&self) -> Option<usize> {
        self.rows.first().copied()
    }

    pub fn max(&self) -> Option<usize> {
        self.rows.last().copied()
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    pub fn lead(&self) -> Option<usize> {
        self.lead
    }

    fn range(a: usize, b: usize) -> std::ops::RangeInclusive<usize> {
        a.min(b)..=a.max(b)
    }

    /// `setSelectionInterval`: only the rows from `anchor` to `lead`.
    pub fn set_interval(&mut self, anchor: usize, lead: usize) {
        self.rows = Self::range(anchor, lead).collect();
        self.anchor = Some(anchor);
        self.lead = Some(lead);
    }

    /// `addSelectionInterval`.
    pub fn add_interval(&mut self, anchor: usize, lead: usize) {
        self.rows.extend(Self::range(anchor, lead));
        self.anchor = Some(anchor);
        self.lead = Some(lead);
    }

    /// `removeSelectionInterval`.
    pub fn remove_interval(&mut self, anchor: usize, lead: usize) {
        for row in Self::range(anchor, lead) {
            self.rows.remove(&row);
        }
        self.anchor = Some(anchor);
        self.lead = Some(lead);
    }

    /// `insertIndexInterval(row, 1, true)`: a row was inserted at `row`. Those from it on move down;
    /// the new one is selected if the one it pushed down is.
    pub fn insert_row(&mut self, row: usize) {
        let moved = |at: usize| if at >= row { at + 1 } else { at };
        let selected = self.rows.contains(&row);
        self.rows = self.rows.iter().map(|&at| moved(at)).collect();
        if selected {
            self.rows.insert(row);
        }
        self.anchor = self.anchor.map(moved);
        self.lead = self.lead.map(moved);
    }

    /// `clearSelection`, which keeps the anchor and the lead.
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Forgets the anchor and the lead too, as a model whose rows all changed does.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// `JTable.selectAll`: every row, the anchor and the lead where they were.
    pub fn select_all(&mut self, count: usize) {
        if count > 0 {
            self.rows = (0..count).collect();
        }
    }

    /// `JTable.selectAll` of `count` rows where one can be selected, which is then the last.
    pub fn select_last(&mut self, count: usize) {
        if count > 0 {
            self.rows = BTreeSet::from([count - 1]);
        }
    }

    /// `JTable.changeSelection` for a table that selects rows: a click selects its row alone; with
    /// `toggle` (the menu shortcut key) it adds or removes the row; with `extend` (Shift) it
    /// selects the rows from the anchor, and with both it adds them, or removes them while the
    /// anchor isn't selected. Without an anchor, the first row stands for one, unselected.
    pub fn change(&mut self, row: usize, toggle: bool, extend: bool) {
        let anchor_selected = self.anchor.is_some_and(|anchor| self.contains(anchor));
        self.change_cell(row, toggle, extend, self.contains(row), anchor_selected);
    }

    /// The same for a cell's row or its column, of which `is_selected` and `anchor_selected` tell whether it and the anchor's cell
    /// are selected. In a table that selects rows that is up to their rows, for the columns too.
    fn change_cell(&mut self, row: usize, toggle: bool, extend: bool, is_selected: bool, anchor_selected: bool) {
        let anchor = self.anchor.unwrap_or(0);
        match (extend, toggle) {
            (true, true) if anchor_selected => self.add_interval(anchor, row),
            (true, true) => self.remove_interval(anchor, row),
            (true, false) => self.set_interval(anchor, row),
            (false, true) if is_selected => self.remove_interval(row, row),
            (false, true) => self.add_interval(row, row),
            (false, false) => self.set_interval(row, row),
        }
    }

    /// The same with a single selection (`SINGLE_SELECTION`), where the one row can only be given up.
    pub fn change_single(&mut self, row: usize, toggle: bool, extend: bool) {
        let anchor_selected = self.anchor.is_some_and(|anchor| self.contains(anchor));
        self.change_single_cell(row, toggle, extend, self.contains(row), anchor_selected);
    }

    /// The same as [`Self::change_cell`] is to [`Self::change`].
    fn change_single_cell(&mut self, row: usize, toggle: bool, extend: bool, is_selected: bool, anchor_selected: bool) {
        match (extend, toggle) {
            (true, true) if !anchor_selected => self.remove_interval(self.anchor.unwrap_or(0), row),
            (false, true) if is_selected => self.remove_interval(row, row),
            _ => self.set_interval(row, row),
        }
    }

    /// `DefaultTableColumnModel.moveColumn`, for the columns of a table: what is selected moves along as the column at `from` goes to
    /// `to`. The moved one's selection is taken away or given again, which both put the anchor and the lead there.
    pub fn move_index(&mut self, from: usize, to: usize) {
        self.remap(|at| {
            Some(match at {
                at if at == from => to,
                at if from < at && at <= to => at - 1,
                at if to <= at && at < from => at + 1,
                at => at,
            })
        });
        self.move_lead(to);
    }

    /// The anchor and the lead go to `row`, and what is selected stays.
    pub fn move_lead(&mut self, row: usize) {
        self.anchor = Some(row);
        self.lead = Some(row);
    }

    /// The selection carried over to another list of rows: each row where `map` puts it, the rows
    /// it drops left out.
    pub fn remap(&mut self, map: impl Fn(usize) -> Option<usize>) {
        self.rows = self.rows.iter().filter_map(|&row| map(row)).collect();
        self.anchor = self.anchor.and_then(&map);
        self.lead = self.lead.and_then(&map);
    }

    /// The anchor goes to the lead (`JTable.SortManager.restoreSelection`).
    pub fn anchor_at_lead(&mut self) {
        self.anchor = self.lead;
    }

    /// `VcsLogNewUiCellWrapper.getSelectedRowType`: a selected row's place in its run.
    pub fn shape(&self, row: usize) -> RowShape {
        if self.min() == self.max() {
            return RowShape::Single;
        }
        let above = row.checked_sub(1).is_some_and(|above| self.contains(above));
        let below = self.contains(row + 1);
        match (above, below) {
            (true, true) => RowShape::Middle,
            (true, false) => RowShape::Bottom,
            (false, true) => RowShape::Top,
            (false, false) => RowShape::Single,
        }
    }
}

/// A table's rows in its viewport: the view's position (how far it is scrolled), the viewport's
/// height, and the rows, all of one height or each of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewport {
    pub offset: f32,
    pub height: f32,
    pub row_height: f32,
    pub rows: usize,
    /// A list's insets above its first row and below its last (`JList.getInsets`), none for a table.
    pub inset: f32,
    /// Whether it is a `JList` rather than a `JTable`, which `ScrollingUtil` moves about in differently.
    pub is_list: bool,
    /// A list's room under its last row for a horizontal scroll bar over it (`JBViewport.ViewBorder`).
    pub bar_room: f32,
    /// Where each row ends from the first one's top, for rows not of one height (a list's without
    /// `fixedCellHeight`).
    pub ends: Option<std::rc::Rc<[f32]>>,
}

/// `JViewport.positionAdjustment`: how far a span of `size` moves to show in a view `extent` long, where it is at `at`.
/// `JBViewport.scrollRectToVisible` cuts it to the view's length from its start.
pub(crate) fn position_adjustment(extent: f32, size: f32, at: f32) -> f32 {
    let size = size.min(extent);
    if (at >= 0. && size + at <= extent) || (at <= 0. && size + at >= extent) {
        0.
    } else if at > 0. && size <= extent {
        extent - size - at
    } else if at >= 0. || size <= extent {
        -at
    } else {
        extent - size - at
    }
}

/// `ScrollingUtil.ROW_PADDING`: the rows kept in view beyond a row moved to.
const ROW_PADDING: isize = 2;

impl Viewport {
    /// `JTable.rowAtPoint`.
    pub fn row_at(&self, y: f32) -> Option<usize> {
        if y < 0. || self.row_height <= 0. {
            return None;
        }
        // `JList.locationToIndex`: the closest row, so the insets count as the rows next to them.
        let y = (y - self.inset).max(0.);
        let row = match &self.ends {
            Some(ends) => ends.partition_point(|&end| end <= y),
            None => (y / self.row_height).floor() as usize,
        };
        let row = if self.is_list { row.min(self.rows.saturating_sub(1)) } else { row };
        (row < self.rows).then_some(row)
    }

    /// `ScrollingUtil.getLeadingRow`: the row at the view's top, else the first.
    fn leading_row(&self) -> isize {
        self.row_at(self.offset).map_or(if self.rows > 0 { 0 } else { -1 }, |row| row as isize)
    }

    /// `ScrollingUtil.getTrailingRow`: the row at the view's bottom, else the last.
    fn trailing_row(&self) -> isize {
        self.row_at(self.offset + self.height - 1.).map_or(self.rows as isize - 1, |row| row as isize)
    }

    /// `ScrollingUtil.getVisibleRows`: the first and last rows the view shows, in part or whole;
    /// none without rows.
    pub fn visible_rows(&self) -> Option<(usize, usize)> {
        let (first, last) = (self.leading_row(), self.trailing_row());
        (first >= 0 && last >= first).then_some((first as usize, last as usize))
    }

    /// `ScrollingUtil.getVisibleRowCount`: the rows the view shows, in part or whole.
    pub fn visible_row_count(&self) -> isize {
        self.trailing_row() - self.leading_row() + 1
    }

    /// `JTable.getCellRect`'s top: a row past the last is at the table's bottom, before the first
    /// at its top.
    pub(crate) fn row_top(&self, row: isize) -> f32 {
        let row = row.clamp(0, self.rows as isize) as usize;
        self.inset
            + match &self.ends {
                Some(ends) => row.checked_sub(1).map_or(0., |before| ends[before]),
                None => row as f32 * self.row_height,
            }
    }

    /// `JBViewport.scrollRectToVisible` for the rows from `top` to `bottom` (the union of their
    /// cell rectangles): cut to the viewport's height from their top, then Swing's least scroll
    /// that shows them (`JViewport.scrollRectToVisible`), kept within the table. The room for a bar
    /// over the list counts with them.
    pub fn scroll_rows_to_visible(&mut self, top: isize, bottom: isize) {
        let rect = |row: isize| {
            let y = self.row_top(row);
            (y, if (0..self.rows as isize).contains(&row) { self.row_top(row + 1) } else { y })
        };
        let ((top_start, top_end), (bottom_start, bottom_end)) = (rect(top), rect(bottom));
        let (start, end) = (top_start.min(bottom_start), top_end.max(bottom_end));
        self.scroll_span_to_visible(start, end);
    }

    fn scroll_span_to_visible(&mut self, start: f32, end: f32) {
        let adjustment = position_adjustment(self.height, end - start + self.bar_room, start - self.offset);
        let limit = (self.row_top(self.rows as isize) + self.inset + self.bar_room - self.height).max(0.);
        // Rows that have gone since the last layout pull the view back first, and then it moves as far as from where it was.
        self.offset = (self.offset.min(limit) - adjustment).clamp(0., limit);
    }

    /// `ScrollingUtil._ensureIndexIsVisible`: the row moved to, with `ROW_PADDING` rows beyond it
    /// in the move's direction, or in the middle of a view's worth of rows for a jump.
    pub fn ensure_index_visible(&mut self, index: isize, direction: isize) {
        let visible = self.visible_row_count();
        let (top, bottom) = match direction {
            0 => {
                let top = index - (visible - 1) / ROW_PADDING;
                (top, top + visible - 1)
            }
            d if d < 0 => (index - ROW_PADDING, index),
            _ => (index, index + ROW_PADDING),
        };
        self.scroll_rows_to_visible(top.max(0), bottom.min(self.rows as isize - 1));
    }

    /// The last row that is whole in a view from `top` on, and the first in one that ends at `bottom`.
    fn last_whole_row(&self, top: f32) -> isize {
        let row = self.row_at(top + self.height - 1.).map_or(0, |row| row as isize);
        if self.row_top(row + 1) > top + self.height { row - 1 } else { row }
    }

    fn first_whole_row(&self, bottom: f32) -> isize {
        let top = (bottom - self.height).max(0.);
        let row = self.row_at(top).map_or(0, |row| row as isize);
        if self.row_top(row) < top { row + 1 } else { row }
    }

    /// Where Page Down or Page Up takes a `JList`'s selection from `lead`: to the last row that shows whole or the first
    /// that shows at all, and from there on by the rows that a view has room for.
    fn list_page_row(&self, lead: isize, forwards: bool) -> isize {
        if forwards {
            let last = self.last_whole_row(self.offset);
            if lead < last { last } else { self.last_whole_row(self.row_top(lead)).max(lead) }
        } else {
            let first = self.leading_row();
            if lead > first { first } else { self.first_whole_row(self.row_top(lead + 1)).min(lead).max(0) }
        }
    }

    /// Shows the row that a key took a `JList`'s selection to, going down with as many whole rows as fit before it, the first of them at the
    /// view's top, and going up at the top itself (`BasicListUI.adjustScrollPositionIfNecessary`).
    pub fn scroll_to_moved_row(&mut self, row: isize, forwards: bool) {
        let (top, bottom) = (self.row_top(row), self.row_top(row + 1));
        if top >= self.offset && bottom <= self.offset + self.height {
            self.scroll_rows_to_visible(row, row);
        } else {
            let start = if forwards { self.row_top(self.first_whole_row(bottom).min(row)) } else { top };
            self.scroll_span_to_visible(start, start + self.height);
        }
    }

    /// `JTable.changeSelection`'s autoscroll: the row's cell brought into view.
    pub fn scroll_row_to_visible(&mut self, row: usize) {
        self.scroll_rows_to_visible(row as isize, row as isize);
    }
}

/// `JTable.changeSelection` for the cell at `row` and `column` of a table that selects rows, one or with `multiple` several. Its
/// columns are selected along with them; they show nowhere, but a cell is the selected one only if its row and column are alone.
pub fn change_cell(
    rows: &mut ListSelection,
    columns: &mut ListSelection,
    (row, column): (usize, usize),
    (toggle, extend): (bool, bool),
    multiple: bool,
) {
    let is_selected = rows.contains(row);
    let anchor_selected = columns.anchor().is_some() && rows.anchor().is_some_and(|anchor| rows.contains(anchor));
    for (selection, index) in [(columns, column), (rows, row)] {
        match multiple {
            true => selection.change_cell(index, toggle, extend, is_selected, anchor_selected),
            false => selection.change_single_cell(index, toggle, extend, is_selected, anchor_selected),
        }
    }
}

/// `JTable.changeSelection` with the table's autoscroll: the selection a click on `row` makes
/// (`ListSelection::change`), and the row's cell brought into view.
pub fn change_selection(selection: &mut ListSelection, viewport: &mut Viewport, row: usize, toggle: bool, extend: bool) {
    selection.change(row, toggle, extend);
    viewport.scroll_row_to_visible(row);
}

/// Performs a table's action (`TableKey`'s, or a keymap action's through `scrolling_action`) on
/// its selection and view. Returns whether the action is one of a table's.
pub fn perform(action: &str, selection: &mut ListSelection, viewport: &mut Viewport) -> bool {
    match action {
        "selectPreviousRow" => move_by(selection, viewport, -1),
        "selectNextRow" => move_by(selection, viewport, 1),
        "scrollUp" => move_page_up(selection, viewport),
        "scrollDown" => move_page_down(selection, viewport),
        "selectFirstRow" | "MOVE_HOME" => move_home(selection, viewport),
        "selectLastRow" | "MOVE_END" => move_end(selection, viewport),
        "selectAll" => selection.select_all(viewport.rows),
        "selectPreviousRowExtendSelection" => extend_by(selection, viewport, -1),
        "selectNextRowExtendSelection" => extend_by(selection, viewport, 1),
        "scrollUpChangeSelection" => change_by_page(selection, viewport, false, false),
        "scrollDownChangeSelection" => change_by_page(selection, viewport, true, false),
        "scrollUpExtendSelection" => change_by_page(selection, viewport, false, true),
        "scrollDownExtendSelection" => change_by_page(selection, viewport, true, true),
        "selectFirstRowExtendSelection" => extend_by(selection, viewport, -(viewport.rows as isize)),
        "selectLastRowExtendSelection" => extend_by(selection, viewport, viewport.rows as isize),
        _ => return false,
    }
    true
}

/// What a key does in a list (`ScrollingUtil.installActions`, `BasicListUI`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyMove {
    /// To the row before (-1) or after (1), from an end on at the other.
    Cyclic(isize),
    /// An action of `perform`.
    Action(&'static str),
}

impl KeyMove {
    /// What `stroke` does. Shift extends the selection where `multiple` rows can be selected.
    pub fn of(stroke: &gpui::Keystroke, multiple: bool, cx: &gpui::App) -> Option<Self> {
        // `ListMoveUpAction` and the others have the editor's shortcuts, Ctrl+N on macOS too.
        let editor = [("EditorUp", "up"), ("EditorDown", "down"), ("EditorPageUp", "pageup"), ("EditorPageDown", "pagedown")];
        let shortcut = editor.into_iter().find(|(id, _)| crate::popup_menu::ActionKeystrokes::matches(id, stroke, cx));
        let gpui::Modifiers { shift, control, alt, platform, .. } = stroke.modifiers;
        let (key, shift) = match shortcut {
            Some((_, key)) => (key, false),
            None if multiple && !shift && stroke.key == "a" && stroke.modifiers.secondary(cx) => return Some(Self::Action("selectAll")),
            None if alt || platform || control => return None,
            None => (stroke.key.as_str(), shift),
        };
        Some(match (key, shift) {
            ("up", false) => Self::Cyclic(-1),
            ("down", false) => Self::Cyclic(1),
            ("home", false) => Self::Action("selectFirstRow"),
            ("end", false) => Self::Action("selectLastRow"),
            ("pageup", false) => Self::Action("scrollUp"),
            ("pagedown", false) => Self::Action("scrollDown"),
            ("up", true) if multiple => Self::Action("selectPreviousRowExtendSelection"),
            ("down", true) if multiple => Self::Action("selectNextRowExtendSelection"),
            ("home", true) if multiple => Self::Action("selectFirstRowExtendSelection"),
            ("end", true) if multiple => Self::Action("selectLastRowExtendSelection"),
            ("pageup", true) if multiple => Self::Action("scrollUpExtendSelection"),
            ("pagedown", true) if multiple => Self::Action("scrollDownExtendSelection"),
            _ => return None,
        })
    }

    pub fn apply(self, selection: &mut ListSelection, viewport: &mut Viewport) {
        match self {
            Self::Cyclic(direction) => move_cyclic(selection, viewport, direction),
            Self::Action(action) => _ = perform(action, selection, viewport),
        }
    }
}

/// `ScrollingUtil._move` without cycling (`installActions(table, false)`): the row next to the
/// lead in the direction, alone, unless the lead is at that end.
fn move_by(selection: &mut ListSelection, viewport: &mut Viewport, direction: isize) {
    if viewport.rows == 0 {
        return;
    }
    let index = selection.lead().map_or(-1, |lead| lead as isize) + direction;
    if index < 0 || index >= viewport.rows as isize {
        return;
    }
    viewport.ensure_index_visible(index, direction);
    selection.set_interval(index as usize, index as usize);
}

/// `ScrollingUtil._move`: past an end it goes on at the other, if that is on (`UISettings.cycleScrolling`).
pub fn move_cyclic(selection: &mut ListSelection, viewport: &mut Viewport, direction: isize) {
    if viewport.rows == 0 {
        return;
    }
    let index = selection.lead().map_or(-1, |lead| lead as isize) + direction;
    let last = viewport.rows as isize - 1;
    if !(0..=last).contains(&index) && !crate::advanced_settings::CYCLIC_SCROLLING.is_on() {
        return;
    }
    let index = if index < 0 {
        last
    } else if index > last {
        0
    } else {
        index
    };
    viewport.ensure_index_visible(index, direction);
    selection.set_interval(index as usize, index as usize);
}

/// `ScrollingUtil.moveHome`.
fn move_home(selection: &mut ListSelection, viewport: &mut Viewport) {
    if viewport.rows == 0 {
        return;
    }
    selection.set_interval(0, 0);
    viewport.ensure_index_visible(0, 0);
}

/// `ScrollingUtil.moveEnd`.
fn move_end(selection: &mut ListSelection, viewport: &mut Viewport) {
    if viewport.rows == 0 {
        return;
    }
    let index = viewport.rows - 1;
    selection.set_interval(index, index);
    viewport.ensure_index_visible(index as isize, 0);
}

/// `ScrollingUtil.movePageUp`: a view less one row up from the first selected row, the view
/// scrolled by as much.
fn move_page_up(selection: &mut ListSelection, viewport: &mut Viewport) {
    let visible = viewport.visible_row_count();
    if visible <= 0 {
        return move_home(selection, viewport);
    }
    let step = visible - 1;
    let index = (selection.min().map_or(-1, |min| min as isize) - step).max(0);
    let top = (viewport.leading_row() - step).max(0);
    scroll_after_page_move(selection, viewport, top, top + visible - 1, index);
}

/// `ScrollingUtil.movePageDown`.
fn move_page_down(selection: &mut ListSelection, viewport: &mut Viewport) {
    let visible = viewport.visible_row_count();
    if visible <= 0 {
        return move_end(selection, viewport);
    }
    let step = visible - 1;
    let top = viewport.leading_row() + step;
    let index = (selection.min().map_or(-1, |min| min as isize) + step).min(viewport.rows as isize - 1);
    scroll_after_page_move(selection, viewport, top, top + visible - 1, index);
}

/// `ScrollingUtil._scrollAfterPageMove`.
fn scroll_after_page_move(selection: &mut ListSelection, viewport: &mut Viewport, top: isize, bottom: isize, index: isize) {
    if index < 0 {
        return;
    }
    viewport.scroll_rows_to_visible(top, bottom.min(viewport.rows as isize - 1));
    selection.set_interval(index as usize, index as usize);
    if viewport.is_list {
        viewport.scroll_row_to_visible(index as usize);
    } else {
        viewport.ensure_index_visible(index, 0);
    }
}

/// `BasicTableUI`'s moves: the lead moved by `rows` within the table and its cell brought into view, with the rows from the
/// anchor to it selected if it extends the selection (`changeSelection`).
fn change_by(selection: &mut ListSelection, viewport: &mut Viewport, rows: isize, extend: bool) {
    if viewport.rows == 0 {
        return;
    }
    let lead = selection.lead().map_or(-1, |lead| lead as isize);
    let row = (lead + rows).clamp(0, viewport.rows as isize - 1) as usize;
    selection.change(row, false, extend);
    if viewport.is_list {
        viewport.scroll_to_moved_row(row as isize, rows > 0);
    } else {
        viewport.scroll_row_to_visible(row);
    }
}

fn extend_by(selection: &mut ListSelection, viewport: &mut Viewport, rows: isize) {
    change_by(selection, viewport, rows, true);
}

/// Page Down or Page Up in a `JList` without `ScrollingUtil`'s actions, or extending the selection.
pub fn page_list(selection: &mut ListSelection, viewport: &mut Viewport, forwards: bool, extend: bool) {
    if viewport.rows == 0 {
        return;
    }
    let row = viewport.list_page_row(selection.lead().map_or(-1, |lead| lead as isize), forwards);
    selection.change(row as usize, false, extend);
    viewport.scroll_to_moved_row(row, forwards);
}

/// `BasicTableUI`'s page moves: the lead moved by the viewport's height, at least a row.
fn change_by_page(selection: &mut ListSelection, viewport: &mut Viewport, forwards: bool, extend: bool) {
    if viewport.rows == 0 {
        return;
    }
    let lead = selection.lead().map_or(-1, |lead| lead as isize);
    if viewport.is_list {
        return page_list(selection, viewport, forwards, extend);
    }
    let top = viewport.row_top(lead);
    let y = if forwards { top + viewport.height.max(viewport.row_height) } else { top - viewport.height };
    let row = match viewport.row_at(y) {
        Some(row) => row as isize,
        None if forwards => viewport.rows as isize,
        None => -1,
    };
    change_by(selection, viewport, row - lead, extend);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport(offset: f32, rows: usize) -> Viewport {
        // 10 rows of 26 pixels show in part or whole in a 250-pixel viewport.
        Viewport { offset, height: 250., row_height: 26., rows, is_list: false, inset: 0., bar_room: 0., ends: None }
    }

    #[test]
    fn a_page_in_a_list_shows_just_the_row_it_goes_to() {
        // 11 rows with a bar over their end, as the paste dialog has them.
        let view = Viewport { offset: 165., height: 121., row_height: 24., rows: 11, is_list: true, inset: 4., bar_room: 14., ends: None };
        let (mut selection, mut list) = (ListSelection::single(10), view);
        perform("scrollUp", &mut selection, &mut list);
        assert_eq!((selection.min(), list.offset), (Some(6), 65.));
    }

    #[test]
    fn a_page_moves_a_table_by_its_view() {
        // What a `JTable` of 100 rows does from a row at a view's offset: twice down, then three times up.
        let pages = |height: f32, lead: usize, offset: f32| {
            let mut view = Viewport { offset, height, row_height: 24., rows: 100, is_list: false, inset: 0., bar_room: 0., ends: None };
            let mut selection = ListSelection::single(lead);
            ["Down", "Down", "Up", "Up", "Up"].map(|direction| {
                perform(&format!("scroll{direction}ChangeSelection"), &mut selection, &mut view);
                assert_eq!(selection.min(), selection.lead());
                (selection.lead().unwrap(), view.offset)
            })
        };
        assert_eq!(pages(118., 0, 0.), [(4, 2.), (8, 98.), (3, 72.), (0, 0.), (0, 0.)]);
        assert_eq!(pages(250., 50, 974.), [(60, 1214.), (70, 1454.), (59, 1416.), (48, 1152.), (37, 888.)]);
        assert_eq!(pages(263., 97, 2089.), [(99, 2137.), (99, 2137.), (88, 2112.), (77, 1848.), (66, 1584.)]);
        assert_eq!(pages(20., 97, 2328.)[..2], [(98, 2352.), (99, 2376.)]);
    }

    #[test]
    fn a_filtered_list_moves_from_where_it_was() {
        // What a `JList` 87 pixels high does as the first of `rows` rows is selected.
        let select = |offset: f32, rows: usize| {
            let mut view = Viewport { offset, height: 87., row_height: 24., rows, is_list: true, inset: 4., bar_room: 14., ends: None };
            view.ensure_index_visible(0, 0);
            view.offset
        };
        assert_eq!([select(0., 11), select(4., 9), select(51., 9), select(165., 9)], [3., 4., 4., 0.]);
    }

    #[test]
    fn a_page_extends_a_list_by_whole_rows() {
        let page = |lead: usize, offset: f32, forwards: bool| {
            let (rows, height) = (11, 121.);
            let mut view = Viewport { offset, height, row_height: 24., rows, is_list: true, inset: 4., bar_room: 14., ends: None };
            let mut selection = ListSelection::single(lead);
            change_by_page(&mut selection, &mut view, forwards, true);
            (selection.lead().unwrap(), view.offset)
        };
        // What a `JList` of these rows does.
        let down = [(0, 0., 3, 0.), (6, 65., 10, 148.), (6, 100., 8, 113.), (6, 148., 10, 161.), (4, 20., 8, 100.), (8, 100., 10, 148.)];
        for (lead, offset, to, scrolled) in down {
            assert_eq!(page(lead, offset, true), (to, scrolled));
        }
        let up = [(0, 0., 0, 0.), (6, 65., 2, 52.), (6, 100., 4, 100.), (6, 148., 2, 52.), (4, 20., 0, 4.), (10, 165., 6, 148.)];
        for (lead, offset, to, scrolled) in up {
            assert_eq!(page(lead, offset, false), (to, scrolled));
        }
    }

    #[test]
    fn rows_of_different_heights_scroll_into_view() {
        let ends = Some([100., 250., 300., 500.].into());
        let mut view = Viewport { offset: 0., height: 200., row_height: 1., rows: 4, is_list: false, inset: 4., bar_room: 0., ends };
        assert_eq!(view.visible_rows(), Some((0, 1)));
        view.scroll_rows_to_visible(2, 2);
        assert_eq!(view.offset, 104.);
        view.scroll_rows_to_visible(3, 3);
        assert_eq!(view.offset, 304.);
        assert_eq!(view.visible_rows(), Some((3, 3)));
        view.scroll_rows_to_visible(0, 0);
        assert_eq!(view.offset, 4.);
    }

    #[test]
    fn clicks_select_toggle_and_extend() {
        let mut selection = ListSelection::new();
        selection.change(2, false, false);
        selection.change(5, false, true);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [2, 3, 4, 5]);
        assert_eq!((selection.anchor(), selection.lead()), (Some(2), Some(5)));
        selection.change(3, true, false);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [2, 4, 5]);
        assert_eq!(selection.anchor(), Some(3));
        // The anchor is unselected now: extending with the toggle removes the range.
        selection.change(5, true, true);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [2]);
        selection.change(7, true, false);
        selection.change(9, true, true);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [2, 7, 8, 9]);
        assert_eq!(selection.shape(7), RowShape::Top);
        assert_eq!(selection.shape(8), RowShape::Middle);
        assert_eq!(selection.shape(9), RowShape::Bottom);
        assert_eq!(selection.shape(2), RowShape::Single);
    }

    #[test]
    fn moves_keep_padding_and_page_by_a_view() {
        let mut selection = ListSelection::single(0);
        let mut view = viewport(0., 66);
        assert_eq!(view.visible_row_count(), 10);
        for _ in 0..8 {
            perform("selectNextRow", &mut selection, &mut view);
        }
        // Row 8 with two rows below it in view: rows 0 to 10 end at 286.
        assert_eq!(selection.lead(), Some(8));
        assert_eq!(view.offset, 286. - 250.);
        let mut selection = ListSelection::single(0);
        let mut view = viewport(0., 66);
        perform("scrollDown", &mut selection, &mut view);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [9]);
        perform("MOVE_END", &mut selection, &mut view);
        assert_eq!(selection.lead(), Some(65));
        assert_eq!(view.offset, 66. * 26. - 250.);
        // No lead: up does nothing, down selects the first row.
        let mut selection = ListSelection::new();
        perform("selectPreviousRow", &mut selection, &mut view);
        assert!(selection.is_empty());
        perform("selectNextRow", &mut selection, &mut view);
        assert_eq!(selection.lead(), Some(0));
    }

    /// The reference's log after each key, from row 0 in a 246-pixel viewport: the selected row
    /// and the view's offset.
    #[test]
    fn keys_match_the_reference() {
        let mut selection = ListSelection::single(0);
        let mut view =
            Viewport { offset: 0., height: 246., row_height: 26., rows: 66, is_list: false, inset: 0., bar_room: 0., ends: None };
        for _ in 0..7 {
            perform("selectNextRow", &mut selection, &mut view);
        }
        let all: Vec<usize> = (0..66).collect();
        let steps: [(&str, &[usize], f32); 14] = [
            ("selectNextRow", &[8], 40.),
            ("scrollDown", &[17], 338.),
            ("scrollDown", &[26], 572.),
            ("scrollUp", &[17], 338.),
            ("selectPreviousRow", &[16], 338.),
            ("MOVE_END", &[65], 1470.),
            ("MOVE_HOME", &[0], 0.),
            ("selectNextRowExtendSelection", &[0, 1], 0.),
            ("selectNextRowExtendSelection", &[0, 1, 2], 0.),
            ("selectNextRowExtendSelection", &[0, 1, 2, 3], 0.),
            ("scrollDownExtendSelection", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12], 92.),
            ("scrollUpExtendSelection", &[0, 1, 2], 52.),
            ("scrollUpExtendSelection", &[0], 0.),
            ("selectAll", &all, 0.),
        ];
        for (action, rows, offset) in steps {
            perform(action, &mut selection, &mut view);
            assert_eq!((selection.rows().collect::<Vec<_>>().as_slice(), view.offset), (rows, offset), "{action}");
        }
        perform("selectLastRowExtendSelection", &mut selection, &mut view);
        assert_eq!((selection.len(), selection.anchor(), selection.lead(), view.offset), (66, Some(0), Some(65), 1470.));
        perform("selectFirstRow", &mut selection, &mut view);
        assert_eq!((selection.rows().collect::<Vec<_>>(), view.offset), (vec![0], 0.));
    }

    #[test]
    fn extending_keys_select_from_the_anchor() {
        let mut selection = ListSelection::single(3);
        let mut view = viewport(0., 66);
        perform("selectNextRowExtendSelection", &mut selection, &mut view);
        perform("selectNextRowExtendSelection", &mut selection, &mut view);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [3, 4, 5]);
        perform("selectFirstRowExtendSelection", &mut selection, &mut view);
        assert_eq!(selection.rows().collect::<Vec<_>>(), [0, 1, 2, 3]);
        perform("selectAll", &mut selection, &mut view);
        assert_eq!(selection.len(), 66);
        assert_eq!((selection.anchor(), selection.lead()), (Some(3), Some(0)));
    }

    /// What the reference's lists and tables did with clicks on the rows, with the menu shortcut key and Shift.
    #[test]
    fn clicks_select_as_in_the_reference() {
        const PLAIN: (bool, bool) = (false, false);
        const TOGGLE: (bool, bool) = (true, false);
        const EXTEND: (bool, bool) = (false, true);
        const BOTH: (bool, bool) = (true, true);
        type Clicks<'a> = &'a [(usize, (bool, bool), &'a [usize], usize, usize)];
        let several: Clicks = &[
            (2, PLAIN, &[2], 2, 2),
            (5, EXTEND, &[2, 3, 4, 5], 5, 2),
            (3, TOGGLE, &[2, 4, 5], 3, 3),
            (0, BOTH, &[4, 5], 0, 3),
            (6, EXTEND, &[3, 4, 5, 6], 6, 3),
            (1, PLAIN, &[1], 1, 1),
            (4, TOGGLE, &[1, 4], 4, 4),
            (6, BOTH, &[1, 4, 5, 6], 6, 4),
            (2, BOTH, &[1, 2, 3, 4, 5, 6], 2, 4),
            (5, TOGGLE, &[1, 2, 3, 4, 6], 5, 5),
            (3, BOTH, &[1, 2, 6], 3, 5),
        ];
        let single: Clicks = &[
            (1, PLAIN, &[1], 1, 1),
            (1, TOGGLE, &[], 1, 1),
            (1, TOGGLE, &[1], 1, 1),
            (3, TOGGLE, &[3], 3, 3),
            (5, EXTEND, &[5], 5, 5),
            (5, BOTH, &[5], 5, 5),
            (5, TOGGLE, &[], 5, 5),
            (2, BOTH, &[], 2, 5),
            (2, EXTEND, &[2], 2, 2),
        ];
        for (is_single, clicks) in [(false, several), (true, single)] {
            let mut selection = ListSelection::new();
            for &(row, (toggle, extend), selected, lead, anchor) in clicks {
                if is_single {
                    selection.change_single(row, toggle, extend);
                } else {
                    selection.change(row, toggle, extend);
                }
                let state = (selection.rows().collect::<Vec<_>>(), selection.lead(), selection.anchor());
                assert_eq!(state, (selected.to_vec(), Some(lead), Some(anchor)), "a click on {row}, toggle {toggle}, extend {extend}");
            }
        }
    }
}
