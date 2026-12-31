// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/DnDManagerImpl.java
// - platform/platform-api/src/com/intellij/ui/RowsDnDSupport.java
// - platform/platform-impl/dnd/src/com/intellij/ide/dnd/aware/DnDAwareTree.java (the row's image)

//! Dragging a tree's rows onto other rows, and files from other programs onto them: the image under the pointer, a window of its
//! own, the row they would drop on or beside, the pointer, and scrolling near the edges.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, DragMoveEvent, Entity, EventEmitter, ExternalDragPayload, ExternalPaths,
    FileDragPaths, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point, Render, Size, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, point, px, size,
};
use jolt_util::machine_path::MachinePathBuf;

use super::{CellPainter, CellState, Tree, TreeId, TreeRow};
use crate::ActiveTheme as _;
use crate::UiSettings;
use crate::drag_image::{DragLook, DragWindow};
use crate::drop_target::{self, DropPlace};
pub use crate::row_dragging::AtRow;
use crate::row_dragging::{LINE_SHIFT, RowDrops};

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
    pub paths: Vec<MachinePathBuf>,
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
    Files(Option<&'a [MachinePathBuf]>),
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
    /// Nothing (`DnDManagerImpl.EMPTY_IMAGE`).
    None,
}

type Accepts<T> = dyn Fn(&[T], &T, &App) -> bool;
/// The rows that would be dragged.
pub type Dragged<'a, T> = Box<dyn Iterator<Item = &'a T> + 'a>;
type Starts<T> = dyn for<'a> Fn(Dragged<'a, T>, &App) -> bool;
type FileOf<T> = dyn Fn(&T) -> Option<MachinePathBuf>;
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
    /// Finds where the pressed row can be dropped, into others and between them.
    drops: Option<RowDrops<T>>,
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
            drops: None,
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

    /// Rows that are dropped into others, above or below them, as in lists and tables (`RowsDnDSupport.install`). Nothing follows the
    /// pointer.
    pub fn rows(drops: RowDrops<T>) -> Self {
        Self { image: Image::None, drops: Some(drops), outlines: true, ..Self::new(|_, _| true, |_, _, _| false) }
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

    pub fn with_files(mut self, file: impl Fn(&T) -> Option<MachinePathBuf> + 'static) -> Self {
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

    fn files(&self) -> Vec<MachinePathBuf> {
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
pub(super) struct DragOver<T> {
    /// The row it would drop at.
    target: Option<(usize, DropPlace)>,
    /// The row of the tree's own that is dragged.
    pressed: Option<T>,
    /// Whether this or something else takes what is dragged.
    accepted: bool,
    /// Where the pointer is while the tree may scroll.
    pointer: Cell<Point<Pixels>>,
    scrolling: Option<gpui::Task<()>>,
}

#[cfg(test)]
impl<T> DragOver<T> {
    pub(super) fn target(&self) -> Option<(usize, DropPlace)> {
        self.target
    }
}

impl<T> Default for DragOver<T> {
    fn default() -> Self {
        Self { target: None, pressed: None, accepted: false, pointer: Cell::default(), scrolling: None }
    }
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

    /// How far down in the tree a place in the view is.
    fn y_in_tree(&self, position: Point<Pixels>) -> f32 {
        f32::from(position.y - self.origin.y - self.scroll_handle.0.borrow().base_handle.offset().y)
    }

    /// The row at a height in the view.
    fn row_under(&self, position: Point<Pixels>) -> Option<usize> {
        let y = self.y_in_tree(position);
        let shows = self.viewport().contains(&position) && y >= self.layout.inset_top;
        Some(self.row_at(y)).filter(|&index| shows && index < self.rows.len())
    }

    /// The row nearest to a place in the view (`getClosestPathForLocation`).
    fn nearest_row(&self, position: Point<Pixels>) -> Option<(usize, AtRow)> {
        if !self.viewport().contains(&position) || self.rows.is_empty() {
            return None;
        }
        let y = self.y_in_tree(position);
        let index = self.row_at(y).min(self.rows.len() - 1);
        let (top, height) = self.row_place(index);
        let from_top = y - top;
        let at = AtRow { strict: from_top >= 0. && from_top < height, above_middle: from_top < height / 2., part: from_top / height };
        Some((index, at))
    }

    /// Where what is dragged would drop.
    fn target_at(&self, position: Point<Pixels>, dragged: DraggedOver<T>, window: &Window, cx: &App) -> Option<(usize, DropPlace)> {
        let dragging = self.dragging.as_ref()?;
        if let Some(drops) = &dragging.drops {
            let pressed = self.drag_over.pressed.as_ref().filter(|_| self.enabled)?;
            let (index, at) = self.nearest_row(position)?;
            return Some((index, drops.place(pressed, &self.rows[index].id, at, cx)?));
        }
        if let Some(place_at) = &dragging.place_at {
            let (index, at) = self.nearest_row(position)?;
            return Some((index, place_at(dragged, &self.rows[index].id, at, cx)?));
        }
        let index = self.row_under(position)?;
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
                    cx.background_executor().timer(drop_target::SCROLL_INTERVAL).await;
                    if !this.update_in(cx, Self::scroll_dragging).unwrap_or(false) {
                        break;
                    }
                }
            }));
        }
    }

    /// `SmoothAutoScroller.ScrollListener.validate`: scrolls while the pointer is near an edge. Whether it is still over the tree.
    fn scroll_dragging(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (position, view) = (self.drag_over.pointer.get(), self.viewport());
        if !cx.has_active_drag() || !view.contains(&position) {
            self.drag_over.scrolling = None;
            return false;
        }
        let handle = self.scroll_handle.0.borrow().base_handle.clone();
        if drop_target::scroll_near_edges(&handle, view, position, window, cx) {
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
        let selects = tree.opens.is_none();
        let is_dragged = |row: &&TreeRow<T>| if selects { tree.is_selected(&row.id) } else { row.id == drag.pressed };
        let rows: Vec<_> = tree.rows.iter().filter(is_dragged).cloned().collect();
        let pressed = tree.rows.iter().position(|row| row.id == drag.pressed);
        let pressed_height = pressed.map_or(0., |index| tree.row_place(index).1);
        let (renderer, cell_width) = (tree.renderer.clone(), tree.cell_width.clone());
        let (mut opacity, mut background) = (1., None);
        let has_image = dragging.as_ref().is_some_and(|dragging| !matches!(dragging.image, Image::None));
        _ = drag.rows.set(rows.iter().map(|row| row.id.clone()).collect());
        let lines = match (dragging.as_ref().map(|dragging| &dragging.image), pressed) {
            (Some(Image::Rows(draw)), _) => draw(rows, window, cx),
            (Some(Image::PressedRow), Some(index)) => {
                let row = tree.rows[index].clone();
                opacity = ROW_OPACITY;
                background = Some(crate::current_theme::tree::background(cx.theme()));
                let state = CellState { index, expanded: row.expanded, ..CellState::measuring(&row, pressed_height) };
                let width = cell_width.map_or(0., |width| width(&row, window, cx));
                vec![(renderer(&row, state, window, cx), size(width, pressed_height))]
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
            let popup = has_image.then(|| DragWindow::open_at(lines.clone(), bounds, look, window, cx)).flatten();
            drag.image.replace(popup.clone());
            let keys = drop_target::ends_with_escape(cx);
            RowsImage { lines, popup, size, opacity, offset, _keys: keys }
        })
    }

    /// Makes a row one that can be dragged, by its `cell` or anywhere.
    pub(super) fn draggable(&self, id: &T, cell: bool, element: Stateful<Div>, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let starts = |dragging: &Dragging<T>| {
            // A press on another row selects that one alone first.
            if self.drags_selection(id) {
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
                    let is_folder = |path: &MachinePathBuf| crate::files::kind(path, cx) == crate::files::FileKind::Folder;
                    let paths: Vec<_> =
                        drag.files().into_iter().filter_map(|path| Some((path.as_local()?.to_owned(), is_folder(&path)))).collect();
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
            this.drag_over.pressed = Some(drag.pressed.clone());
            this.dragged_over(event.event.position, DraggedOver::Rows(&sources), window, cx);
            if this.drag_over.target.is_some() {
                accepted.set(true);
            }
            // Once the others under the pointer had the move too.
            let this = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                this.update(cx, |this, cx| {
                    this.drag_over.accepted = accepted.take();
                    drop_target::show_pointer(this.drag_over.accepted, window, cx);
                })
                .ok();
            });
        });
        let rows_dropped = cx.listener(|this, drag: &DragRows<T>, window, cx| {
            let sources = drag.rows().to_vec();
            this.drag_over.pressed = Some(drag.pressed.clone());
            let target = this.target_at(window.mouse_position(), DraggedOver::Rows(&sources), window, cx);
            let target = target.filter(|&(index, _)| !this.is_over_itself(index));
            this.drag_over = DragOver::default();
            if let Some((target, place)) = target.map(|(index, place)| (this.rows[index].id.clone(), place)) {
                cx.emit(TreeDrop { sources, target, place, copy: UiSettings::copies_dragged(window, cx) });
            }
            cx.notify();
        });
        let files_over = cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, window, cx| {
            let paths = (!cfg!(target_os = "macos")).then(|| event.drag(cx).paths().iter().map(MachinePathBuf::from).collect::<Vec<_>>());
            this.dragged_over(event.event.position, DraggedOver::Files(paths.as_deref()), window, cx);
        });
        let files_dropped = cx.listener(|this, files: &ExternalPaths, window, cx| {
            this.files_dropped(files.paths().iter().map(Into::into).collect(), UiSettings::copies_files(window, cx), window, cx);
        });
        // The rows of another tree are files too (`FileCopyPasteUtil.getFileListFromAttachedObject`).
        let others_over = cx.listener(|this, event: &DragMoveEvent<DragRows<MachinePathBuf>>, window, cx| {
            let drag = event.drag(cx);
            let (files, accepted) = (drag.files(), drag.accepted.clone());
            this.dragged_over(event.event.position, DraggedOver::Files(Some(&files)), window, cx);
            if this.drag_over.target.is_some() {
                accepted.set(true);
            }
        });
        let others_dropped = cx.listener(|this, drag: &DragRows<MachinePathBuf>, window, cx| {
            this.files_dropped(drag.files(), UiSettings::copies_dragged(window, cx), window, cx);
        });
        let has_paths = std::any::TypeId::of::<T>() == std::any::TypeId::of::<MachinePathBuf>();
        element
            .on_drag_move(rows_over)
            .on_drop(rows_dropped)
            .when(dragging.files.is_some() || dragging.place_at.is_some(), |element| {
                element.on_drag_move(files_over).on_drop(files_dropped)
            })
            .when(dragging.place_at.is_some() && !has_paths, |element| element.on_drag_move(others_over).on_drop(others_dropped))
            .on_modifiers_changed(cx.listener(|this, _, window, cx| {
                UiSettings::drag_keys_changed(window, cx);
                if cx.has_active_drag() {
                    drop_target::show_pointer(this.drag_over.accepted, window, cx);
                }
            }))
    }

    fn files_dropped(&mut self, paths: Vec<MachinePathBuf>, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.target_at(window.mouse_position(), DraggedOver::Files(Some(&paths)), window, cx);
        self.drag_over = DragOver::default();
        if let Some((target, place)) = target.map(|(index, place)| (self.rows[index].id.clone(), place)) {
            cx.emit(FilesDrop { paths, target, place, copy });
        }
        cx.notify();
    }

    /// Whether the row is dragged over itself, where one that is dropped into others and between them doesn't go.
    fn is_over_itself(&self, index: usize) -> bool {
        self.dragging.as_ref().is_some_and(|dragging| dragging.drops.is_some())
            && self.rows.get(index).is_some_and(|row| Some(&row.id) == self.drag_over.pressed.as_ref())
    }

    /// The outline of the row to drop on, or the line beside it, over everything in the frame.
    pub(super) fn drop_outline(&self, cx: &App) -> Option<AnyElement> {
        let (index, place) = self.drag_over.target.filter(|&(index, _)| cx.has_active_drag() && !self.is_over_itself(index))?;
        let dragging = self.dragging.as_ref().filter(|dragging| dragging.outlines || dragging.place_at.is_some())?;
        let (top, height) = self.row_place(index);
        let offset = self.scroll_handle.0.borrow().base_handle.offset();
        let top = f32::from(offset.y) + top;
        // `DnDManagerImpl.showHighlighter`: a rectangle takes all that shows of the row, a line starts at the row's cell.
        let left = match place {
            DropPlace::On => 0.,
            _ => (f32::from(offset.x) + self.layout().renderer_x(self.rows[index].depth)).max(0.),
        };
        let width = self.viewport().size.width;
        let shift = if dragging.drops.is_some() { LINE_SHIFT } else { -LINE_SHIFT };
        let line = |top| drop_target::line(px(left), top + shift, width - px(left), cx);
        Some(match place {
            DropPlace::On => drop_target::outline(top, width, height, cx),
            DropPlace::Above => line(top),
            DropPlace::Below => line(top + height),
        })
    }
}
