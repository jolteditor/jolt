// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ui/AbstractExpandableItemsHandler.java
// - platform/platform-impl/src/com/intellij/ui/TableExpandableItemsHandler.java
// - platform/platform-impl/src/com/intellij/ui/TreeExpandableItemsHandler.java

//! The hint that shows the rest of a list, tree or table item cut off at its component's visible
//! edge (`AbstractExpandableItemsHandler`): while the mouse is over such an item, a window of its
//! own just past that edge shows the item's renderer at its preferred width, shifted so that the
//! part beyond the edge shows, with a line of the border color above, below and at its end. The
//! item itself paints expanded meanwhile (`ExpandedItemRendererComponentWrapper`). Mouse input
//! over the hint goes to the component under it (`MouseEventAdapter.redispatch`).

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render,
    StatefulInteractiveElement as _, Styled, Window, WindowHandle, canvas, div, point, px, size,
};

use crate::ActiveTheme;

/// Draws the item at its preferred width, as tall as its cell.
pub type ItemPainter = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// `isPaintBorder`: a line a pixel wide (`JBColor.border()`).
pub const BORDER: f32 = 1.;
/// `updateAlarm.request(10, ...)`: the hint shows this long after the mouse settles on an item.
pub const SHOW_DELAY: std::time::Duration = std::time::Duration::from_millis(10);

/// An item to expand: its cell's bounds in its window (the cell as wide as the renderer's
/// preferred width), and the right edge of what the component shows of it
/// (`TableExpandableItemsHandler.getVisibleRect`: the visible rect, cut at the cell's right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpandedItem {
    pub cell: Bounds<Pixels>,
    pub visible_right: Pixels,
    /// The renderer's selection arc (`SelectablePanel.getSelectionArc`): the hint's end rounds
    /// with it, its border following.
    pub arc: f32,
    /// The renderer's selection inset at its end (`getSelectionInsets().right`), which the hint
    /// leaves out.
    pub inset_right: f32,
    /// The line around the hint (`isPaintBorder`), [`BORDER`] or none.
    pub border: f32,
}

impl ExpandedItem {
    /// Whether the item reaches past what shows of it (`calcToolTipDetails`' width being
    /// positive).
    pub fn is_cut_off(&self) -> bool {
        self.cell.right() - px(self.inset_right) > self.visible_right
    }
}

struct Hint {
    painter: ItemPainter,
    /// The renderer's offset in the hint (`xShift`, `yShift`) and its size.
    shift: Point<Pixels>,
    item_size: gpui::Size<Pixels>,
    background: Hsla,
    arc: f32,
    line: f32,
    /// The owner window, where mouse input over the hint goes.
    owner: gpui::AnyWindowHandle,
    /// The hint's origin in the owner window, to translate positions.
    origin_in_owner: Point<Pixels>,
    /// Where the owner's view ends, in its window.
    edge: Pixels,
    /// Told where in the owner window the mouse is once it has left the hint.
    left: Rc<dyn Fn(Point<Pixels>, &mut App)>,
}

impl Render for Hint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let viewport = window.viewport_size();
        let content = (self.painter)(window, cx);
        let (owner, origin) = (self.owner, self.origin_in_owner);
        // `MouseEventAdapter.redispatch`: the event at the same place in the owner, which there is still over the item, as Swing
        // gives it to the component itself. Here it goes to what is under it, so it counts as being at the end of the view.
        let edge = self.edge;
        let in_owner = move |at: Point<Pixels>| point((origin.x + at.x).min(edge - px(1.)), origin.y + at.y);
        let left = self.left.clone();
        let redispatch = move |input: gpui::PlatformInput, cx: &mut App| {
            cx.defer(move |cx| {
                owner.update(cx, |_, window, cx| crate::window_mouse::pass_on(input, window, cx)).ok();
            });
        };
        let (down, up, moved, wheel) = (redispatch, redispatch, redispatch, redispatch);
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let font_size = theme.ui_font_size;
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let (arc, background, line) = (self.arc, self.background, self.line);
        div()
            .id("expanded-item")
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            .on_hover(move |hovered, window, cx| {
                if !hovered {
                    left(origin + window.mouse_position(), cx);
                }
            })
            // The window's text in the UI font, as the owner's.
            .font(font)
            .text_size(font_size)
            .size_full()
            .relative()
            // `createPopupContent`: the background, the renderer over it, then the border over both.
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        for part in clip_parts(bounds, arc, window.scale_factor()) {
                            window.paint_quad(gpui::fill(part, background));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div().absolute().top(px(line)).left_0().w(px(width - line)).h(px(height - 2. * line)).overflow_hidden().child(
                    div()
                        .absolute()
                        .left(self.shift.x)
                        .top(self.shift.y - px(line))
                        .w(self.item_size.width)
                        .h(self.item_size.height)
                        .child(content),
                ),
            )
            .when(line > 0., |hint| {
                hint.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                            let mut ring = crate::java2d::round_rectangle(x, y, width, height, 0., 0.);
                            let inner = (width + arc - line * 2., height - line * 2.);
                            ring.extend(crate::java2d::round_rectangle(x + line - arc, y + line, inner.0, inner.1, arc, arc));
                            for part in clip_parts(bounds, arc, window.scale_factor()) {
                                window.with_content_mask(Some(gpui::ContentMask { bounds: part }), |window| {
                                    crate::java2d::fill_even_odd(&ring, border, bounds, window, cx);
                                });
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
            .on_any_mouse_down(move |event, _, cx| {
                down(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { position: in_owner(event.position), ..event.clone() }), cx)
            })
            .capture_any_mouse_up(move |event, _, cx| {
                up(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { position: in_owner(event.position), ..event.clone() }), cx)
            })
            .on_mouse_move(move |event, _, cx| {
                moved(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: in_owner(event.position), ..event.clone() }), cx)
            })
            .on_scroll(move |event, _, cx| {
                wheel(gpui::PlatformInput::Scroll(gpui::ScrollEvent { position: in_owner(event.position), ..event.clone() }), cx)
            })
    }
}

/// The hint's shape in `bounds`, rounded at its right end (`RoundRectangle2D(-arc, 0, width + arc, height, arc, arc)`),
/// as the boxes that make it up: the hint's picture is cut to it without smoothing.
fn clip_parts(bounds: Bounds<Pixels>, arc: f32, scale: f32) -> Vec<Bounds<Pixels>> {
    let (width, height) = ((f32::from(bounds.size.width) * scale).round(), (f32::from(bounds.size.height) * scale).round());
    let part = |from: f32, to: f32, right: f32| {
        Bounds::new(bounds.origin + point(px(0.), px(from / scale)), size(px(right / scale), px((to - from) / scale)))
    };
    let mut parts = Vec::new();
    let (mut from, mut right) = (0., 0.);
    for row in 0..height as usize {
        let row_right = clip_right(row as f32, width, height, arc / 2. * scale);
        if row_right != right {
            parts.push(part(from, row as f32, right));
            (from, right) = (row as f32, row_right);
        }
    }
    parts.push(part(from, height, right));
    parts.retain(|part| part.size.width > px(0.) && part.size.height > px(0.));
    parts
}

/// Where a row of pixels ends in a shape with a corner of `radius` at its top and bottom right, in pixels, as Java2D clips to
/// it: the pixels whose centers are inside, the shape's points moved to a quarter of their pixel and a corner drawn as two lines.
fn clip_right(row: f32, width: f32, height: f32, radius: f32) -> f32 {
    let place = |at: f32| at.floor() + 0.25;
    let center = row + 0.5;
    // From the nearer of the shape's ends.
    let depth = (center - place(0.)).min(place(height) - center);
    let (middle_x, middle_y) = (radius * std::f32::consts::FRAC_1_SQRT_2, radius * (1. - std::f32::consts::FRAC_1_SQRT_2));
    let edge = if depth >= radius {
        place(width)
    } else if depth < middle_y {
        place(width - radius) + depth / middle_y * middle_x
    } else {
        place(width - radius) + middle_x + (depth - middle_y) / (radius - middle_y) * (radius - middle_x)
    };
    (edge - 0.5).ceil().max(0.)
}

/// The hint's window (`MovablePopup`), which opens a little after it is asked for.
struct HintWindow {
    window: Option<WindowHandle<Hint>>,
    /// Where on the screen it should be, and where it was put.
    bounds: Bounds<Pixels>,
    placed: Bounds<Pixels>,
    closed: bool,
}

struct Shown {
    window: Rc<RefCell<HintWindow>>,
    hint: Entity<Hint>,
    item: ExpandedItem,
}

/// The hint, shown for one item at a time.
#[derive(Default)]
pub struct ExpandableItems {
    shown: Option<Shown>,
}

impl ExpandableItems {
    /// Whether the hint shows `item`.
    pub fn shows(&self, item: &ExpandedItem) -> bool {
        self.shown.as_ref().is_some_and(|shown| &shown.item == item)
    }

    /// Whether a place in the owner's window is on the hint.
    fn is_at(&self, place: Point<Pixels>, owner: &Window) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.window.borrow().bounds.contains(&(owner.bounds().origin + place)))
    }

    /// `doHandleSelectionChange` and `calcToolTipDetails`: the hint for `item` in `owner`, drawn by
    /// `painter` over `background`, or none when the item isn't cut off. The painter shouldn't
    /// read the owner's entities: GPUI would then run their window updates in the hint's window.
    /// `left` is told where the mouse is in the owner's window once it has left the hint.
    pub fn show(
        &mut self,
        item: ExpandedItem,
        background: Hsla,
        painter: ItemPainter,
        left: Rc<dyn Fn(Point<Pixels>, &mut App)>,
        owner: &Window,
        cx: &mut App,
    ) {
        // The hint showing for the same item is drawn afresh (`createPopupContent` makes a new
        // image), with the background the item has now, such as once its row is selected.
        if let Some(shown) = self.shown.as_ref().filter(|shown| shown.item == item) {
            shown.hint.update(cx, |hint, cx| {
                hint.background = background;
                hint.painter = painter;
                cx.notify();
            });
            return;
        }
        if !item.is_cut_off() {
            self.hide(cx);
            return;
        }
        let cell = item.cell;
        // The hint starts at the visible edge, a border above the cell, as wide as what is cut
        // off and a border, as tall as the cell and the borders.
        let width = cell.right() - px(item.inset_right) - item.visible_right + px(item.border);
        let height = cell.size.height + px(2. * item.border);
        let owner_origin = owner.bounds().origin;
        let bounds = Bounds::new(owner_origin + point(item.visible_right, cell.origin.y - px(item.border)), size(width, height));
        let bounds = crate::ide_scale::whole_units(bounds);
        let origin_in_owner = bounds.origin - owner_origin;
        let hint = Hint {
            painter,
            shift: cell.origin - origin_in_owner,
            item_size: cell.size,
            background,
            arc: item.arc,
            line: item.border,
            owner: owner.window_handle(),
            origin_in_owner,
            edge: item.visible_right,
            left,
        };
        // `MovablePopup.setBounds`: an open window moves with its item.
        if let Some(shown) = self.shown.as_mut().filter(|shown| can_move() && (shown.item.arc > 0.) == (item.arc > 0.)) {
            shown.item = item;
            shown.hint.update(cx, |shown, cx| {
                *shown = hint;
                cx.notify();
            });
            shown.window.borrow_mut().bounds = bounds;
            place(&shown.window, cx);
            return;
        }
        self.hide(cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: None,
            focus: false,
            show: true,
            kind: crate::popup_window::kind(owner),
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            // Rounded, the hint clips to its shape (`setTransparent`).
            window_background: if item.arc > 0. {
                gpui::WindowBackgroundAppearance::Transparent
            } else {
                gpui::WindowBackgroundAppearance::Opaque
            },
            ..Default::default()
        };
        let owner = hint.owner;
        let hint = cx.new(|_| hint);
        let content = hint.clone();
        let task = cx.open_window(options, move |window, cx| {
            // `MovablePopup`'s heavyweight `JWindow`: borderless and without a shadow
            // (`myWindowShadow` stays false, so `Window.shadow` is false), which on macOS also
            // leaves out the rim the window server draws around a shadowed window; the hint's
            // own border is painted in its content, open at the cell's side.
            crate::drag_image::make_popup(window, None, false, false, cx);
            // `MovablePopup`'s window isn't focusable: a click on the hint leaves the owner active.
            crate::drag_image::make_unfocusable(window);
            crate::popup_window::close_with(owner, window, &content, cx);
            content
        });
        let state = Rc::new(RefCell::new(HintWindow { window: None, bounds, placed: bounds, closed: false }));
        let opened = state.clone();
        cx.spawn(async move |cx| {
            let Ok(handle) = task.await else { return };
            opened.borrow_mut().window = Some(handle);
            // Hidden or moved before it opened.
            cx.update(|cx| if opened.borrow().closed { close(&opened, cx) } else { place(&opened, cx) });
        })
        .detach();
        self.shown = Some(Shown { window: state, hint, item });
    }

    /// `hideHint`.
    pub fn hide(&mut self, cx: &mut App) {
        if let Some(shown) = self.shown.take() {
            close(&shown.window, cx);
        }
    }

    /// Redraws the hint, its item having changed.
    pub fn refresh(&self, cx: &mut App) {
        if let Some(handle) = self.shown.as_ref().and_then(|shown| shown.window.borrow().window) {
            handle.update(cx, |_, window, _| window.refresh()).ok();
        }
    }
}

/// Whether [`crate::window_mouse::move_window`] moves windows here. Elsewhere another one opens.
fn can_move() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

/// Puts the window where it should be.
fn place(state: &RefCell<HintWindow>, cx: &mut App) {
    let mut state = state.borrow_mut();
    let (from, to) = (state.placed, state.bounds);
    let Some(window) = state.window.filter(|_| from != to) else { return };
    state.placed = to;
    // The window may be what asks for it.
    cx.defer(move |cx| drop(window.update(cx, |_, window, cx| crate::window_mouse::move_window(window, from, to, cx))));
}

fn close(state: &RefCell<HintWindow>, cx: &mut App) {
    let mut state = state.borrow_mut();
    state.closed = true;
    if let Some(window) = state.window.take() {
        cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
    }
}

/// What the hint shows for a key (`calcToolTipDetails`): the item, the background its renderer
/// paints over, and the painter drawing it, which must not read an entity (see
/// [`ExpandableItems::show`]).
pub struct ExpandableDetails {
    pub item: ExpandedItem,
    pub background: Hsla,
    pub painter: ItemPainter,
}

/// The owner's handler, reached from the owner.
pub type HandlerOf<V, K> = fn(&mut V) -> &mut ExpandableItemsHandler<K>;
/// The owner's `calcToolTipDetails` for a key whose item has `bounds` (in the window), or none
/// when the owner has no item there.
pub type DetailsOf<V, K> = fn(&mut V, &K, Bounds<Pixels>, &mut Window, &mut Context<V>) -> Option<ExpandableDetails>;

/// `AbstractExpandableItemsHandler`: which item of a list, tree or table the hint shows (its key,
/// `myKey`), as the mouse and the selection move, and the hint itself. The owner tells it of the
/// item under the mouse (`handleMouseEvent`), of the selection's changes (its selection and
/// model listeners) and of the focus's, and draws [`Self::bounds_recorder`] in the key's item, so
/// that the hint knows where the item is (`getCellBounds`).
pub struct ExpandableItemsHandler<K> {
    hint: ExpandableItems,
    key: Option<K>,
    /// Where the key's item is in the last frame, if that shows it. Until a new key's item is
    /// drawn, it is the one before's.
    seen: Rc<RefCell<Option<(K, Place)>>>,
    /// The key as the owner was last drawn.
    drawn_key: Option<K>,
    /// Where the mouse was when it last chose the key.
    mouse: Option<Point<Pixels>>,
    /// Where the owner's window and the item were as the hint was put beside it.
    placed: Option<(Point<Pixels>, Place)>,
    /// The key whose hint shows (`getExpandedItems`).
    expanded: Option<K>,
    enabled: bool,
    was_focused: bool,
    /// Its window never has the focus, so that it isn't needed (`CompletionExtender.onFocusLost`).
    ignores_focus: bool,
    /// See [`Self::ignore_selection`].
    ignores_selection: bool,
    /// Tells when the owner is no longer drawn.
    drawn: Option<(gpui::EntityId, gpui::Subscription)>,
}

/// Where an item is in its window, and the part of the window that its owner's view shows
/// (`getVisibleRect`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    item: Bounds<Pixels>,
    view: Bounds<Pixels>,
}

impl Place {
    /// Whether the item sticks out of the view above or below, where it gets no hint (`calcToolTipDetails`).
    fn sticks_out(&self) -> bool {
        // Swing scrolls by whole units.
        self.item.top().round() < self.view.top().round() || self.item.bottom().round() > self.view.bottom().round()
    }
}

/// A state of the owner's, which goes with the first frame without the owner.
struct Drawn;

impl<K> Default for ExpandableItemsHandler<K> {
    fn default() -> Self {
        Self {
            hint: ExpandableItems::default(),
            key: None,
            seen: Rc::default(),
            drawn_key: None,
            mouse: None,
            placed: None,
            expanded: None,
            enabled: true,
            was_focused: false,
            ignores_focus: false,
            ignores_selection: false,
            drawn: None,
        }
    }
}

impl<K: Clone + PartialEq + 'static> ExpandableItemsHandler<K> {
    pub fn ignoring_focus() -> Self {
        Self { ignores_focus: true, ..Self::default() }
    }

    /// Only the mouse shows hints, which don't follow their items either (`IGNORE_ITEM_SELECTION`).
    pub fn ignore_selection(&mut self) {
        self.ignores_selection = true;
    }

    /// The key (`myKey`).
    pub fn key(&self) -> Option<&K> {
        self.key.as_ref()
    }

    /// The key whose item shows expanded (`getExpandedItems`).
    pub fn expanded(&self) -> Option<&K> {
        self.expanded.as_ref()
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// `setEnabled`: off, the hint hides.
    pub fn set_enabled<V: 'static>(&mut self, enabled: bool, cx: &mut Context<V>) {
        self.enabled = enabled;
        if !enabled {
            self.hide_hint(cx);
        }
    }

    /// `hideHint`: the hint hides and the key is forgotten.
    pub fn hide_hint<V: 'static>(&mut self, cx: &mut Context<V>) {
        self.hint.hide(cx);
        self.key = None;
        if self.expanded.take().is_some() {
            cx.notify();
        }
    }

    /// An element recording where the item of `key` is, to draw inside that item's element
    /// (filling it), or none for another item.
    pub fn bounds_recorder(&self, key: &K) -> Option<gpui::AnyElement> {
        (self.key.as_ref() == Some(key)).then(|| {
            let (seen, key) = (self.seen.clone(), key.clone());
            let record = move |item, window: &mut Window, _: &mut App| {
                *seen.borrow_mut() = Some((key.clone(), Place { item, view: window.content_mask().bounds }));
            };
            canvas(record, |_, _, _, _| {}).absolute().top_0().left_0().size_full().into_any_element()
        })
    }

    /// `handleMouseEvent`, on each move over the owner: the item under the mouse, if another,
    /// becomes the key. The hint stays while the mouse is on it.
    pub fn mouse_key<V: 'static>(
        &mut self,
        key: Option<K>,
        focused: bool,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let mouse = window.mouse_position();
        self.mouse = Some(mouse);
        if key != self.key && !(key.is_none() && self.hint.is_at(mouse, window)) {
            self.selection_change(key, true, focused, handler, details, window, cx);
        }
    }

    /// [`Self::mouse_key`] as another item gets under the mouse, or none. If the items moved and not the mouse, as they do when
    /// they scroll, the key stays: Swing sends no mouse event then.
    pub fn hover_key<V: 'static>(
        &mut self,
        key: Option<K>,
        focused: bool,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if self.mouse != Some(window.mouse_position()) {
            self.mouse_key(key, focused, handler, details, window, cx);
        }
    }

    /// `handleSelectionChange`: no key, or one the handler can't take (turned off, or the owner
    /// unfocused when only a focused owner takes it), hides the hint; a new key hides the old
    /// one's; then after `SHOW_DELAY` the key's hint shows if its item is cut off, drawn afresh.
    #[allow(clippy::too_many_arguments)]
    pub fn selection_change<V: 'static>(
        &mut self,
        key: Option<K>,
        process_if_unfocused: bool,
        focused: bool,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let key = if self.ignores_selection && !process_if_unfocused { self.key.clone() } else { key };
        // `isHandleSelectionEnabled`.
        if key.is_none() || !self.enabled || !(process_if_unfocused || focused) {
            self.hide_hint(cx);
            return;
        }
        if key != self.key {
            self.hide_hint(cx);
        }
        self.key = key.clone();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SHOW_DELAY).await;
            this.update_in(cx, |view, window, cx| {
                if handler(view).key == key {
                    Self::show(view, handler, details, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The owner's focus listener: losing the focus, or its window losing it, hides the hint
    /// (`onFocusLost`, `MovablePopup.onAncestorFocusLost`), gaining it shows the key's again
    /// (`updateCurrentSelection`). `focused` is the owner's focus in an active window. The owner calls this as it renders.
    pub fn focus_changed<V: 'static>(
        &mut self,
        focused: bool,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        self.follow_owner(handler, details, window, cx);
        if focused == std::mem::replace(&mut self.was_focused, focused) {
            return;
        }
        if focused {
            self.selection_change(self.key.clone(), true, focused, handler, details, window, cx);
        } else {
            self.hide_hint(cx);
        }
    }

    /// The owner's component and hierarchy listeners: hidden, it takes the hint with it (`componentHidden`,
    /// `hierarchyChanged`); scrolled, moved or resized, the hint goes along with its item
    /// (`updateCurrentSelectionOnMoveOrResize`). For each render of an owner that doesn't call [`Self::focus_changed`].
    pub fn follow_owner<V: 'static>(
        &mut self,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let drawn = window.use_keyed_state("expandable-items", cx, |_, _| Drawn);
        if self.drawn.as_ref().is_none_or(|(id, _)| *id != drawn.entity_id()) {
            let released = cx.observe_release(&drawn, move |view, _, cx| handler(view).hide_hint(cx));
            self.drawn = Some((drawn.entity_id(), released));
        }
        self.drawn_key = self.key.clone();
        *self.seen.borrow_mut() = None;
        if self.expanded.is_some() {
            // Once this frame has put the items where they are. IntelliJ waits 10 ms after the last move, and so leaves the
            // hint behind for as long as it scrolls faster than that.
            cx.defer_in(window, move |view, window, cx| {
                let this = handler(view);
                let place = this.seen.borrow().as_ref().map(|(_, place)| (window.bounds().origin, *place));
                if this.expanded.is_some() && place != this.placed {
                    if this.ignores_selection {
                        this.hide_hint(cx);
                    } else {
                        Self::show(view, handler, details, window, cx);
                    }
                }
            });
        }
    }

    /// `doHandleSelectionChange`: the key's hint, once its item has painted where it is now,
    /// while the window is active (`MovablePopup` hides with its window's focus).
    fn show<V: 'static>(view: &mut V, handler: HandlerOf<V, K>, details: DetailsOf<V, K>, window: &mut Window, cx: &mut Context<V>) {
        let this = handler(view);
        let Some(key) = this.key.clone() else { return };
        if !this.enabled {
            return;
        }
        let seen = this.seen.borrow().clone();
        let place = match seen {
            Some((seen, place)) if seen == key => place,
            // `isHandleSelectionEnabled`: the item isn't in the view.
            _ if this.drawn_key.as_ref() == Some(&key) => {
                this.hide_hint(cx);
                return;
            }
            _ => {
                cx.on_next_frame(window, move |view, window, cx| {
                    if handler(view).key.as_ref() == Some(&key) {
                        Self::show(view, handler, details, window, cx);
                    }
                });
                cx.notify();
                return;
            }
        };
        // `MovablePopup`'s window focus listener: the owner's window inactive, the hint hides and
        // the key goes (`onAncestorFocusLost`).
        if place.sticks_out() || !window.is_window_active() && !this.ignores_focus {
            this.hide_hint(cx);
            return;
        }
        this.placed = Some((window.bounds().origin, place));
        let shown = details(view, &key, place.item, window, cx).filter(|details| details.item.is_cut_off());
        let this = handler(view);
        match shown {
            Some(details) => {
                let (weak, owner) = (cx.weak_entity(), window.window_handle());
                // The hint's `mouseExited`: it hides unless the mouse went back to its item.
                let left = move |at: Point<Pixels>, cx: &mut App| {
                    let weak = weak.clone();
                    cx.defer(move |cx| {
                        let hide = |view: &mut V, cx: &mut Context<V>| {
                            let this = handler(view);
                            let item = this.placed.map(|(_, place)| place.item.intersect(&place.view));
                            if !item.is_some_and(|item| item.contains(&at)) {
                                this.hide_hint(cx);
                            }
                        };
                        weak.update(cx, hide).ok();
                        // What the owner shows as under the mouse goes too.
                        let moved = gpui::MouseMoveEvent { position: at, ..Default::default() };
                        owner.update(cx, |_, window, cx| window.dispatch_event(gpui::PlatformInput::MouseMove(moved), cx)).ok();
                    });
                };
                this.hint.show(details.item, details.background, details.painter, Rc::new(left), window, cx);
                if this.expanded.replace(key.clone()).as_ref() != Some(&key) {
                    cx.notify();
                }
            }
            None => {
                this.hint.hide(cx);
                if this.expanded.take().is_some() {
                    cx.notify();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{ScrollDelta, ScrollEvent, ScrollHandle, TestAppContext, VisualTestContext};

    use super::*;

    const ROW: f32 = 20.;

    /// Rows 300 wide in a view 100 by 100.
    struct Rows {
        scroll: ScrollHandle,
        width: f32,
        expandable: ExpandableItemsHandler<usize>,
        pressed: Option<usize>,
        /// Resizes the view by its edges, as a popup.
        edges: Option<gpui::Entity<crate::window_mouse::WindowMouse>>,
    }

    impl Rows {
        fn hovered(row: usize) -> impl Fn(&mut Self, &bool, &mut Window, &mut Context<Self>) {
            move |this, hovered, window, cx| {
                let key = hovered.then_some(row);
                if hovered.to_owned() || this.expandable.key == Some(row) {
                    this.expandable.hover_key(key, false, |this| &mut this.expandable, Self::details, window, cx);
                }
            }
        }

        fn details(&mut self, _: &usize, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<ExpandableDetails> {
            let item = ExpandedItem { cell: bounds, visible_right: px(self.width), arc: 0., inset_right: 0., border: BORDER };
            Some(ExpandableDetails { item, background: gpui::black(), painter: Rc::new(|_, _| div().into_any_element()) })
        }
    }

    impl Render for Rows {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.expandable.focus_changed(false, |this| &mut this.expandable, Self::details, window, cx);
            let rows = (0..50usize).map(|row| {
                let hovered = move |this: &mut Self, _: &gpui::MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>| {
                    this.expandable.mouse_key(Some(row), false, |this| &mut this.expandable, Self::details, window, cx);
                };
                let recorder = self.expandable.bounds_recorder(&row);
                let pressed = cx.listener(move |this: &mut Self, _: &gpui::MouseDownEvent, _, _| this.pressed = Some(row));
                let row_element = div().id(row).relative().w(px(300.)).h(px(ROW)).children(recorder).on_mouse_move(cx.listener(hovered));
                row_element
                    .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
                    .on_hover(cx.listener(Self::hovered(row)))
                    .on_mouse_down(gpui::MouseButton::Left, pressed)
            });
            let rows = div().id("rows").size_full().overflow_y_scroll().track_scroll(&self.scroll).children(rows);
            let edges = self.edges.as_ref().map(|mouse| crate::window_mouse::resize_zones(mouse, size(10., 10.)));
            div().relative().w(px(self.width)).h(px(100.)).child(rows).children(edges)
        }
    }

    #[gpui::test]
    fn the_mouse_goes_onto_the_hint_and_presses_its_item(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (rows, mut cx) = cx.add_window_view(|_, cx| Rows {
            scroll: ScrollHandle::new(),
            width: 100.,
            expandable: Default::default(),
            pressed: None,
            edges: Some(cx.new(|_| Default::default())),
        });
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        let go = |x: f32, y: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(point(px(x), px(y)), None, gpui::Modifiers::default());
            cx.advance_clock(SHOW_DELAY);
            cx.run_until_parked_with_frame();
            cx.update(|window, cx| window.run_next_frame_callbacks(cx));
            cx.run_until_parked_with_frame();
        };
        let key = |cx: &mut VisualTestContext| rows.read_with(cx, |rows, _| rows.expandable.expanded().copied());
        go(50., 50., cx);
        assert_eq!(key(cx), Some(2));
        // A press on the view's own edge isn't the row's.
        cx.simulate_click(point(px(99.), px(50.)), gpui::Modifiers::default());
        assert_eq!(rows.read_with(cx, |rows, _| rows.pressed), None);
        // Out of the view and onto the hint.
        go(150., 50., cx);
        assert_eq!(key(cx), Some(2));
        let hint = rows.read_with(cx, |rows, _| rows.expandable.hint.shown.as_ref().and_then(|shown| shown.window.borrow().window));
        let mut hint = VisualTestContext::from_window(hint.expect("a hint").into(), cx);
        hint.run_until_parked_with_frame();
        // Its window starts at the view's edge, a border above its item.
        hint.simulate_mouse_move(point(px(60.), px(10.)), None, gpui::Modifiers::default());
        hint.simulate_click(point(px(60.), px(10.)), gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!((key(cx), rows.read_with(cx, |rows, _| rows.pressed)), (Some(2), Some(2)));
        // Away from it, over nothing of the view.
        hint.simulate_mouse_move(point(px(60.), px(90.)), None, gpui::Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(key(cx), None);
    }

    #[gpui::test]
    fn a_selection_shows_its_hint_unless_that_is_ignored(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        for ignored in [false, true] {
            let (rows, mut cx) = cx.add_window_view(|_, _| {
                let (scroll, mut expandable) = (ScrollHandle::new(), ExpandableItemsHandler::default());
                if ignored {
                    expandable.ignore_selection();
                }
                Rows { scroll, width: 100., expandable, pressed: None, edges: None }
            });
            let cx = &mut cx;
            cx.update(|window, _| window.activate_window());
            let settle = |cx: &mut VisualTestContext| {
                cx.advance_clock(SHOW_DELAY);
                cx.run_until_parked_with_frame();
                cx.update(|window, cx| window.run_next_frame_callbacks(cx));
                cx.run_until_parked_with_frame();
            };
            let select = |row: usize, cx: &mut VisualTestContext| {
                rows.update_in(cx, |rows, window, cx| {
                    rows.expandable.selection_change(Some(row), false, true, |this| &mut this.expandable, Rows::details, window, cx);
                    cx.notify();
                });
                settle(cx);
            };
            let key = |cx: &mut VisualTestContext| rows.read_with(cx, |rows, _| rows.expandable.expanded().copied());
            // The mouse starts in the first row.
            select(1, cx);
            assert_eq!(key(cx), Some(if ignored { 0 } else { 1 }));
            let position = point(px(50.), px(50.));
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            settle(cx);
            assert_eq!(key(cx), Some(2));
            select(3, cx);
            assert_eq!(key(cx), Some(if ignored { 2 } else { 3 }));
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(-4.))), ..Default::default() });
            cx.run_until_parked_with_frame();
            assert_eq!(key(cx), (!ignored).then_some(3));
        }
    }

    #[gpui::test]
    fn the_hint_goes_along_with_its_item(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let rows = |_: &mut Window, _: &mut Context<Rows>| Rows {
            scroll: ScrollHandle::new(),
            width: 100.,
            expandable: Default::default(),
            pressed: None,
            edges: None,
        };
        let (rows, mut cx) = cx.add_window_view(rows);
        let cx = &mut cx;
        cx.update(|window, _| window.activate_window());
        // In the third row.
        let position = point(px(50.), px(50.));
        let hover = |cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(position, None, gpui::Modifiers::default());
            cx.advance_clock(SHOW_DELAY);
            cx.run_until_parked_with_frame();
            // For the new key's item to be drawn.
            cx.update(|window, cx| window.run_next_frame_callbacks(cx));
            cx.run_until_parked_with_frame();
        };
        let turn = |y: f32, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollEvent { position, delta: ScrollDelta::Pixels(point(px(0.), px(y))), ..Default::default() });
            cx.run_until_parked_with_frame();
        };
        let origin = cx.update(|window, _| window.bounds().origin);
        // Its key and its left top corner in the owner's window.
        let hint = |cx: &mut VisualTestContext| {
            rows.read_with(cx, |rows, _| {
                let shown = rows.expandable.hint.shown.as_ref()?;
                let corner = shown.window.borrow().bounds.origin - origin;
                Some((rows.expandable.key?, f32::from(corner.x), f32::from(corner.y)))
            })
        };
        hover(cx);
        assert_eq!(hint(cx), Some((2, 100., 2. * ROW - BORDER)));
        let first = cx.update(|_, cx| cx.windows().len());
        assert_eq!(first, 2);
        // The same window, with no wait, and as high between two pixels.
        let height = |cx: &mut VisualTestContext| {
            rows.read_with(cx, |rows, _| rows.expandable.hint.shown.as_ref().map(|shown| shown.window.borrow().bounds.size.height))
        };
        turn(-12.5, cx);
        assert_eq!(height(cx), Some(px(ROW + 2. * BORDER)));
        turn(-17.5, cx);
        assert_eq!(height(cx), Some(px(ROW + 2. * BORDER)));
        assert_eq!(hint(cx), Some((2, 100., 2. * ROW - 30. - BORDER)));
        rows.update(cx, |rows, cx| {
            rows.width = 90.;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        assert_eq!(hint(cx), Some((2, 90., 2. * ROW - 30. - BORDER)));
        // Its row partly out of the view.
        turn(-15., cx);
        assert_eq!(hint(cx), None);
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
        // Back in the view, it waits for the mouse, which is in another row now.
        turn(15., cx);
        assert_eq!(hint(cx), None);
        hover(cx);
        assert_eq!(hint(cx), Some((4, 90., 4. * ROW - 30. - BORDER)));
        // Out of the view at once.
        turn(-300., cx);
        assert_eq!(hint(cx), None);
    }
}
