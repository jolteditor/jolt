// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/RowsDnDSupport.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java

//! Dragging a row of a table or a list onto another one, whose places they then exchange (`RowsDnDSupport.install`, which a
//! toolbar with Up and Down buttons brings along), or into, above or below others ([`RowDrops`]). A line shows at the other row, or
//! an outline around it; nothing follows the pointer. For the rows of a tree see [`crate::tree::Dragging::rows`].
//! A view that draws its rows by hand can be a [`RowOwner`] too.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, DragMoveEvent, EntityId, InteractiveElement as _, Pixels, Point, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Window, px,
};

use crate::UiSettings;
use crate::drop_target::{self, DropPlace, LINE, NoImage};

/// Whether two rows can change places (`EditableModel.canExchangeRows`).
pub(crate) type MayExchange = dyn Fn(usize, usize, &App) -> bool;

/// Where the pointer is at the row that is nearest to it.
#[derive(Clone, Copy, Debug)]
pub struct AtRow {
    /// On the row, not above the first one or below the last.
    pub strict: bool,
    pub above_middle: bool,
    /// How far down in the row it is, as a part of the row's height.
    pub part: f32,
}

/// Where rows may be dropped at others, for rows that are known by a `K`.
pub struct RowDrops<K> {
    place: Rc<PlaceAt<K>>,
}

type PlaceAt<K> = dyn Fn(&K, &K, AtRow, &App) -> Option<DropPlace>;

impl<K> Clone for RowDrops<K> {
    fn clone(&self) -> Self {
        Self { place: self.place.clone() }
    }
}

impl<K> RowDrops<K> {
    /// A row goes into another one if that is one to drop it `into` (`isDropInto`), and else above or below it
    /// (`RowsDnDSupport.RefinedDropSupport`). The other may be the row itself.
    pub fn new(into: impl Fn(&K, &K, &App) -> bool + 'static, may_drop: impl Fn(&K, &K, DropPlace, &App) -> bool + 'static) -> Self {
        Self::placed(move |row, other, at, cx| {
            let place = if into(row, other, cx) { DropPlace::On } else { DropPlace::beside(at.above_middle) };
            may_drop(row, other, place, cx).then_some(place)
        })
    }

    /// A row goes where `place` says, which has the row, the other one, and where the pointer is there.
    pub fn placed(place: impl Fn(&K, &K, AtRow, &App) -> Option<DropPlace> + 'static) -> Self {
        Self { place: Rc::new(place) }
    }

    /// Where a row would be dropped at another one, if it can.
    pub(crate) fn place(&self, row: &K, other: &K, at: AtRow, cx: &App) -> Option<DropPlace> {
        (self.place)(row, other, at, cx)
    }
}

/// How far below its place a line between rows is, which was meant to be one above it.
pub(crate) const LINE_SHIFT: f32 = 1.;

/// What a row can do at others.
enum Rules {
    Exchange(Rc<MayExchange>),
    Drop(RowDrops<usize>),
}

/// `RowDragInfo`.
struct DraggedRow {
    owner: EntityId,
    row: usize,
}

/// How the rows of a table or a list are dragged, and what a drag has come to.
#[derive(Default)]
pub struct RowDragging {
    rules: Option<Rules>,
    /// The row with the line or the outline.
    mark: Option<(usize, DropPlace)>,
    accepted: bool,
    pointer: Point<Pixels>,
    scrolling: Option<gpui::Task<()>>,
}

impl RowDragging {
    pub(crate) fn set(&mut self, may_exchange: impl Fn(usize, usize, &App) -> bool + 'static) {
        self.rules = Some(Rules::Exchange(Rc::new(may_exchange)));
    }

    pub fn set_drops(&mut self, drops: RowDrops<usize>) {
        self.rules = Some(Rules::Drop(drops));
    }

    /// Whether rows can be dragged at all (`setDragEnabled`), with whatever key. A press on them then selects no others as it goes on.
    pub(crate) fn is_on(&self) -> bool {
        self.rules.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_accepted(&self) -> bool {
        self.accepted
    }

    #[cfg(test)]
    pub(crate) fn mark(&self) -> Option<(usize, DropPlace)> {
        self.mark
    }
}

/// A table or a list with rows to drag.
pub trait RowOwner: 'static + Sized {
    fn row_dragging(&self) -> &RowDragging;
    fn row_dragging_mut(&mut self) -> &mut RowDragging;
    /// `isEnabled`.
    fn takes_rows(&self) -> bool;
    /// The rows' view in the window, and what scrolls it.
    fn rows_view(&self) -> (Bounds<Pixels>, ScrollHandle);
    /// The row at a place in the view (`getRow`).
    fn row_under(&self, position: Point<Pixels>, cx: &App) -> Option<usize>;
    /// A row's top in the view and its height (`getCellBounds`).
    fn row_extent(&self, row: usize, cx: &App) -> (f32, f32);
    /// How the owner of the rows knows the one at a place.
    fn row_id(&self, row: usize) -> usize {
        row
    }
    /// `exchangeRows` and `setSelectedRow`. Rows with [`RowDrops`] have no use for it.
    fn exchange_rows(&mut self, _row: usize, _other: usize, _cx: &mut Context<Self>) {}
    /// `RefinedDropSupport.drop`, for rows as their owner knows them.
    fn drop_row(&mut self, row: usize, other: usize, place: DropPlace, cx: &mut Context<Self>);
}

/// Whether a press on a row that goes on drags it.
pub(crate) fn drags<T: RowOwner>(owner: &T, window: &Window, cx: &App) -> bool {
    owner.row_dragging().is_on() && owner.takes_rows() && UiSettings::may_drag(window, cx)
}

/// Lets a row be dragged.
pub fn draggable<T: RowOwner>(owner: &T, row: usize, element: Stateful<Div>, window: &Window, cx: &mut Context<T>) -> Stateful<Div> {
    if !drags(owner, window, cx) {
        return element;
    }
    let this = cx.weak_entity();
    element.on_drag(DraggedRow { owner: cx.entity_id(), row }, move |_, _, _, cx| {
        this.update(cx, |this, _| {
            let dragging = this.row_dragging_mut();
            (dragging.mark, dragging.accepted) = (None, false);
        })
        .ok();
        NoImage::new(cx)
    })
}

/// Lets the rows be dropped on the table or the list.
pub fn droppable<T: RowOwner>(owner: &T, element: Stateful<Div>, cx: &mut Context<T>) -> Stateful<Div> {
    if !owner.row_dragging().is_on() {
        return element;
    }
    let id = cx.entity_id();
    element
        .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedRow>, window, cx| {
            let drag = event.drag(cx);
            if drag.owner == id {
                dragged_over(this, drag.row, event.event.position, window, cx);
            }
        }))
        .on_drop(cx.listener(move |this, drag: &DraggedRow, window, cx| {
            let position = window.mouse_position();
            let other = this.row_under(position, cx).filter(|&other| drag.owner == id && other != drag.row);
            if let Some((other, place)) = other.and_then(|other| Some((other, place_at(this, drag.row, other, position, cx)?))) {
                match this.row_dragging().rules {
                    Some(Rules::Drop(_)) => this.drop_row(this.row_id(drag.row), this.row_id(other), place, cx),
                    _ => this.exchange_rows(drag.row, other, cx),
                }
            }
            cx.notify();
        }))
        .on_modifiers_changed(cx.listener(|this, _, window, cx| {
            UiSettings::drag_keys_changed(window, cx);
            if cx.has_active_drag() && this.row_dragging().scrolling.is_some() {
                drop_target::show_pointer(this.row_dragging().accepted, window, cx);
            }
        }))
}

/// Where a row would go at another one, if it may: above or below, in whose place, or into it.
fn place_at<T: RowOwner>(owner: &T, row: usize, other: usize, position: Point<Pixels>, cx: &App) -> Option<DropPlace> {
    let rules = owner.row_dragging().rules.as_ref().filter(|_| owner.takes_rows())?;
    let (id, other_id) = (owner.row_id(row), owner.row_id(other));
    match rules {
        Rules::Exchange(may) => may(id, other_id, cx).then(|| DropPlace::beside(other < row)),
        Rules::Drop(drops) => {
            let (top, height) = owner.row_extent(other, cx);
            let from_top = f32::from(position.y - owner.rows_view().0.top()) - top;
            let strict = from_top >= 0. && from_top < height;
            let at = AtRow { strict, above_middle: from_top < (height / 2.).floor(), part: from_top / height };
            drops.place(&id, &other_id, at, cx)
        }
    }
}

/// `DnDTargetChecker.update`.
fn dragged_over<T: RowOwner>(this: &mut T, row: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<T>) {
    let inside = this.rows_view().0.contains(&position);
    let drops = matches!(this.row_dragging().rules, Some(Rules::Drop(_)));
    let (accepted, mark) = match this.row_under(position, cx).filter(|_| inside && this.takes_rows()) {
        // The row itself has no line of its own, and leaves the last one.
        Some(over) if over == row && !drops => (true, this.row_dragging().mark),
        Some(over) => {
            let place = place_at(this, row, over, position, cx);
            (place.is_some(), place.filter(|_| over != row).map(|place| (over, place)))
        }
        None => (false, None),
    };
    let dragging = this.row_dragging_mut();
    dragging.accepted = accepted;
    dragging.pointer = position;
    if dragging.mark != mark {
        dragging.mark = mark;
        cx.notify();
    }
    if inside && dragging.scrolling.is_none() {
        dragging.scrolling = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(drop_target::SCROLL_INTERVAL).await;
                if !this.update_in(cx, scroll).unwrap_or(false) {
                    break;
                }
            }
        }));
    }
    drop_target::show_pointer(accepted, window, cx);
}

/// Scrolls while the pointer is near an edge. Whether it is still over the rows.
fn scroll<T: RowOwner>(this: &mut T, window: &mut Window, cx: &mut Context<T>) -> bool {
    let (position, (view, handle)) = (this.row_dragging().pointer, this.rows_view());
    if !cx.has_active_drag() || !view.contains(&position) {
        this.row_dragging_mut().scrolling = None;
        return false;
    }
    if drop_target::scroll_near_edges(&handle, view, position, window, cx) {
        cx.notify();
    }
    true
}

/// The line at the row under the pointer or the outline around it, in the rows' view and over everything in the frame.
pub fn drop_mark<T: RowOwner>(owner: &T, cx: &App) -> Option<AnyElement> {
    let (row, place) = owner.row_dragging().mark.filter(|_| cx.has_active_drag())?;
    let (top, height) = owner.row_extent(row, cx);
    let width = owner.rows_view().0.size.width;
    let line = |top| drop_target::line(px(0.), top, width, cx);
    Some(match (place, &owner.row_dragging().rules) {
        (DropPlace::On, _) => drop_target::outline(top, width, height, cx),
        (DropPlace::Above, Some(Rules::Drop(_))) => line(top + LINE_SHIFT),
        (DropPlace::Below, Some(Rules::Drop(_))) => line(top + height + LINE_SHIFT),
        (DropPlace::Above, _) => line(top),
        (DropPlace::Below, _) => line(top + height - LINE),
    })
}
