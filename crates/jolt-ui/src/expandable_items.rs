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

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Point, Render, Styled,
    Window, WindowHandle, canvas, div, point, px, size,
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
    /// Closes the hint with its owner, as a `JWindow` goes with the window that owns it.
    _owner_closed: gpui::Subscription,
}

impl Render for Hint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let viewport = window.viewport_size();
        let content = (self.painter)(window, cx);
        let (owner, origin) = (self.owner, self.origin_in_owner);
        // `MouseEventAdapter.redispatch`: the event at the same place in the owner.
        let redispatch = move |input: gpui::PlatformInput, cx: &mut App| {
            cx.defer(move |cx| {
                owner.update(cx, |_, window, cx| window.dispatch_event(input, cx)).ok();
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
            // The window's text in the UI font, as the owner's.
            .font(font)
            .text_size(font_size)
            .size_full()
            .relative()
            // The background and the border, as Java2D fills them into the hint's image: without
            // antialiasing, a pixel in where its center is (`createPopupContent`).
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        // Where the UI is scaled, the height needn't be whole: the row above the last line is lower then.
                        let mut y = 0.;
                        while y < height {
                            let in_border = y < line || y >= height - line;
                            let next = if in_border { (y + 1.).min(height) } else { (y + 1.).min(height - line) };
                            let outer = shape_right(y, width, height, arc, 0.);
                            let inner = shape_right(y, width, height, arc, line);
                            let top = bounds.origin.y + px(y);
                            let row = |from: f32, to: f32, color: Hsla, window: &mut Window| {
                                if to > from {
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(point(bounds.origin.x + px(from), top), size(px(to - from), px(next - y))),
                                        color,
                                    ));
                                }
                            };
                            if in_border {
                                row(0., outer, border, window);
                            } else {
                                row(0., inner, background, window);
                                row(inner, outer, border, window);
                            }
                            y = next;
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            // The renderer, kept off the rounded end unless it rounds its own.
            .child(
                div()
                    .absolute()
                    .top(px(line))
                    .left_0()
                    .w(px(width - line - if arc > 0. && line > 0. { (arc / 2.).ceil() } else { 0. }))
                    .h(px(height - 2. * line))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(self.shift.x)
                            .top(self.shift.y - px(line))
                            .w(self.item_size.width)
                            .h(self.item_size.height)
                            .child(content),
                    ),
            )
            .on_any_mouse_down(move |event, _, cx| {
                down(gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { position: origin + event.position, ..event.clone() }), cx)
            })
            .capture_any_mouse_up(move |event, _, cx| {
                up(gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { position: origin + event.position, ..event.clone() }), cx)
            })
            .on_mouse_move(move |event, _, cx| {
                moved(gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent { position: origin + event.position, ..event.clone() }), cx)
            })
            .on_scroll(move |event, _, cx| {
                wheel(gpui::PlatformInput::Scroll(gpui::ScrollEvent { position: origin + event.position, ..event.clone() }), cx)
            })
    }
}

/// The right end of row `y` of the hint's shape (`RoundRectangle2D(-arc, 0, width + arc,
/// height, arc, arc)`), shrunk by `inset` at the top, the bottom and the end: the pixels whose
/// centers are inside it, as Java2D fills a shape without antialiasing.
fn shape_right(y: f32, width: f32, height: f32, arc: f32, inset: f32) -> f32 {
    let center_y = y + 0.5;
    let (top, bottom, right) = (inset, height - inset, width - inset);
    if center_y < top || center_y > bottom {
        return 0.;
    }
    let radius = arc / 2.;
    if radius <= 0. {
        return right;
    }
    // Within a corner's height, the ellipse's edge; elsewhere, the straight end.
    let dy = if center_y < top + radius {
        top + radius - center_y
    } else if center_y > bottom - radius {
        center_y - (bottom - radius)
    } else {
        return right;
    };
    let dx = (radius * radius - dy * dy).max(0.).sqrt();
    let edge = right - radius + dx;
    // The last pixel whose center is inside.
    (edge - 0.5).ceil().max(0.)
}

/// Where the hint's window lands once open.
type HintSlot = Rc<std::cell::Cell<Option<WindowHandle<Hint>>>>;

/// The hint, shown for one item at a time.
#[derive(Default)]
pub struct ExpandableItems {
    /// The hint's window, once open, and its item.
    window: Option<(HintSlot, ExpandedItem)>,
}

impl ExpandableItems {
    /// Whether the hint shows `item`.
    pub fn shows(&self, item: &ExpandedItem) -> bool {
        self.window.as_ref().is_some_and(|(_, shown)| shown == item)
    }

    /// `doHandleSelectionChange` and `calcToolTipDetails`: the hint for `item` in `owner`, drawn by
    /// `painter` over `background`, or none when the item isn't cut off. The painter shouldn't
    /// read the owner's entities: GPUI would then run their window updates in the hint's window.
    pub fn show(&mut self, item: ExpandedItem, background: Hsla, painter: ItemPainter, owner: &Window, cx: &mut App) {
        // The hint showing for the same item is drawn afresh (`createPopupContent` makes a new
        // image), with the background the item has now, such as once its row is selected.
        if self.shows(&item) {
            if let Some(handle) = self.window.as_ref().and_then(|(slot, _)| slot.get()) {
                handle
                    .update(cx, |hint, _, cx| {
                        hint.background = background;
                        hint.painter = painter;
                        cx.notify();
                    })
                    .ok();
            }
            return;
        }
        self.hide(cx);
        if !item.is_cut_off() {
            return;
        }
        let cell = item.cell;
        // The hint starts at the visible edge, a border above the cell, as wide as what is cut
        // off and a border, as tall as the cell and the borders.
        let width = cell.right() - px(item.inset_right) - item.visible_right + px(item.border);
        let height = cell.size.height + px(2. * item.border);
        let owner_origin = owner.bounds().origin;
        let hint = Bounds::new(owner_origin + point(item.visible_right, cell.origin.y - px(item.border)), size(width, height));
        let hint = crate::ide_scale::whole_units(hint);
        let origin_in_owner = hint.origin - owner_origin;
        let shift = cell.origin - origin_in_owner;
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(hint)),
            titlebar: None,
            focus: false,
            show: true,
            kind: gpui::WindowKind::PopUp,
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
        let owner_handle = owner.window_handle();
        let item_size = cell.size;
        let task = cx.open_window(options, move |window, cx| {
            // `MovablePopup`'s heavyweight `JWindow`: borderless and without a shadow
            // (`myWindowShadow` stays false, so `Window.shadow` is false), which on macOS also
            // leaves out the rim the window server draws around a shadowed window; the hint's
            // own border is painted in its content, open at the cell's side.
            crate::drag_image::make_popup(window, None, false, false, cx);
            // `MovablePopup`'s window isn't focusable: a click on the hint leaves the owner active.
            crate::drag_image::make_unfocusable(window);
            let arc = item.arc;
            let own = window.window_handle();
            let owner_closed = cx.on_window_closed(move |cx, closed| {
                if closed == owner_handle.window_id() {
                    cx.defer(move |cx| {
                        own.update(cx, |_, window, _| window.remove_window()).ok();
                    });
                }
            });
            cx.new(|_| Hint {
                painter,
                shift,
                item_size,
                background,
                arc,
                line: item.border,
                owner: owner_handle,
                origin_in_owner,
                _owner_closed: owner_closed,
            })
        });
        let slot: HintSlot = Rc::default();
        let opened = slot.clone();
        cx.spawn(async move |cx| {
            let Ok(handle) = task.await else { return };
            // Hidden before it opened: closed at once.
            if Rc::strong_count(&opened) == 1 {
                cx.update(|cx| handle.update(cx, |_, window, _| window.remove_window()).ok());
            } else {
                opened.set(Some(handle));
            }
        })
        .detach();
        self.window = Some((slot, item));
    }

    /// `hideHint`.
    pub fn hide(&mut self, cx: &mut App) {
        if let Some((slot, _)) = self.window.take()
            && let Some(handle) = slot.take()
        {
            cx.defer(move |cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
            });
        }
    }

    /// Redraws the hint, its item having changed.
    pub fn refresh(&self, cx: &mut App) {
        if let Some(handle) = self.window.as_ref().and_then(|(slot, _)| slot.get()) {
            handle.update(cx, |_, window, _| window.refresh()).ok();
        }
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
    /// The key item's bounds at its last paint, with the key they belong to: until a new key's
    /// item paints, the bounds are the one before's.
    bounds: Rc<std::cell::RefCell<Option<(K, Bounds<Pixels>)>>>,
    /// The key whose hint shows (`getExpandedItems`).
    expanded: Option<K>,
    enabled: bool,
    was_focused: bool,
    /// Its window never has the focus, so that it isn't needed (`CompletionExtender.onFocusLost`).
    ignores_focus: bool,
    /// Tells when the owner is no longer drawn.
    drawn: Option<(gpui::EntityId, gpui::Subscription)>,
}

/// A state of the owner's, which goes with the first frame without the owner.
struct Drawn;

impl<K> Default for ExpandableItemsHandler<K> {
    fn default() -> Self {
        Self {
            hint: ExpandableItems::default(),
            key: None,
            bounds: Rc::default(),
            expanded: None,
            enabled: true,
            was_focused: false,
            ignores_focus: false,
            drawn: None,
        }
    }
}

impl<K: Clone + PartialEq + 'static> ExpandableItemsHandler<K> {
    pub fn ignoring_focus() -> Self {
        Self { ignores_focus: true, ..Self::default() }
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
            let (bounds, key) = (self.bounds.clone(), key.clone());
            canvas(move |area, _, _| *bounds.borrow_mut() = Some((key.clone(), area)), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .into_any_element()
        })
    }

    /// `handleMouseEvent`, on each move over the owner: the item under the mouse, if another,
    /// becomes the key.
    pub fn mouse_key<V: 'static>(
        &mut self,
        key: Option<K>,
        focused: bool,
        handler: HandlerOf<V, K>,
        details: DetailsOf<V, K>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        if key != self.key {
            self.selection_change(key, true, focused, handler, details, window, cx);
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
        self.hide_with_owner(handler, window, cx);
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
    /// `hierarchyChanged`). For each render of an owner that doesn't call [`Self::focus_changed`].
    pub fn hide_with_owner<V: 'static>(&mut self, handler: HandlerOf<V, K>, window: &mut Window, cx: &mut Context<V>) {
        let drawn = window.use_keyed_state("expandable-items", cx, |_, _| Drawn);
        if self.drawn.as_ref().is_none_or(|(id, _)| *id != drawn.entity_id()) {
            let released = cx.observe_release(&drawn, move |view, _, cx| handler(view).hide_hint(cx));
            self.drawn = Some((drawn.entity_id(), released));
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
        let recorded = this.bounds.borrow().clone();
        let bounds = match recorded {
            Some((recorded, bounds)) if recorded == key => bounds,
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
        if !window.is_window_active() && !this.ignores_focus {
            this.hide_hint(cx);
            return;
        }
        let shown = details(view, &key, bounds, window, cx).filter(|details| details.item.is_cut_off());
        let this = handler(view);
        match shown {
            Some(details) => {
                this.hint.show(details.item, details.background, details.painter, window, cx);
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
