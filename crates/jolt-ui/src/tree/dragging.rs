// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/Highlighters.java (RectangleHighlighter, FilledRectangleHighlighter)
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/aware/DnDAwareTree.java (the row's image)
// - platform/platform-api/src/com/intellij/ide/dnd/SmoothAutoScroller.java

//! Dragging a tree's rows onto other rows, and files from other programs onto them: the image under the pointer, a window of its
//! own, the row they would drop on or beside, the pointer, and scrolling near the edges.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, CursorStyle, Div, DragMoveEvent, Entity, EventEmitter, ExternalDragPayload,
    ExternalPaths, FileDragPaths, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, px, size,
};

use super::{CellPainter, CellState, Tree, TreeId, TreeRow};
use crate::ActiveTheme as _;
use crate::UiSettings;
use crate::drag_image::{DragLook, DragWindow};

/// Where something is dropped at a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropPlace {
    On,
    Above,
    Below,
}

/// Rows dropped on another one, copied if `copy`.
#[derive(Clone, Debug)]
pub struct TreeDrop<T> {
    pub sources: Vec<T>,
    pub target: T,
    pub place: DropPlace,
    pub copy: bool,
}

/// Files from another program, or from another tree, dropped on a row.
#[derive(Clone, Debug)]
pub struct FilesDrop<T> {
    pub paths: Vec<PathBuf>,
    pub target: T,
    pub place: DropPlace,
    pub copy: bool,
}

/// What is dragged over a tree.
#[derive(Clone, Copy)]
pub enum DraggedOver<'a, T> {
    /// Rows of its own.
    Rows(&'a [T]),
    /// Files, if they are known: macOS tells those of another program only as they are dropped.
    Files(Option<&'a [PathBuf]>),
}

/// Where the pointer is at the row that is nearest to it.
#[derive(Clone, Copy, Debug)]
pub struct AtRow {
    /// On the row, not above the first one or below the last.
    pub strict: bool,
    pub above_middle: bool,
}

impl<T: TreeId> EventEmitter<TreeDrop<T>> for Tree<T> {}
impl<T: TreeId> EventEmitter<FilesDrop<T>> for Tree<T> {}

/// Draws the dragged rows, one line below the other, with their sizes.
type DrawRows<T> = dyn Fn(Vec<TreeRow<T>>, &mut Window, &mut App) -> Vec<(CellPainter, Size<f32>)>;

/// What is under the pointer during a drag, its top left at the pointer (`DnDSource.createDraggedImage`).
enum Image<T> {
    /// The cell of the pressed row (`DnDAwareTree.getDragImage`).
    PressedRow,
    /// Lines for the dragged rows.
    Rows(Rc<DrawRows<T>>),
}

type Accepts<T> = dyn Fn(&[T], &T, &App) -> bool;
/// The rows that would be dragged.
pub type Dragged<'a, T> = Box<dyn Iterator<Item = &'a T> + 'a>;
type Starts<T> = dyn for<'a> Fn(Dragged<'a, T>, &App) -> bool;
type FileOf<T> = dyn Fn(&T) -> Option<PathBuf>;
type PlaceAt<T> = dyn Fn(DraggedOver<T>, &T, AtRow, &App) -> Option<DropPlace>;

/// How a tree's rows can be dragged ([`Tree::set_dragging`]).
pub struct Dragging<T> {
    image: Image<T>,
    /// Whether rows can be dragged (`DnDSource.canStartDragging`).
    starts: Rc<Starts<T>>,
    /// Whether rows can be dropped on a row (`DnDTarget.update`).
    accepts: Rc<Accepts<T>>,
    /// Finds where rows and files can be dropped, on rows and between them.
    place_at: Option<Rc<PlaceAt<T>>>,
    /// The row to drop on has an outline (`DropTargetHighlightingType.RECTANGLE`).
    outlines: bool,
    /// Only the rows' cells are dragged and dropped on, not the room beside them (`getPathForLocation`).
    cells_only: bool,
    /// The rows' files, which other programs take; theirs can be dropped then.
    files: Option<Rc<FileOf<T>>>,
}

impl<T> Dragging<T> {
    pub fn new(
        starts: impl for<'a> Fn(Dragged<'a, T>, &App) -> bool + 'static,
        accepts: impl Fn(&[T], &T, &App) -> bool + 'static,
    ) -> Self {
        Self {
            image: Image::PressedRow,
            starts: Rc::new(starts),
            accepts: Rc::new(accepts),
            place_at: None,
            outlines: false,
            cells_only: false,
            files: None,
        }
    }

    /// Rows, and files, that are dropped on rows and between them, where `place` says, at the row nearest to the pointer.
    pub fn between(
        starts: impl for<'a> Fn(Dragged<'a, T>, &App) -> bool + 'static,
        place: impl Fn(DraggedOver<T>, &T, AtRow, &App) -> Option<DropPlace> + 'static,
    ) -> Self {
        Self { place_at: Some(Rc::new(place)), ..Self::new(starts, |_, _, _| false) }
    }

    pub fn with_image(mut self, rows: impl Fn(Vec<TreeRow<T>>, &mut Window, &mut App) -> Vec<(CellPainter, Size<f32>)> + 'static) -> Self {
        self.image = Image::Rows(Rc::new(rows));
        self
    }

    pub fn with_outlined_target(mut self) -> Self {
        self.outlines = true;
        self
    }

    pub fn with_cells_only(mut self) -> Self {
        self.cells_only = true;
        self
    }

    pub fn with_files(mut self, file: impl Fn(&T) -> Option<PathBuf> + 'static) -> Self {
        self.files = Some(Rc::new(file));
        self
    }
}

/// What a drag from the tree carries, found once it starts.
struct DragRows<T> {
    /// The rows' files.
    file: Option<Rc<FileOf<T>>>,
    pressed: T,
    rows: OnceCell<Vec<T>>,
    image: RefCell<Option<Rc<DragWindow>>>,
    /// Something under the pointer takes the rows, found anew with each move.
    accepted: Rc<Cell<bool>>,
}

impl<T> DragRows<T> {
    fn rows(&self) -> &[T] {
        self.rows.get().map_or(&[], Vec::as_slice)
    }

    fn files(&self) -> Vec<PathBuf> {
        self.rows().iter().filter_map(|row| self.file.as_ref()?(row)).collect()
    }
}

/// Lets the rows of a tree with nodes `T` be dropped on something else.
pub fn takes_rows<T: TreeId>(element: Stateful<Div>, dropped: impl Fn(&[T], &mut Window, &mut App) + 'static) -> Stateful<Div> {
    element
        .on_drag_move(|event: &DragMoveEvent<DragRows<T>>, _, cx| {
            if event.bounds.contains(&event.event.position) {
                event.drag(cx).accepted.set(true);
            }
        })
        .on_drop(move |drag: &DragRows<T>, window, cx| dropped(drag.rows(), window, cx))
}

/// What a tree has over it during a drag.
#[derive(Default)]
pub(super) struct DragOver {
    /// The row it would drop at.
    target: Option<(usize, DropPlace)>,
    /// Whether this or something else takes what is dragged.
    accepted: bool,
    /// Where the pointer is while the tree may scroll.
    pointer: Cell<Point<Pixels>>,
    scrolling: Option<gpui::Task<()>>,
}

/// The dragged rows' lines.
struct Lines {
    lines: Vec<(CellPainter, Size<f32>)>,
    background: Option<gpui::Hsla>,
}

impl Render for Lines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let base = div()
            .font(crate::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .text_color(super::tree::foreground(theme))
            .when_some(self.background, |lines, color| lines.bg(color));
        let lines = self.lines.iter().map(|(line, size)| div().relative().w(px(size.width)).h(px(size.height)).child(line(window, cx)));
        base.size_full().children(lines.collect::<Vec<_>>())
    }
}

/// The image following the pointer, in a window of its own; where there can be none (Wayland), in the frame.
struct RowsImage {
    lines: Entity<Lines>,
    popup: Option<Rc<DragWindow>>,
    size: Size<Pixels>,
    opacity: f32,
    /// The pointer from where gpui draws a drag.
    offset: Point<Pixels>,
    /// Escape ends the drag, whatever has the focus.
    _keys: gpui::Subscription,
}

impl Render for RowsImage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(popup) = &self.popup {
            popup.place(window, Bounds::new(window.mouse_position(), self.size), cx);
        }
        div().when(self.popup.is_none(), |d| {
            d.child(
                div()
                    .w(self.size.width)
                    .h(self.size.height)
                    .ml(self.offset.x)
                    .mt(self.offset.y)
                    .opacity(self.opacity)
                    .child(self.lines.clone()),
            )
        })
    }
}

/// `DnDAwareTree.createDragImage`'s composite.
const ROW_OPACITY: f32 = 0.7;

/// `SmoothAutoScroller`'s timer and margin.
const SCROLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(10);
const SCROLL_MARGIN: f32 = 5.;

/// `SmoothAutoScroller.getDelta`: how far to scroll at a tick, faster nearer the edge, from `count` margins away.
fn scroll_delta(count: i32, value: f32, min: f32, max: f32) -> f32 {
    let offset = (count as f32 * SCROLL_MARGIN).min((max - min) / 2.);
    let delta = |distance: f32| {
        let delta = distance / SCROLL_MARGIN;
        if (count as f32) < delta { 0. } else { (delta * delta).floor() }
    };
    if value < min + offset {
        -delta(min + offset - value)
    } else if value > max - offset {
        delta(value - (max - offset))
    } else {
        0.
    }
}

impl<T: TreeId> Tree<T> {
    /// Lets the rows be dragged.
    pub fn set_dragging(&mut self, dragging: Dragging<T>) {
        self.dragging = Some(Rc::new(dragging));
    }

    /// The rows' viewport in the window.
    pub fn viewport(&self) -> Bounds<Pixels> {
        let right = self.view_right.unwrap_or(self.origin.x);
        Bounds::from_corners(self.origin, point(right, self.origin.y + px(self.view_height)))
    }

    /// The row at a height in the view.
    fn row_at(&self, position: Point<Pixels>) -> Option<usize> {
        if !self.viewport().contains(&position) {
            return None;
        }
        let top = self.origin.y + self.scroll_handle.0.borrow().base_handle.offset().y + px(self.layout.inset_top);
        let index = ((position.y - top) / px(self.layout.row_height)).floor();
        (index >= 0. && (index as usize) < self.rows.len()).then_some(index as usize)
    }

    /// The row nearest to a place in the view (`getClosestPathForLocation`).
    fn nearest_row(&self, position: Point<Pixels>) -> Option<(usize, AtRow)> {
        if !self.viewport().contains(&position) || self.rows.is_empty() {
            return None;
        }
        let height = px(self.layout.row_height);
        let top = self.origin.y + self.scroll_handle.0.borrow().base_handle.offset().y + px(self.layout.inset_top);
        let index = ((position.y - top) / height).floor().clamp(0., (self.rows.len() - 1) as f32);
        let from_top = position.y - top - height * index;
        let at = AtRow { strict: from_top >= px(0.) && from_top < height, above_middle: from_top < height / 2. };
        Some((index as usize, at))
    }

    /// Where what is dragged would drop.
    fn target_at(&self, position: Point<Pixels>, dragged: DraggedOver<T>, window: &Window, cx: &App) -> Option<(usize, DropPlace)> {
        let dragging = self.dragging.as_ref()?;
        if let Some(place_at) = &dragging.place_at {
            let (index, at) = self.nearest_row(position)?;
            return Some((index, place_at(dragged, &self.rows[index].id, at, cx)?));
        }
        let index = self.row_at(position)?;
        if dragging.cells_only {
            let width = self.cell_width.as_ref().map_or(0., |width| width(&self.rows[index], window, cx));
            self.renderer_bounds(&self.rows[index].id, width).filter(|cell| cell.contains(&position))?;
        }
        let row = &self.rows[index].id;
        let accepted = match dragged {
            DraggedOver::Rows(sources) => (dragging.accepts)(sources, row, cx),
            DraggedOver::Files(_) => dragging.files.is_some(),
        };
        accepted.then_some((index, DropPlace::On))
    }

    /// `updateCurrentEvent`.
    fn dragged_over(&mut self, position: Point<Pixels>, dragged: DraggedOver<T>, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target_at(position, dragged, window, cx);
        if self.drag_over.target != target {
            self.drag_over.target = target;
            cx.notify();
        }
        self.drag_over.pointer.set(position);
        if self.drag_over.scrolling.is_none() && self.viewport().contains(&position) {
            self.drag_over.scrolling = Some(cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(SCROLL_INTERVAL).await;
                    if !this.update_in(cx, Self::scroll_dragging).unwrap_or(false) {
                        break;
                    }
                }
            }));
        }
    }

    /// `DnDAction.getCursor`, `getRejectCursor`.
    fn show_drag_pointer(accepted: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = match accepted {
            true if UiSettings::copies_dragged(window, cx) => CursorStyle::DragCopy,
            true => CursorStyle::Arrow,
            false => CursorStyle::OperationNotAllowed,
        };
        if cx.active_drag_cursor_style() != Some(cursor) {
            cx.set_active_drag_cursor_style(cursor, window);
        }
    }

    /// `SmoothAutoScroller.ScrollListener.validate`: scrolls while the pointer is near an edge. Whether it is still over the tree.
    fn scroll_dragging(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (position, view) = (self.drag_over.pointer.get(), self.viewport());
        if !cx.has_active_drag() || !view.contains(&position) {
            self.drag_over.scrolling = None;
            return false;
        }
        let delta = point(
            scroll_delta(3, f32::from(position.x), f32::from(view.left()), f32::from(view.right())),
            scroll_delta(5, f32::from(position.y), f32::from(view.top()), f32::from(view.bottom())),
        );
        let handle = self.scroll_handle.0.borrow().base_handle.clone();
        let (from, most) = (handle.offset(), handle.max_offset());
        let to = point((from.x - px(delta.x)).clamp(-most.x, px(0.)), (from.y - px(delta.y)).clamp(-most.y, px(0.)));
        if to != from {
            handle.set_offset(to);
            // Another row may be under the pointer.
            let modifiers = window.modifiers();
            let event = gpui::MouseMoveEvent { position, pressed_button: Some(gpui::MouseButton::Left), modifiers };
            window.defer(cx, move |window, cx| _ = window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx));
            cx.notify();
        }
        true
    }

    /// `dragGestureRecognized`: the dragged rows and their image.
    fn start_dragging(
        this: &Entity<Self>,
        drag: &DragRows<T>,
        offset: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<RowsImage> {
        let tree = this.read(cx);
        let dragging = tree.dragging.clone();
        let rows: Vec<_> = tree.rows.iter().filter(|row| tree.is_selected(&row.id)).cloned().collect();
        let pressed = tree.rows.iter().position(|row| row.id == drag.pressed);
        let layout = tree.layout();
        let (renderer, cell_width) = (tree.renderer.clone(), tree.cell_width.clone());
        let (mut opacity, mut background) = (1., None);
        _ = drag.rows.set(rows.iter().map(|row| row.id.clone()).collect());
        let lines = match (dragging.as_ref().map(|dragging| &dragging.image), pressed) {
            (Some(Image::Rows(draw)), _) => draw(rows, window, cx),
            (Some(Image::PressedRow), Some(index)) => {
                let row = tree.rows[index].clone();
                opacity = ROW_OPACITY;
                background = Some(crate::current_theme::tree::background(cx.theme()));
                let state = CellState { index, expanded: row.expanded, ..CellState::measuring(&row, layout.row_height) };
                let width = cell_width.map_or(0., |width| width(&row, window, cx));
                vec![(renderer(&row, state, window, cx), size(width, layout.row_height))]
            }
            _ => Vec::new(),
        };
        let width = lines.iter().map(|(_, size)| size.width).fold(0., f32::max);
        let height: f32 = lines.iter().map(|(_, size)| size.height).sum();
        let size = size(px(width.ceil().max(1.)), px(height.max(1.)));
        let lines = cx.new(|_| Lines { lines, background });
        // The release isn't a click on the row any more.
        this.update(cx, |this, _| this.pressed_among = None);
        cx.new(|cx| {
            let look = DragLook { opacity, shadow: false, radius: None };
            let bounds = Bounds::new(window.mouse_position(), size);
            let popup = DragWindow::open_at(lines.clone(), bounds, look, window, cx);
            drag.image.replace(popup.clone());
            let keys = cx.intercept_keystrokes(|event, window, cx| {
                if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
                    cx.stop_propagation();
                }
            });
            RowsImage { lines, popup, size, opacity, offset, _keys: keys }
        })
    }

    /// Makes a row one that can be dragged, by its `cell` or anywhere.
    pub(super) fn draggable(&self, id: &T, cell: bool, element: Stateful<Div>, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let starts = |dragging: &Dragging<T>| {
            // A press on another row selects that one alone first.
            if self.is_selected(id) {
                (dragging.starts)(Box::new(self.selected.iter().chain(&self.also_selected)), cx)
            } else {
                (dragging.starts)(Box::new(std::iter::once(id)), cx)
            }
        };
        let dragging = self.dragging.clone().filter(|dragging| dragging.cells_only == cell && UiSettings::may_drag(window, cx));
        let Some(dragging) = dragging.filter(|dragging| starts(dragging)) else {
            return element;
        };
        let this = cx.entity();
        let drag = DragRows {
            file: dragging.files.clone(),
            pressed: id.clone(),
            rows: OnceCell::new(),
            image: RefCell::default(),
            accepted: Rc::default(),
        };
        element.on_drag(drag, move |drag, offset, window, cx| Self::start_dragging(&this, drag, offset, window, cx)).when(
            dragging.files.is_some(),
            |element| {
                element.external_drag_payload::<DragRows<T>>(move |drag, window, cx| {
                    let paths: Vec<_> = drag.files().into_iter().map(|path| (path.clone(), path.is_dir())).collect();
                    if paths.is_empty() {
                        return None;
                    }
                    // The system shows the files' icons until the pointer comes back.
                    if let Some(image) = drag.image.borrow().as_ref() {
                        image.place(window, Bounds::new(point(px(-20_000.), px(-20_000.)), size(px(1.), px(1.))), cx);
                    }
                    Some(ExternalDragPayload::Files(FileDragPaths::new(paths)))
                })
            },
        )
    }

    /// Lets what is dragged be dropped on the tree.
    pub(super) fn droppable(&self, element: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(dragging) = &self.dragging else { return element };
        let rows_over = cx.listener(|this, event: &DragMoveEvent<DragRows<T>>, window, cx| {
            let drag = event.drag(cx);
            let (sources, accepted) = (drag.rows().to_vec(), drag.accepted.clone());
            this.dragged_over(event.event.position, DraggedOver::Rows(&sources), window, cx);
            if this.drag_over.target.is_some() {
                accepted.set(true);
            }
            // Once the others under the pointer had the move too.
            let this = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                this.update(cx, |this, cx| {
                    this.drag_over.accepted = accepted.take();
                    Self::show_drag_pointer(this.drag_over.accepted, window, cx);
                })
                .ok();
            });
        });
        let rows_dropped = cx.listener(|this, drag: &DragRows<T>, window, cx| {
            let sources = drag.rows().to_vec();
            let target = this.target_at(window.mouse_position(), DraggedOver::Rows(&sources), window, cx);
            this.drag_over = DragOver::default();
            if let Some((target, place)) = target.map(|(index, place)| (this.rows[index].id.clone(), place)) {
                cx.emit(TreeDrop { sources, target, place, copy: UiSettings::copies_dragged(window, cx) });
            }
            cx.notify();
        });
        let files_over = cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, window, cx| {
            let paths = (!cfg!(target_os = "macos")).then(|| event.drag(cx).paths().to_vec());
            this.dragged_over(event.event.position, DraggedOver::Files(paths.as_deref()), window, cx);
        });
        let files_dropped = cx.listener(|this, paths: &[PathBuf], window, cx| {
            this.files_dropped(paths.to_vec(), UiSettings::copies_files(window, cx), window, cx);
        });
        // The rows of another tree are files too (`FileCopyPasteUtil.getFileListFromAttachedObject`).
        let others_over = cx.listener(|this, event: &DragMoveEvent<DragRows<PathBuf>>, window, cx| {
            let drag = event.drag(cx);
            let (files, accepted) = (drag.files(), drag.accepted.clone());
            this.dragged_over(event.event.position, DraggedOver::Files(Some(&files)), window, cx);
            if this.drag_over.target.is_some() {
                accepted.set(true);
            }
        });
        let others_dropped = cx.listener(|this, drag: &DragRows<PathBuf>, window, cx| {
            this.files_dropped(drag.files(), UiSettings::copies_dragged(window, cx), window, cx);
        });
        let has_paths = std::any::TypeId::of::<T>() == std::any::TypeId::of::<PathBuf>();
        element
            .on_drag_move(rows_over)
            .on_drop(rows_dropped)
            .when(dragging.files.is_some() || dragging.place_at.is_some(), |element| {
                crate::file_drop::on_files_dropped(element.on_drag_move(files_over), files_dropped)
            })
            .when(dragging.place_at.is_some() && !has_paths, |element| element.on_drag_move(others_over).on_drop(others_dropped))
            .on_modifiers_changed(cx.listener(|this, _, window, cx| {
                UiSettings::drag_keys_changed(window, cx);
                if cx.has_active_drag() {
                    Self::show_drag_pointer(this.drag_over.accepted, window, cx);
                }
            }))
    }

    fn files_dropped(&mut self, paths: Vec<PathBuf>, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target_at(window.mouse_position(), DraggedOver::Files(Some(&paths)), window, cx);
        self.drag_over = DragOver::default();
        if let Some((target, place)) = target.map(|(index, place)| (self.rows[index].id.clone(), place)) {
            cx.emit(FilesDrop { paths, target, place, copy });
        }
        cx.notify();
    }

    /// The outline of the row to drop on, or the line beside it, over everything in the frame.
    pub(super) fn drop_outline(&self, cx: &App) -> Option<AnyElement> {
        let (index, place) = self.drag_over.target.filter(|_| cx.has_active_drag())?;
        self.dragging.as_ref().filter(|dragging| dragging.outlines || dragging.place_at.is_some())?;
        let theme = cx.theme();
        let dark = theme.is_dark();
        // `JBUI.CurrentTheme.DragAndDrop`; the row's own colors were meant to be see-through, but are taken without their alpha.
        let border = theme.color_or("DragAndDrop.borderColor", if dark { 0x2F65CA } else { 0x2675BF });
        let fill = theme.color_or("DragAndDrop.rowBackground", if dark { 0x65CA33 } else { 0x75BF26 });
        let height = self.layout.row_height;
        let offset = self.scroll_handle.0.borrow().base_handle.offset();
        let top = f32::from(offset.y) + self.layout.inset_top + index as f32 * height;
        // `DnDManagerImpl.showHighlighter`: a rectangle takes all that shows of the row, a line starts at the row's cell.
        let left = match place {
            DropPlace::On => 0.,
            _ => (f32::from(offset.x) + self.layout().renderer_x(self.rows[index].depth)).max(0.),
        };
        let shape = div().w(self.viewport().size.width - px(left));
        let (top, shape) = match place {
            DropPlace::On => (top, shape.h(px(height)).bg(fill).border_1().border_color(border)),
            DropPlace::Above => (top - 1., shape.h(px(2.)).bg(border)),
            DropPlace::Below => (top + height - 1., shape.h(px(2.)).bg(border)),
        };
        Some(div().absolute().left(px(left)).top(px(top)).child(gpui::deferred(shape)).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_faster_nearer_the_edges() {
        let at = |value| scroll_delta(5, value, 100., 500.);
        assert_eq!(at(300.), 0.);
        assert_eq!(at(125.), 0.);
        assert_eq!(at(119.), -1.);
        assert_eq!(at(101.), -23.);
        assert_eq!(at(476.), 0.);
        assert_eq!(at(490.), 9.);
        // A view lower than both margins.
        assert_eq!(scroll_delta(5, 3., 0., 20.), -1.);
    }
}
