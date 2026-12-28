// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/table/JBTable.java
// (JBTableHeader, InvisibleResizableHeader, MyBasicTableHeaderUI).

//! Moving and resizing a table's columns by dragging in its header, or over its rows as a
//! `JBTable` with an `InvisibleResizableHeader` does: that table hands its presses, drags and moves
//! to the hidden header's `BasicTableHeaderUI` handler as if they were in the header.
//!
//! In a header ([`HeaderDrag::press_header`]):
//!
//! - A press within `RESIZE_AREA` of an edge resizes the column that the edge ends, and a double
//!   click there fits it to its content ([`column_to_pack`]).
//! - A press elsewhere picks the column up, and a drag moves it at once.
//!
//! Over the rows ([`HeaderDrag::press`]):
//!
//! - A press within `RESIZE_AREA` of an edge between columns resizes the column left of it; the
//!   cursor shows it before the press. The columns after it give or take the difference, as a
//!   `JTable` in `AUTO_RESIZE_SUBSEQUENT_COLUMNS` shares it, each down to its minimum.
//! - A press elsewhere and a drag that goes mostly sideways (three times as far across as down)
//!   moves the column: it follows the pointer, and once past half its neighbor's width the two
//!   change places. A column that can't move doesn't, and dragging toward one stops the drag.
//! - Presses at the table's right edge and on a column that can't move or resize do nothing.

/// `JBTable.COLUMN_RESIZE_AREA_WIDTH`: how far from a column's edge a press resizes it.
pub const RESIZE_AREA: f32 = 3.;
/// A `TableColumn`'s default minimum width.
pub const MIN_COLUMN_WIDTH: f32 = 15.;

/// A column as the drag sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnSpec {
    pub width: f32,
    /// `canMoveOrResizeColumn`.
    pub movable: bool,
    /// `TableColumn.getResizable`. A press on the edge of one that isn't moves the column under it.
    pub resizable: bool,
    /// `getMinWidth` and `getMaxWidth`.
    pub limits: (f32, f32),
}

impl ColumnSpec {
    /// A column that moves and takes any width a `TableColumn` does unless told otherwise.
    pub fn new(width: f32) -> Self {
        Self { width, movable: true, resizable: true, limits: (MIN_COLUMN_WIDTH, i32::MAX as f32) }
    }
}

/// What a press over the rows started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    /// Resizing the column at view index `column`: its width follows the pointer's x less
    /// `offset`.
    Resize { column: usize, offset: f32 },
    /// Moving the column now at view index `column`, `distance` from its place: the pointer's x
    /// less `offset`. Nothing moves until the drag has gone sideways (`started`).
    Move { column: usize, offset: f32, distance: f32, started: bool },
}

/// A change a drag makes to the columns.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// The columns' new widths, by view index.
    Widths(Vec<f32>),
    /// The column at `from` moved to `to`.
    Moved { from: usize, to: usize },
}

/// The drag in progress over a table's rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeaderDrag {
    gesture: Option<Gesture>,
    start: (f32, f32),
}

/// The columns' left edges, from the table's left.
fn lefts(columns: &[ColumnSpec]) -> Vec<f32> {
    let mut x = 0.;
    columns
        .iter()
        .map(|column| {
            let left = x;
            x += column.width;
            left
        })
        .collect()
}

/// `columnAtPoint`: the column under `x`, the last one for a point past them.
pub fn column_at(columns: &[ColumnSpec], x: f32) -> Option<usize> {
    if x < 0. || columns.is_empty() {
        return None;
    }
    let mut right = 0.;
    for (index, column) in columns.iter().enumerate() {
        right += column.width;
        if x < right {
            return Some(index);
        }
    }
    None
}

/// `BasicTableHeaderUI.getResizingColumn`: the column a press at `x` resizes, if it is within
/// `RESIZE_AREA` of an edge: the column the edge ends, the one left of a column's left edge.
pub fn resizing_column(columns: &[ColumnSpec], x: f32) -> Option<usize> {
    let index = column_at(columns, x)?;
    let left = lefts(columns)[index];
    let width = columns[index].width;
    if x >= left + RESIZE_AREA && x < left + width - RESIZE_AREA {
        return None;
    }
    let middle = left + width / 2.;
    if x < middle { index.checked_sub(1) } else { Some(index) }
}

/// `JBTableHeader.getColumnToPack`: the column that a double click at `x` fits to its content. The
/// first column's left edge fits the first column.
pub fn column_to_pack(columns: &[ColumnSpec], x: f32) -> Option<usize> {
    let index = column_at(columns, x)?;
    let left = lefts(columns)[index];
    if x - left < RESIZE_AREA {
        return Some(index.saturating_sub(1));
    }
    (left + columns[index].width - x < RESIZE_AREA).then_some(index)
}

/// Whether a point is on the table's right edge, which neither moves nor resizes (`isOnBorder`).
fn on_border(table_width: f32, x: f32) -> bool {
    (table_width - x).abs() <= RESIZE_AREA
}

impl HeaderDrag {
    pub fn gesture(&self) -> Option<Gesture> {
        self.gesture
    }

    /// The column being moved and how far it is from its place, once the drag has started.
    pub fn moving(&self) -> Option<(usize, f32)> {
        match self.gesture {
            Some(Gesture::Move { column, distance, started: true, .. }) => Some((column, distance)),
            _ => None,
        }
    }

    /// Whether a drag is resizing or moving a column, for the cursor.
    pub fn resizing(&self) -> bool {
        matches!(self.gesture, Some(Gesture::Resize { .. }))
    }

    /// A press at `(x, y)` from the table's top left: a resize near an edge, otherwise a move of
    /// the column under it, unless the column can't move or resize or the press is at the table's
    /// right edge.
    pub fn press(&mut self, columns: &[ColumnSpec], table_width: f32, x: f32, y: f32) {
        self.gesture = None;
        let Some(index) = column_at(columns, x) else { return };
        if on_border(table_width, x) || !columns[index].movable {
            return;
        }
        self.start = (x, y);
        self.gesture = Some(match resizing_column(columns, x).filter(|&column| columns[column].movable && columns[column].resizable) {
            Some(column) => Gesture::Resize { column, offset: x - columns[column].width },
            None => Gesture::Move { column: index, offset: x, distance: 0., started: false },
        });
    }

    /// A press at `x` in a header that shows (`BasicTableHeaderUI`): a resize near an edge if the
    /// header `resizes` its columns, otherwise a move if it `reorders` them, which needs no
    /// sideways start.
    pub fn press_header(&mut self, columns: &[ColumnSpec], (reorders, resizes): (bool, bool), x: f32) {
        self.start = (x, 0.);
        let resized = resizing_column(columns, x).filter(|&column| resizes && columns[column].resizable);
        self.gesture = match (resized, column_at(columns, x)) {
            (Some(column), _) => Some(Gesture::Resize { column, offset: x - columns[column].width }),
            (None, Some(column)) if reorders => Some(Gesture::Move { column, offset: x, distance: 0., started: true }),
            _ => None,
        };
    }

    /// A drag to `(x, y)`: the change to the columns, if any. A move starts only once the drag
    /// goes three times as far across as down and still over the pressed column
    /// (`isDraggingEnabled`); dragging toward a column that can't move ends it.
    pub fn drag(&mut self, columns: &[ColumnSpec], table_width: f32, x: f32, y: f32) -> Option<Change> {
        let gesture = self.gesture?;
        match gesture {
            Gesture::Resize { column, offset } => Some(Change::Widths(resize_subsequent(columns, column, x - offset))),
            Gesture::Move { column, offset, started, .. } => {
                if !started {
                    let clamped = x.clamp(0., (table_width - 1.).max(0.));
                    let same_column = column_at(columns, clamped) == Some(column);
                    let (dx, dy) = ((x - self.start.0).abs(), (y - self.start.1).abs());
                    if on_border(table_width, x) || !(dx >= 3. * dy && same_column) {
                        return None;
                    }
                }
                // `BasicTableHeaderUI.MouseInputHandler.mouseDragged`.
                let mut offset = offset;
                let mut distance = x - offset;
                let direction = if distance < 0. { -1 } else { 1 };
                let target = column as isize + direction;
                let mut moved = None;
                let mut at = column;
                if (0..columns.len() as isize).contains(&target) {
                    let target = target as usize;
                    // `JBTable`: a drag toward a column that can't move is cancelled.
                    if !columns[target].movable {
                        self.release();
                        return None;
                    }
                    let width = columns[target].width;
                    if distance.abs() > (width as i32 / 2) as f32 {
                        offset += direction as f32 * width;
                        distance -= direction as f32 * width;
                        moved = Some(Change::Moved { from: column, to: target });
                        at = target;
                    }
                }
                self.gesture = Some(Gesture::Move { column: at, offset, distance, started: true });
                moved
            }
        }
    }

    /// The button's release ends the drag (`mouseReleased`: the dragged distance back to 0).
    pub fn release(&mut self) {
        self.gesture = None;
    }
}

/// `JTable.doLayout` while a column is resized, in `AUTO_RESIZE_SUBSEQUENT_COLUMNS`: the widths
/// with the column at `column` set to `width` within its limits and the columns after it sharing
/// the difference, each in proportion to the room it has within its own, the shares rounded as
/// they go so they add up; what they can't take or give stays with the resized column.
/// The last column has none after it, so it keeps its width.
pub fn resize_subsequent(columns: &[ColumnSpec], column: usize, width: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = columns.iter().map(|column| column.width).collect();
    let after = column + 1..widths.len();
    if after.is_empty() {
        return widths;
    }
    let within = |(least, most): (f32, f32), width: f32| width.min(most).max(least);
    let total: f32 = widths[after.clone()].iter().sum();
    let wanted = total - (within(columns[column].limits, width) - widths[column]);
    let shared = share_width(&columns[after.clone()], wanted);
    widths[column] += total - shared.iter().sum::<f32>();
    widths.splice(after, shared);
    widths
}

/// `JTable.doLayout` for columns that would like to be as wide as they are: `total` shared among them, the difference in
/// proportion to the room each has within its limits, the shares rounded as they go so they add up.
pub fn share_width(columns: &[ColumnSpec], total: f32) -> Vec<f32> {
    let preferred: f32 = columns.iter().map(|column| column.width).sum();
    let wanted = f64::from(total);
    // Each column's range: from its minimum to its width while they shrink, from its width up to
    // its maximum while they grow.
    let bounds: Vec<(f64, f64)> = columns
        .iter()
        .map(
            |&ColumnSpec { width, limits: (least, most), .. }| {
                if total < preferred { (least.min(width), width) } else { (width, most.max(width)) }
            },
        )
        .map(|(lower, upper)| (f64::from(lower), f64::from(upper)))
        .collect();
    let mut lower_total: f64 = bounds.iter().map(|b| b.0).sum();
    let mut upper_total: f64 = bounds.iter().map(|b| b.1).sum();
    let mut remaining = wanted.min(upper_total).max(lower_total);
    let share = |(lower, upper): (f64, f64)| {
        let size = if upper_total == lower_total {
            lower
        } else {
            let fraction = (remaining - lower_total) / (upper_total - lower_total);
            (lower + fraction * (upper - lower)).round()
        };
        remaining -= size;
        lower_total -= lower;
        upper_total -= upper;
        size as f32
    };
    bounds.into_iter().map(share).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs(widths: &[f32]) -> Vec<ColumnSpec> {
        widths.iter().map(|&width| ColumnSpec::new(width)).collect()
    }

    #[test]
    fn edges_resize_the_column_they_end() {
        let columns = specs(&[100., 50., 80.]);
        assert_eq!(resizing_column(&columns, 98.), Some(0));
        assert_eq!(resizing_column(&columns, 102.), Some(0));
        assert_eq!(resizing_column(&columns, 103.), None);
        assert_eq!(resizing_column(&columns, 1.), None);
        assert_eq!(resizing_column(&columns, 148.), Some(1));
    }

    #[test]
    fn later_columns_take_the_difference() {
        let resize = |widths: &[f32], column, width| resize_subsequent(&specs(widths), column, width);
        // Widening the first column by 20 takes 10 from each of the two after it.
        assert_eq!(resize(&[100., 50., 50.], 0, 120.), vec![120., 40., 40.]);
        // Narrowing it gives the room to the next ones, split evenly and rounded.
        assert_eq!(resize(&[100., 50., 50.], 0, 91.), vec![91., 55., 54.]);
        // They go no lower than their minimum; the resized column keeps what they can't give.
        assert_eq!(resize(&[100., 20., 20.], 0, 200.), vec![110., 15., 15.]);
        assert_eq!(resize(&[100., 50.], 0, 2.), vec![15., 135.]);
        // The last column has none after it.
        assert_eq!(resize(&[100., 50.], 1, 80.), vec![100., 50.]);
    }

    #[test]
    fn columns_share_too_little_room() {
        // The one at its minimum already gives nothing, the others in proportion to what they have over theirs.
        assert_eq!(share_width(&specs(&[115., 15., 215.]), 245.), vec![82., 15., 148.]);
        assert_eq!(share_width(&specs(&[100., 50.]), 150.), vec![100., 50.]);
        assert_eq!(share_width(&specs(&[100., 50.]), 10.), vec![15., 15.]);
    }

    #[test]
    fn widths_stay_within_the_limits() {
        let mut columns = specs(&[100., 50., 50.]);
        columns[1].limits = (50., 50.);
        assert_eq!(resize_subsequent(&columns, 0, 120.), vec![120., 50., 30.]);
        assert_eq!(resize_subsequent(&columns, 1, 80.), vec![100., 50., 50.]);
        // What the later columns can't take goes back to the resized one.
        columns[2].limits = (15., 60.);
        assert_eq!(resize_subsequent(&columns, 0, 70.), vec![90., 50., 60.]);
    }

    #[test]
    fn a_header_moves_at_once() {
        let columns = specs(&[100., 60., 80.]);
        let mut drag = HeaderDrag::default();
        drag.press_header(&columns, (true, true), 120.);
        assert_eq!(drag.moving(), Some((1, 0.)));
        assert_eq!(drag.drag(&columns, 240., 121., 30.), None);
        assert_eq!(drag.moving(), Some((1, 1.)));
        drag.press_header(&columns, (true, true), 98.);
        assert!(drag.resizing());
        // An edge of a header that doesn't resize moves its column, and one that does neither
        // takes nothing.
        drag.press_header(&columns, (true, false), 98.);
        assert_eq!(drag.moving(), Some((0, 0.)));
        drag.press_header(&columns, (false, true), 120.);
        assert_eq!(drag.gesture(), None);
        drag.press_header(&columns, (true, true), 300.);
        assert_eq!(drag.gesture(), None);
    }

    #[test]
    fn a_column_of_a_fixed_width_moves_by_its_edge() {
        let mut columns = specs(&[100., 36., 80.]);
        columns[1].resizable = false;
        let press = |x: f32| {
            let mut drag = HeaderDrag::default();
            drag.press(&columns, 216., x, 5.);
            drag.gesture()
        };
        assert!(matches!(press(101.), Some(Gesture::Resize { column: 0, .. })));
        assert!(matches!(press(134.), Some(Gesture::Move { column: 1, .. })), "its own edge");
        assert!(matches!(press(138.), Some(Gesture::Move { column: 2, .. })), "and past it the next column");
    }

    #[test]
    fn a_double_click_on_an_edge_fits_a_column() {
        let columns = specs(&[100., 60.]);
        let at = [1., 50., 98., 102., 103., 159., 160.].map(|x| column_to_pack(&columns, x));
        assert_eq!(at, [Some(0), None, Some(0), Some(0), None, Some(1), None]);
    }

    #[test]
    fn a_column_moves_past_half_its_neighbor() {
        let mut columns = specs(&[100., 60., 80.]);
        let mut drag = HeaderDrag::default();
        drag.press(&columns, 240., 120., 10.);
        // Going down more than across doesn't start a move.
        assert_eq!(drag.drag(&columns, 240., 122., 20.), None);
        assert_eq!(drag.moving(), None);
        // Across: it follows the pointer, then trades places past half of the next column.
        assert_eq!(drag.drag(&columns, 240., 140., 10.), None);
        assert_eq!(drag.moving(), Some((1, 20.)));
        assert_eq!(drag.drag(&columns, 240., 161., 10.), Some(Change::Moved { from: 1, to: 2 }));
        columns.swap(1, 2);
        assert_eq!(drag.moving(), Some((2, -39.)));
        drag.release();
        assert_eq!(drag.moving(), None);
    }

    #[test]
    fn unmovable_columns_stay() {
        let mut columns = specs(&[20., 100., 60.]);
        columns[0].movable = false;
        let mut drag = HeaderDrag::default();
        drag.press(&columns, 180., 10., 5.);
        assert_eq!(drag.gesture(), None);
        drag.press(&columns, 180., 60., 5.);
        assert_eq!(drag.drag(&columns, 180., 50., 5.), None);
        // Toward the fixed column: the drag ends.
        assert_eq!(drag.gesture(), None);
    }
}
