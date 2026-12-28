// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/RowsDnDSupport.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/Highlighters.java (FilledRectangleHighlighter)

//! Dragging a row of a table or a list onto another one, whose places they then exchange (`RowsDnDSupport.install`, which a
//! toolbar with Up and Down buttons brings along). A line shows at the other row; nothing follows the pointer.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, DragMoveEvent, EntityId, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};

use crate::{UiSettings, drop_target};

/// The highlighter's height.
const LINE: f32 = 2.;

/// Whether two rows can change places (`EditableModel.canExchangeRows`).
pub(crate) type MayExchange = dyn Fn(usize, usize, &App) -> bool;

/// `RowDragInfo`.
struct DraggedRow {
    owner: EntityId,
    row: usize,
}

/// What follows the pointer: nothing (`DnDManagerImpl.EMPTY_IMAGE`).
struct NoImage {
    _keys: Subscription,
}

impl Render for NoImage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// How the rows of a table or a list are dragged, and what a drag has come to.
#[derive(Default)]
pub(crate) struct RowDragging {
    may_exchange: Option<Rc<MayExchange>>,
    /// The row that has the line, and whether it is below the row.
    line: Option<(usize, bool)>,
    accepted: bool,
    pointer: Point<Pixels>,
    scrolling: Option<gpui::Task<()>>,
}

impl RowDragging {
    pub(crate) fn set(&mut self, may_exchange: impl Fn(usize, usize, &App) -> bool + 'static) {
        self.may_exchange = Some(Rc::new(may_exchange));
    }

    /// Whether rows can be dragged at all (`setDragEnabled`), with whatever key. A press on them then selects no others as it goes on.
    pub(crate) fn is_on(&self) -> bool {
        self.may_exchange.is_some()
    }

    #[cfg(test)]
    pub(crate) fn line(&self) -> Option<(usize, bool)> {
        self.line
    }
}

/// A table or a list with rows to drag.
pub(crate) trait RowOwner: 'static + Sized {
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
    /// The room left and right of the rows in the view.
    fn row_sides(&self, _: &App) -> (Pixels, Pixels) {
        Default::default()
    }
    /// `exchangeRows` and `setSelectedRow`.
    fn exchange_rows(&mut self, row: usize, other: usize, cx: &mut Context<Self>);
}

/// Whether a press on a row that goes on drags it.
pub(crate) fn drags<T: RowOwner>(owner: &T, window: &Window, cx: &App) -> bool {
    owner.row_dragging().is_on() && owner.takes_rows() && UiSettings::may_drag(window, cx)
}

/// Lets a row be dragged.
pub(crate) fn draggable<T: RowOwner>(owner: &T, row: usize, element: Stateful<Div>, window: &Window, cx: &mut Context<T>) -> Stateful<Div> {
    if !drags(owner, window, cx) {
        return element;
    }
    let this = cx.weak_entity();
    element.on_drag(DraggedRow { owner: cx.entity_id(), row }, move |_, _, _, cx| {
        this.update(cx, |this, _| {
            let dragging = this.row_dragging_mut();
            (dragging.line, dragging.accepted) = (None, false);
        })
        .ok();
        cx.new(|cx| NoImage { _keys: drop_target::ends_with_escape(cx) })
    })
}

/// Lets the rows be dropped on the table or the list.
pub(crate) fn droppable<T: RowOwner>(owner: &T, element: Stateful<Div>, cx: &mut Context<T>) -> Stateful<Div> {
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
            let other = this.row_under(window.mouse_position(), cx).filter(|_| drag.owner == id);
            if let Some(other) = other.filter(|&other| other != drag.row && may_exchange(this, drag.row, other, cx)) {
                this.exchange_rows(drag.row, other, cx);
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

fn may_exchange<T: RowOwner>(owner: &T, row: usize, other: usize, cx: &App) -> bool {
    owner.takes_rows() && owner.row_dragging().may_exchange.as_ref().is_some_and(|may| may(row, other, cx))
}

/// `DnDTargetChecker.update`.
fn dragged_over<T: RowOwner>(this: &mut T, row: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<T>) {
    let inside = this.rows_view().0.contains(&position);
    let (accepted, line) = match this.row_under(position, cx).filter(|_| inside && this.takes_rows()) {
        // The row itself has no line of its own, and leaves the last one.
        Some(over) if over == row => (true, this.row_dragging().line),
        Some(over) if may_exchange(this, row, over, cx) => (true, Some((over, row < over))),
        _ => (false, None),
    };
    let dragging = this.row_dragging_mut();
    dragging.accepted = accepted;
    dragging.pointer = position;
    if dragging.line != line {
        dragging.line = line;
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

/// The line at the row under the pointer, in the rows' view and over everything in the frame.
pub(crate) fn drop_line<T: RowOwner>(owner: &T, cx: &App) -> Option<AnyElement> {
    let (row, below) = owner.row_dragging().line.filter(|_| cx.has_active_drag())?;
    let (top, height) = owner.row_extent(row, cx);
    let top = if below { top + height - LINE } else { top };
    let (left, right) = owner.row_sides(cx);
    let line = div().w(owner.rows_view().0.size.width - left - right).h(px(LINE)).bg(drop_target::border_color(cx));
    Some(div().absolute().left(left).top(px(top)).child(gpui::deferred(line)).into_any_element())
}
