// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowDragHelper.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/AbstractDroppableStripe.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowToolbar.kt
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowDropArea.kt
// - platform/platform-impl/src/com/intellij/toolWindow/DropAreaHighlightComponent.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/StripeButtonSeparator.kt

//! Dragging a tool window by its stripe button or header (`ToolWindowDragHelper`, the New UI's):
//! the button's image follows the pointer; over a stripe's drop zone the stripe opens a slot where
//! the button would go, the area the tool window would dock in lights up and a tooltip names it;
//! dropping there moves the tool window, and dropping away from the stripes floats it.

use super::*;
use gpui::{Bounds, Point, point, size};
use jolt_ui::drag_image::{DragLook, DragWindow};
use jolt_ui::help_tooltip::TipPanel;
use jolt_ui::popup_window;

/// The ids `stripe_bounds` holds the stripe columns' bounds under.
pub(super) const LEFT_COLUMN: &str = "stripe-column-left";
pub(super) const RIGHT_COLUMN: &str = "stripe-column-right";

/// The key `island_bounds` holds the editors' island under.
pub(super) const EDITOR: &str = "editor";

/// The editors' component in the window (`EditorsSplitters`): their island with the margin around it.
pub(super) fn editors_component(islands: &StripeBounds, theme: &Theme) -> Option<Bounds<Pixels>> {
    let margin = if theme.is_islands() { islands::margin(theme) } else { px(0.) };
    islands.borrow().get(EDITOR).map(|island| island.dilate(margin))
}

/// `StripeButtonSeparator`'s height.
pub(super) const SEPARATOR_HEIGHT: f32 = 11.;
/// The drop area's height or width when no tool window of the side shows
/// (`getFirstVisibleToolWindowSize`'s `JBUI.scale(350)`).
const DEFAULT_TOOL_WINDOW_SIZE: f32 = 350.;
/// The width of a side's drop area where two tool windows go beside each other (`getDropArea`: 200 each).
const SIDE_BY_SIDE_WIDTH: f32 = 400.;
/// `StripeV2.containsPoint`: the bottom drop zone is at least the stripe and 40 pixels high.
const BOTTOM_ZONE_EXTRA: f32 = 40.;
/// The drop tooltip's distance from the dragged image (`relocate`'s `JBUI.scale(10)`).
const TOOLTIP_GAP: f32 = 10.;
/// The dragged image's opacity (`ToolWindowDragHelper.THUMB_OPACITY`).
const THUMB_OPACITY: f32 = 0.85;
/// The empty split half's placeholder in the stripe (`paintComponent`'s `JBUI.scale(30)` square,
/// dashed 4 on, 4 off).
const SPLIT_PLACEHOLDER_SIZE: f32 = 30.;

/// A tool window being dragged.
pub(super) struct StripeDrag {
    pub id: &'static str,
    /// The pointer, in the window.
    pub position: Point<Pixels>,
    /// The pointer's offset in the dragged image's stripe cell (`initialOffset`).
    pub grab: Point<Pixels>,
    /// All the button takes in its stripe, and where the part that its image shows starts there.
    pub button: gpui::Size<Pixels>,
    image: Bounds<Pixels>,
    pub target: Option<DropTarget>,
    /// The stripe that has room for the button: its own at first, then the one it was over at the last move
    /// (`AbstractDroppableStripe.isDroppingButton`).
    roomy: Option<(Anchor, bool)>,
    pub tooltip: Option<Entity<DropTooltip>>,
}

/// The More button being dragged to the other bar.
pub(super) struct MoreDrag;

/// Where a dragged tool window would go: its side and half (`setSideToolAndAnchor`), its place
/// among that group's buttons top to bottom, and the area it would dock in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DropTarget {
    pub anchor: Anchor,
    pub split: bool,
    pub slot: usize,
    pub area: Bounds<Pixels>,
}

/// `ToolWindowDropArea`: a side's drop area and its two halves, the tool windows' components
/// when two show (`hasBothComponents`).
pub(super) struct DropArea {
    pub bounds: Bounds<Pixels>,
    vertical: bool,
    halves: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

impl DropArea {
    fn new(bounds: Bounds<Pixels>, vertical: bool, halves: Option<(Bounds<Pixels>, Bounds<Pixels>)>) -> Self {
        Self { bounds, vertical, halves }
    }

    /// `splitDropTargetBounds`: the first half (whole pixels, rounded down) or the rest.
    fn half(&self, split: bool) -> Bounds<Pixels> {
        let b = self.bounds;
        if self.vertical {
            let half = (b.size.height / 2.).floor();
            if split {
                Bounds::new(point(b.left(), b.top() + half), size(b.size.width, b.size.height - half))
            } else {
                Bounds::new(b.origin, size(b.size.width, half))
            }
        } else {
            let half = (b.size.width / 2.).floor();
            if split {
                Bounds::new(point(b.left() + half, b.top()), size(b.size.width - half, b.size.height))
            } else {
                Bounds::new(b.origin, size(half, b.size.height))
            }
        }
    }

    /// `isSplit`: in the second half.
    fn is_split(&self, position: Point<Pixels>) -> bool {
        let second = self.target_bounds(true);
        if self.vertical { position.y >= second.top() } else { position.x >= second.left() }
    }

    /// `getTargetBounds`.
    fn target_bounds(&self, split: bool) -> Bounds<Pixels> {
        match self.halves {
            Some((first, second)) => {
                if split {
                    second
                } else {
                    first
                }
            }
            None => self.half(split),
        }
    }
}

/// The dragged button's image (`createStripeButtonDragImage`): its icon on
/// `ToolWindow.Button.DragAndDrop.buttonFloatingBackground`, the size of the button's area inside
/// the icon padding.
struct StripeButtonImage {
    icon: SharedString,
    area: gpui::Size<Pixels>,
}

impl Render for StripeButtonImage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let area = self.area;
        // `paintDraggingButton`: in the middle, in whole pixels, without the button's name.
        let icon_size = tool_window::stripe::icon_size(theme);
        let (x, y) = (((area.width - icon_size) / 2.).floor(), ((area.height - icon_size) / 2.).floor());
        div()
            // The whole window, which is a little larger than the button where the UI is scaled.
            .size_full()
            .min_w(area.width)
            .min_h(area.height)
            .bg(theme.color_or("ToolWindow.Button.DragAndDrop.buttonFloatingBackground", 0x393B40))
            .relative()
            .child(div().absolute().left(x).top(y).child(icon(self.icon.clone()).size(icon_size)))
    }
}

/// The image following the pointer in a window of its own (`DragImageDialog`), `grab` from its
/// top left (`initialOffset`); where there can be none (Wayland), in the frame.
pub(super) struct StripeDragImage {
    image: Entity<StripeButtonImage>,
    popup: Option<std::rc::Rc<DragWindow>>,
    area: gpui::Size<Pixels>,
    grab: Point<Pixels>,
    /// Where gpui holds the drag, from the pointer.
    offset: Point<Pixels>,
}

impl StripeDragImage {
    pub fn start(
        icon: SharedString,
        area: gpui::Size<Pixels>,
        grab: Point<Pixels>,
        offset: Point<Pixels>,
        window: &Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let image = cx.new(|_| StripeButtonImage { icon, area });
        cx.new(|cx| {
            // `isRoundedTabDuringDrag`: round corners with the islands (`PopupCornerType.RoundedWindow`),
            // and a dialog's shadow.
            let theme = cx.theme();
            let radius = theme.is_islands().then(|| popup_window::corner_radius(popup_window::PopupCornerType::RoundedWindow, cx));
            let look = DragLook { opacity: THUMB_OPACITY, shadow: true, radius };
            let bounds = Bounds::new(window.mouse_position() - grab, area);
            let popup = DragWindow::open_at(image.clone(), bounds, look, window, cx);
            Self { image, popup, area, grab, offset }
        })
    }
}

impl Render for StripeDragImage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `relocateImageView`: drawn again on each move of the drag.
        let size = self.area;
        if let Some(popup) = &self.popup {
            popup.place(window, Bounds::new(window.mouse_position() - self.grab, size), cx);
        }
        let shift = self.offset - self.grab;
        div().when(self.popup.is_none(), |d| {
            d.child(div().w(size.width).h(size.height).ml(shift.x).mt(shift.y).opacity(THUMB_OPACITY).child(self.image.clone()))
        })
    }
}

/// The tip naming the drop's place (`dropTooltipPopup`), a popup beside the image.
pub(super) struct DropTooltip {
    title: String,
    tip: Entity<TipPanel>,
    popup: Option<std::rc::Rc<DragWindow>>,
}

impl DropTooltip {
    fn show(title: String, bounds: Bounds<Pixels>, window: &Window, cx: &mut App) -> Entity<Self> {
        let tip = cx.new(|_| TipPanel(title.clone().into()));
        cx.new(|cx| {
            // `HelpTooltip.initPopupBuilder`.
            let radius = Some(popup_window::corner_radius(popup_window::PopupCornerType::RoundedTooltip, cx));
            let look = DragLook { opacity: 1., shadow: true, radius };
            let popup = DragWindow::open_at(tip.clone(), bounds, look, window, cx);
            Self { title, tip, popup }
        })
    }
}

impl Workbench {
    /// A group's buttons top to bottom, but `except`: a side's own group in its order, and the
    /// bottom groups, which stack up from the stripe's bottom.
    pub(super) fn stripe_group(&self, anchor: Anchor, split: bool, except: Option<&str>) -> Vec<&'static str> {
        let ids = self
            .tool_windows
            .iter()
            .filter(|tw| tw.anchor == anchor && tw.split == split && tw.on_stripe && self.available(tw) && Some(tw.id) != except)
            .map(|tw| tw.id);
        if anchor == Anchor::Bottom { ids.rev().collect() } else { ids.collect() }
    }

    /// The drag starts: its image's offset, and the button hidden from its stripe (`startDrag`).
    pub(super) fn start_stripe_drag(&mut self, id: &'static str, grab: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(tool) = self.tool_windows.iter().find(|tool| tool.id == id) else { return };
        let (metrics, button) = self.button_metrics(tool, cx);
        let image = Bounds::new(metrics.area_origin(), metrics.area(button));
        let roomy = Some((tool.anchor, tool.split));
        self.stripe_drag = Some(StripeDrag { id, position: Point::default(), grab, button, image, target: None, roomy, tooltip: None });
        cx.notify();
    }

    /// `relocate`: the drop target under the pointer.
    pub(super) fn stripe_drag_moved(&mut self, id: &'static str, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let target = self.drop_target(id, position, window, cx);
        let Some(drag) = &mut self.stripe_drag else { return };
        if drag.position != position || drag.target != target {
            drag.position = position;
            drag.target = target;
            drag.roomy = target.map(|target| (target.anchor, target.split));
            self.relocate_drop_tooltip(window, cx);
            cx.notify();
        }
    }

    /// `ToolWindowPane.getComponentAt(anchor)` for a side: its docked islands' components (the areas
    /// grown by the islands' frame), whole and per tool window; none when nothing docks there.
    fn docked_components(&self, anchor: Anchor, cx: &Context<Self>) -> Option<(Bounds<Pixels>, Vec<Bounds<Pixels>>)> {
        let theme = cx.theme();
        let frame = if theme.is_islands() { islands::margin(theme) } else { px(0.) };
        let islands = self.island_bounds.borrow();
        let parts: Vec<Bounds<Pixels>> = self
            .visible(anchor)
            .iter()
            .filter_map(|tw| islands.get(tw.id))
            .map(|bounds| Bounds::new(bounds.origin - point(frame, frame), bounds.size + size(frame * 2., frame * 2.)))
            .collect();
        let first = *parts.first()?;
        let whole = parts.iter().fold(first, |all, part| all.union(part));
        Some((whole, parts))
    }

    /// The pane, between the stripes and from the main toolbar to the status bar, which the editors' component or a docked
    /// one reaches.
    fn pane_bounds(&self, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let bounds = self.stripe_bounds.borrow();
        let (left, right) = (bounds.get(LEFT_COLUMN)?, bounds.get(RIGHT_COLUMN)?);
        let height = self.splitter_sizes(window, cx).1;
        Some(Bounds::new(point(left.right(), left.top()), size(right.left() - left.right(), height)))
    }

    /// The pane's edge at `anchor` as large as the tool window's part of the frame (`getAdjustedPaneContentsScreenBounds`).
    fn pane_edge(&self, tool: &ToolWindowInfo, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let pane = self.pane_bounds(window, cx)?;
        let frame = window.viewport_size();
        let (width, height) = ((frame.width * tool.weight).floor(), (frame.height * tool.weight).floor());
        Some(match tool.anchor {
            Anchor::Left => Bounds::new(pane.origin, size(width, pane.size.height)),
            Anchor::Right => Bounds::new(point(pane.right() - width, pane.top()), size(width, pane.size.height)),
            Anchor::Bottom => Bounds::new(point(pane.left(), pane.bottom() - height), size(pane.size.width, height)),
        })
    }

    /// `StripeV2.getDropArea` (`getToolWindowDropAreaBounds`): a side's docked component, or else the
    /// pane's edge as wide as the side's first shown tool window (350 without one, and 400 where they go beside each other),
    /// as tall as the editors' component; the bottom's, or else the pane's bottom quarter, at least 200 high. The
    /// halves are its two tool windows' components (`ToolWindowDropArea`), or its halves.
    fn drop_area(&self, anchor: Anchor, window: &Window, cx: &Context<Self>) -> Option<DropArea> {
        let theme = cx.theme();
        let editor = editors_component(&self.island_bounds, theme);
        let vertical = docked_areas::Arrangement::get(cx).is_stacked(anchor);
        if let Some((whole, parts)) = self.docked_components(anchor, cx) {
            return Some(DropArea::new(whole, vertical, (parts.len() == 2).then(|| (parts[0], parts[1]))));
        }
        let pane = self.pane_bounds(window, cx)?;
        let bounds = match anchor {
            Anchor::Bottom => {
                let height = px(200.).max(pane.size.height / 4.);
                Bounds::new(point(pane.left(), pane.bottom() - height), size(pane.size.width, height))
            }
            side => {
                // `getFirstVisibleToolWindowSize`: none is docked here, so one that floats.
                let floating = self.tool_windows.iter().find(|tool| tool.anchor == side && tool.visible);
                let width = match floating {
                    _ if !vertical => px(SIDE_BY_SIDE_WIDTH),
                    Some(tool) => (window.viewport_size().width * tool.weight).floor(),
                    None => px(DEFAULT_TOOL_WINDOW_SIZE),
                };
                let x = if side == Anchor::Left { pane.left() } else { pane.right() - width };
                let (y, height) = editor.map_or((pane.top(), pane.size.height), |editor| (editor.top(), editor.size.height));
                Bounds::new(point(x, y), size(width, height))
            }
        };
        Some(DropArea::new(bounds, vertical, None))
    }

    /// `getTargetStripeByDropLocation` (`StripeV2.containsPoint`) and the stripe's layout of the
    /// drop (`recomputeBounds`): the stripe under the pointer, the tool window's own first; where in
    /// its group the button would go; and what lights up (`getSideDropTarget`, or the stripe's area
    /// halved by the drop's side).
    fn drop_target(&self, id: &'static str, position: Point<Pixels>, window: &Window, cx: &Context<Self>) -> Option<DropTarget> {
        let theme = cx.theme();
        let tool = self.tool_windows.iter().find(|tw| tw.id == id)?;
        let bounds = self.stripe_bounds.borrow();
        let (left_column, right_column) = (*bounds.get(LEFT_COLUMN)?, *bounds.get(RIGHT_COLUMN)?);
        drop(bounds);
        let dragged = f32::from(self.button_metrics(tool, cx).1.height);
        // The groups' buttons without the dragged one, by their heights.
        let heights = |anchor, split| self.button_heights(&self.stripe_group(anchor, split, Some(id)), cx);
        let (left_size, right_size, bottom_size) = self.fitted_sizes(window, cx);
        let shown = |anchor| !self.visible(anchor).is_empty();
        let default = px(DEFAULT_TOOL_WINDOW_SIZE);
        let editor_bottom = editors_component(&self.island_bounds, theme).map(|editor| editor.bottom());
        // The status bar's top (`rootPane.height - getStatusBarHeight()`).
        let pane_bottom = editor_bottom.map_or(left_column.bottom(), |bottom| bottom.max(left_column.bottom()));

        // (anchor, split) of the stripes: the left toolbar's top and bottom, the right's.
        let stripes = [(Anchor::Left, false), (Anchor::Bottom, false), (Anchor::Bottom, true), (Anchor::Right, false)];
        let preferred = if tool.anchor == Anchor::Bottom { (Anchor::Bottom, tool.split) } else { (tool.anchor, false) };
        let toolbar = |anchor: Anchor, split: bool| {
            if anchor == Anchor::Left || (anchor == Anchor::Bottom && !split) { left_column } else { right_column }
        };
        let contains = |(anchor, split): (Anchor, bool)| -> bool {
            let column = toolbar(anchor, split);
            let over_toolbar = column.contains(&position);
            if !over_toolbar && let Some(area) = self.drop_area(anchor, window, cx) {
                return area.bounds.contains(&position) && (anchor != Anchor::Bottom || area.is_split(position) == split);
            }
            match anchor {
                // The top half of the toolbar, with the side's tool window width beside it.
                Anchor::Left | Anchor::Right => {
                    let width = match (anchor, shown(anchor)) {
                        (_, false) => default,
                        (Anchor::Left, true) => left_size,
                        _ => right_size,
                    };
                    let x = if anchor == Anchor::Left { column.left() } else { column.left() - width };
                    Bounds::new(point(x, column.top()), size(column.size.width + width, column.size.height / 2.)).contains(&position)
                }
                // A quarter of the window above the status bar, as high as the shown bottom tool
                // window and at least the stripe and 40.
                Anchor::Bottom => {
                    let stripe_height = px(heights(Anchor::Bottom, split).iter().sum());
                    let height = (if shown(Anchor::Bottom) { bottom_size } else { default }).max(stripe_height + px(BOTTOM_ZONE_EXTRA));
                    let left = crate::project_sidebar::width(cx);
                    let half = (window.viewport_size().width - left) / 2.;
                    let x = if split { left + half } else { left };
                    Bounds::new(point(x, pane_bottom - height), size(half, height)).contains(&position)
                }
            }
        };
        let stripe = std::iter::once(preferred).chain(stripes).find(|&stripe| contains(stripe))?;
        let (anchor, stripe_split) = stripe;
        let column = toolbar(anchor, stripe_split);
        let over_toolbar = column.contains(&position);
        let area = self.drop_area(anchor, window, cx)?;

        // The slot: before the first item whose middle is below the pointer, the point kept within
        // the stripe (`processDropButton`).
        let y = position.y.clamp(column.top(), column.bottom());
        let (layout_split, slot) = match anchor {
            Anchor::Bottom => {
                let group = heights(Anchor::Bottom, stripe_split);
                // The stripe is as high as its buttons and the room for the dragged one.
                let roomy = self.stripe_drag.as_ref().is_some_and(|drag| drag.roomy == Some((anchor, stripe_split)));
                let height = group.iter().sum::<f32>() + if roomy { dragged } else { 0. };
                let mut y = (f32::from(y - column.bottom()) + height).max(0.);
                let slot = group.iter().position(|height| {
                    let is_before = y < (height / 2.).floor();
                    y -= height;
                    is_before
                });
                (stripe_split, slot.unwrap_or(group.len()))
            }
            // The stripe starts below its border.
            side => stripes::side_slot(f32::from(y - column.top()) - 1., &heights(side, false), &heights(side, true), dragged),
        };
        // `getSideDropTarget`: over the toolbar, the stripe's side unless the area has two tool
        // windows; away from it, the half under the pointer.
        let side_target = if over_toolbar { area.halves.map(|_| layout_split) } else { Some(area.is_split(position)) };
        let split = side_target.unwrap_or(layout_split);
        let highlight = area.target_bounds(split);
        let group_len = self.stripe_group(anchor, split, Some(id)).len();
        let slot = if split == layout_split { slot.min(group_len) } else { group_len };
        Some(DropTarget { anchor, split, slot, area: highlight })
    }

    /// `processDragFinish`: onto a stripe, the tool window takes the slot and shows
    /// (`AbstractDroppableStripe.finishDrop`); over its own docked area, nothing changes; anywhere
    /// else it floats where it was dropped.
    pub(super) fn stripe_drag_dropped(&mut self, position: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.stripe_drag.take() else { return };
        if let Some(position) = position {
            drag.target = self.drop_target(drag.id, position, window, cx);
            drag.position = position;
        }
        cx.notify();
        let id = drag.id;
        if let Some(target) = drag.target {
            self.redock(id, window, cx);
            self.hide_tool_window(id, window, cx);
            let mut order = self.stripe_group(target.anchor, target.split, Some(id));
            order.insert(target.slot.min(order.len()), id);
            if target.anchor == Anchor::Bottom {
                order.reverse();
            }
            let Some(index) = self.tool_windows.iter().position(|tw| tw.id == id) else { return };
            let mut tool = self.tool_windows.remove(index);
            tool.anchor = target.anchor;
            tool.split = target.split;
            tool.on_stripe = true;
            // Before the next of its group, else after the previous, else last.
            let at = order.iter().position(|other| *other == id).unwrap_or_default();
            let next = order.get(at + 1).and_then(|next| self.tool_windows.iter().position(|tw| tw.id == *next));
            let previous = at.checked_sub(1).and_then(|p| order.get(p)).and_then(|p| self.tool_windows.iter().position(|tw| tw.id == *p));
            let insert = next.or(previous.map(|p| p + 1)).unwrap_or(self.tool_windows.len());
            self.tool_windows.insert(insert, tool);
            // `finishDrop`: `showToolWindow`, which doesn't take the focus.
            self.make_visible(id, window, cx);
            return;
        }
        let Some(tool) = self.tool_windows.iter().find(|tw| tw.id == id) else { return };
        // `isPointInVisibleDockedToolWindow`: dropped back on itself.
        if tool.visible && !tool.floating {
            let own = self.pane_edge(tool, window, cx);
            if own.is_none_or(|own| own.contains(&drag.position)) {
                return;
            }
        }
        // `setToolWindowType(FLOATING)` at the drop point, its floating size or its part of the frame
        // (`getDefaultFloatingToolWindowSize`).
        let last = tool.floating_bounds.map(area_from_screen);
        let size = last.or_else(|| self.pane_edge(tool, window, cx)).map(|bounds| bounds.size);
        let Some(size) = size else { return };
        let origin = window.bounds().origin + drag.position - drag.grab;
        if let Some(tool) = self.tool_windows.iter_mut().find(|tw| tw.id == id) {
            tool.floating_bounds = Some(area_to_screen(Bounds::new(origin, size)));
        }
        self.float_tool(id, window, cx);
        self.show_tool_window(id, window, cx);
    }

    /// Where a tip `tip` large goes for the drop on `target`: beside the image, on the side away
    /// from the target's edge.
    fn drop_tooltip_bounds(&self, drag: &StripeDrag, target: DropTarget, tip: gpui::Size<Pixels>) -> Bounds<Pixels> {
        let left_side = matches!((target.anchor, target.split), (Anchor::Left, _) | (Anchor::Bottom, false));
        // The image is the dragged button's area, inside its own stripe's icon padding.
        let image = Bounds::new(drag.position - drag.grab + drag.image.origin, drag.image.size);
        let y = image.top() + px((f32::from(image.size.height - tip.height) / 2.).trunc());
        let x = if left_side { image.right() + px(TOOLTIP_GAP) } else { image.left() - px(TOOLTIP_GAP) - tip.width };
        Bounds::new(point(x, y), tip)
    }

    /// `relocate`'s tooltip: shown for the target's place, again for another, moved with the image.
    fn relocate_drop_tooltip(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.stripe_drag else { return };
        let tooltip = drag.target.map(|target| {
            let side_by_side = docked_areas::Arrangement::get(cx).is_side_by_side(target.anchor);
            let place = window_actions::place_name(target.anchor, target.split, side_by_side, cx);
            let title = format!("Move to {place}");
            match drag.tooltip.clone().filter(|tooltip| tooltip.read(cx).title == title) {
                Some(tooltip) => {
                    let (tip, popup) = (tooltip.read(cx).tip.clone(), tooltip.read(cx).popup.clone());
                    let size = tip.read(cx).size(window, cx);
                    let bounds = self.drop_tooltip_bounds(drag, target, size);
                    if let Some(popup) = popup {
                        popup.place(window, bounds, cx);
                    }
                    tooltip
                }
                None => {
                    let size = TipPanel(title.clone().into()).size(window, cx);
                    let bounds = self.drop_tooltip_bounds(drag, target, size);
                    DropTooltip::show(title, bounds, window, cx)
                }
            }
        });
        if let Some(drag) = &mut self.stripe_drag {
            drag.tooltip = tooltip;
        }
    }

    /// The drop's highlights over the frame: the area the tool window would dock in
    /// (`DropAreaHighlightComponent` in `ToolWindow.DragAndDrop.areaBackground`, rounded as the
    /// islands are) and the tooltip naming it beside the dragged image (`getDropTooltipTitle`).
    pub(super) fn render_stripe_drag_overlay(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let theme = cx.theme();
        if let Some(side) = self.more_drag {
            // `relocate`: a third of the frame at the side the More button would go to.
            let (left, height) = (crate::project_sidebar::width(cx), window.viewport_size().height);
            let frame = window.viewport_size().width - left;
            let x = if side == Anchor::Left { px(0.) } else { px(1.) + (frame * 2. / 3.).floor() };
            let area = Bounds::new(point(left + x, px(0.)), size((frame / 3.).floor(), height));
            return Some(div().absolute().top_0().left_0().size_full().child(drop_highlight(area, theme)).into_any_element());
        }
        let drag = self.stripe_drag.as_ref()?;
        let target = drag.target?;
        // The tip, where it can't have a window.
        let tooltip = drag.tooltip.as_ref().map(|tooltip| tooltip.read(cx)).filter(|tooltip| tooltip.popup.is_none());
        let tooltip = tooltip.map(|tooltip| {
            let bounds = self.drop_tooltip_bounds(drag, target, gpui::Size::default());
            div().absolute().left(bounds.left()).top(bounds.top()).child(tooltip.tip.clone())
        });
        Some(div().absolute().top_0().left_0().size_full().child(drop_highlight(target.area, theme)).children(tooltip).into_any_element())
    }
}

/// `DropAreaHighlightComponent`: `area` in the drop's color, rounded as the islands are.
fn drop_highlight(area: Bounds<Pixels>, theme: &Theme) -> Div {
    // `createDropAreaShape` with `TabsUtil.getDropAreaArc`: the islands' arc, a diameter, none
    // without islands.
    let arc = if theme.is_islands() { px(theme.int("Island.arc", 16) as f32) / 2. } else { px(0.) };
    div()
        .absolute()
        .left(area.left())
        .top(area.top())
        .w(area.size.width)
        .h(area.size.height)
        .rounded(arc)
        .bg(theme.color_or("ToolWindow.DragAndDrop.areaBackground", 0x366ACF))
}

/// The empty half's mark beside a separator shown for the drop (`AbstractDroppableStripe.paintComponent`): a 30 pixel square of four
/// lines in `ToolWindow.Button.DragAndDrop.buttonDropBorderColor`, each dashed 4 on, 4 off from its start with square caps, centered
/// in the room `button` for the dropped button.
pub(super) fn empty_half(button: gpui::Size<Pixels>, theme: &Theme) -> Div {
    let border = theme.color_or("ToolWindow.Button.DragAndDrop.buttonDropBorderColor", 0x548AF7);
    let size = SPLIT_PLACEHOLDER_SIZE;
    let x = ((f32::from(button.width) - size) / 2.).trunc();
    let y = ((f32::from(button.height) - size) / 2.).trunc();
    div().w(button.width).h(button.height).flex_none().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                use jolt_ui::java2d::{Paint, Segment, Stroke, paint_path};
                let (x0, y0) = (f32::from(bounds.left()) + x, f32::from(bounds.top()) + y);
                let stroke = Stroke::new(border, 1.).dashed(4., 4.);
                // Each `drawLine` dashes from its own start: top left to right, the right side down,
                // the left side down, the bottom right to left.
                for (from, to) in [
                    ((x0, y0), (x0 + size, y0)),
                    ((x0 + size, y0), (x0 + size, y0 + size)),
                    ((x0, y0), (x0, y0 + size)),
                    ((x0 + size, y0 + size), (x0, y0 + size)),
                ] {
                    let segments = [Segment::Move(from.0, from.1), Segment::Line(to.0, to.1)];
                    paint_path(
                        &segments,
                        Paint { fill: None, stroke: Some(stroke), normalize: jolt_ui::java2d::StrokeControl::Unsmoothed },
                        bounds,
                        window,
                        cx,
                    );
                }
            },
        )
        .size_full(),
    )
}
