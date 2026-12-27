// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/TabsUtil.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/DragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/multiRow/MultiRowLayout.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayout.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/DockableEditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorTabbedContainer.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/EditorWindow.kt (computeIndexToSelect)
// - platform/platform-impl/src/com/intellij/ui/DropAreaShape.kt

//! Dragging a tab: along its row or column, where the others make room for it, and out of it, to another place in a row, to a
//! side of an editor, or into a window of its own.

use std::ops::Range;

use gpui::{MouseMoveEvent, MouseUpEvent, Point, WeakEntity};
use jolt_ui::UiSettings;
use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType};
use jolt_ui::popup_menu::ActionTexts;

use super::groups::DragImage;
use super::tab_rows::Place;
use super::tab_strip::{Strip, TabButton};
use super::*;

/// `MouseDragHelper.DRAG_START_DEADZONE`.
const START_DISTANCE: f64 = 7.;
/// Registry key `ide.tabbedPane.dragOutMultiplier`: how far a tab goes aside, in parts of its size, before it leaves its row.
pub(super) const OUT_RATIO: f32 = 0.1;
/// `TabsUtil.UNSCALED_DROP_TOLERANCE`: how far beside a row a tab still drops into it.
pub(super) const DROP_TOLERANCE: f32 = 15.;

/// A tab that was pressed, and may be dragged since (`DragHelper`).
pub(super) struct TabDrag {
    path: PathBuf,
    side: usize,
    window: gpui::AnyWindowHandle,
    /// Where it was pressed, in the window.
    pressed: Point<Pixels>,
    stage: Stage,
    /// The group under the pointer.
    over: Option<usize>,
    /// `MouseDragHelper.dispatchKeyEvent`.
    escape: Option<gpui::Subscription>,
}

enum Stage {
    Pressed,
    Along(Along),
    /// It has left its row (`processDragOut`): GPUI's drag shows its image.
    Out,
    /// Nothing until the button is released.
    Cancelled,
}

/// A tab moving along its row or column.
struct Along {
    /// How far from the label's start and its top it was pressed (`myHoldDelta`).
    hold: (f32, f32),
    /// Where the label is, and how long it was when it was pressed (`dragRec`), which may be more than it is in its new place.
    start: f32,
    length: f32,
    /// Where its place in the row is (`dragOriginalRec`), and the top of that row.
    place: Range<f32>,
    top: f32,
}

impl TabDrag {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn has_started(&self) -> bool {
        !matches!(self.stage, Stage::Pressed)
    }

    /// The tab dragged since it was pressed in the group `side`, and where it is while it moves along its row.
    pub fn label(&self, side: usize) -> Option<(&Path, Option<f32>)> {
        let moved = match &self.stage {
            Stage::Along(along) => Some(along.start),
            Stage::Out => None,
            Stage::Pressed | Stage::Cancelled => return None,
        };
        (self.side == side).then_some((&self.path, moved))
    }

    /// Whether the tab at `path` of the group `side` is out of its row.
    pub fn is_out(&self, path: &Path, side: usize) -> bool {
        matches!(self.stage, Stage::Out) && self.side == side && self.path == path
    }
}

/// Where a dragged tab goes when it is dropped: into the group `side`, before the label at `index` (`dropInfoIndex`) or beside
/// its editors (`dropSide`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DropPlace {
    pub side: usize,
    pub index: Option<usize>,
    pub zone: Option<Zone>,
    /// Whether the pointer is in the row that only pinned tabs are in (`dropInPinnedRow`).
    pub in_pinned_row: bool,
}

impl DropPlace {
    /// `index` without the dragged tab, which was at the place `start` of the group `from`, and has left it by then.
    fn place_without(self, start: usize, from: usize) -> Option<usize> {
        self.index.map(|place| if self.side == from && start < place { place - 1 } else { place })
    }

    /// `DockableEditorTabbedContainer.isSameWindowCenterDrop`: nothing happens to a tab dropped over the middle of its own group's
    /// editors, or on its own place unless that says whether it is pinned.
    fn keeps(self, start: usize, from: usize, options: &TabOptions) -> bool {
        let is_own_place = || !options.pinned_apart && self.place_without(start, from).is_none_or(|place| place == start);
        self.side == from && (self.zone == Some(Zone::Center) || self.zone.is_none() && is_own_place())
    }

    /// `JBTabsImpl.doLayout`: where the label for the dragged tab shows among a group's `count` labels, of which the one at
    /// `same` is the same file's.
    pub fn label(self, count: usize, same: Option<usize>) -> Option<usize> {
        match self.index.filter(|&index| index < count) {
            Some(index) => same.is_none_or(|same| index != same && index != same + 1).then_some(index),
            None => same.is_none_or(|same| self.index.is_some() && same + 1 != count).then_some(count),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Zone {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

impl Zone {
    /// `TabsUtil.getDropSideFor`: `bounds` is cut into four trapezoids along its sides and a center. The registry key
    /// `ide.tabbedPane.dragToSplitRatio` is 0.2.
    fn at(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<Self> {
        let by = position - bounds.origin;
        let (x, y) = (by.x / bounds.size.width, by.y / bounds.size.height);
        let sides = [(1. - x, Self::Right), (x, Self::Left), (1. - y, Self::Bottom), (y, Self::Top)];
        let nearest = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
        bounds.contains(&position).then(|| nearest.filter(|(distance, _)| *distance < 0.2).map_or(Self::Center, |(_, zone)| zone))
    }

    /// `TabsUtil.updateBoundsWithDropSide`.
    fn part(self, bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        let mut part = bounds;
        let half = bounds.size.map(|length| (length / 2.).floor());
        match self {
            Self::Center => {}
            Self::Left => part.size.width = half.width,
            Self::Top => part.size.height = half.height,
            Self::Right => (part.origin.x, part.size.width) = (bounds.origin.x + half.width, bounds.size.width - half.width),
            Self::Bottom => (part.origin.y, part.size.height) = (bounds.origin.y + half.height, bounds.size.height - half.height),
        }
        part
    }
}

/// `JBUI.CurrentTheme.DragAndDrop.Area.BACKGROUND`.
pub(crate) fn drop_area_background(theme: &jolt_ui::Theme) -> Hsla {
    theme.color_or("DragAndDrop.areaBackground", if theme.is_dark() { 0x404A57 } else { 0x3D7DCC })
}

/// `createDropAreaShape`: a corner of `part` is round where it is a corner of `area`.
fn corner_radii(part: Bounds<Pixels>, area: Bounds<Pixels>, radius: Pixels) -> gpui::Corners<Pixels> {
    let near = |a: Pixels, b: Pixels| (a - b).abs() < px(1.);
    let (left, right) = (near(part.left(), area.left()), near(part.right(), area.right()));
    let (top, bottom) = (near(part.top(), area.top()), near(part.bottom(), area.bottom()));
    let corner = |is_corner| if is_corner { radius } else { px(0.) };
    gpui::Corners {
        top_left: corner(top && left),
        top_right: corner(top && right),
        bottom_left: corner(bottom && left),
        bottom_right: corner(bottom && right),
    }
}

/// Follows the pointer in a window that shows tabs. It goes last into the window, so that the end of a drag isn't a click as well.
/// A tab of a window of its own goes back to the group `dock_to`.
pub(super) fn listener(owner: WeakEntity<EditorArea>, dock_to: Option<usize>) -> impl IntoElement {
    let follow = move |_: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
        let area = owner.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase.capture() {
                let is_held = event.pressed_button == Some(MouseButton::Left);
                let _ = area.update(cx, |area, cx| area.tab_drag_moved(event.position, is_held, window, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase.bubble()
                && event.button == MouseButton::Left
                && owner.update(cx, |area, cx| area.tab_drag_released(event.position, dock_to, window, cx)).unwrap_or_default()
            {
                cx.stop_propagation();
            }
        });
    };
    canvas(|_, _, _| {}, follow).absolute().size_0()
}

impl EditorArea {
    /// `DragHelper.processMousePressed`.
    pub(super) fn press_tab(&mut self, index: usize, side: usize, position: Point<Pixels>, window: &Window) {
        let Some(tab) = self.tabs.get(index) else { return };
        let (path, window) = (tab.path.clone(), window.window_handle());
        let pressed = position.map(|at| at.floor());
        self.groups.dragged = Some(TabDrag { path, side, window, pressed, stage: Stage::Pressed, over: Some(side), escape: None });
    }

    fn tab_drag_moved(&mut self, position: Point<Pixels>, is_held: bool, window: &mut Window, cx: &mut Context<Self>) {
        let window_handle = window.window_handle();
        let Some(drag) = self.groups.dragged.as_ref().filter(|drag| drag.window == window_handle) else { return };
        let position = position.map(|at| at.floor());
        let over = drag.over;
        if is_held {
            let over = self.drag_over_tabs(over, position, window, cx);
            if let Some(drag) = &mut self.groups.dragged {
                drag.over = over;
            }
        }
        let Some(drag) = &self.groups.dragged else { return };
        match drag.stage {
            _ if !is_held => {
                // The button was released where nobody told.
                self.cancel_tab_drag(window, cx);
                self.groups.dragged = None;
            }
            // `DragHelper.processDragOut`.
            Stage::Out if !UiSettings::may_drag(window, cx) => {
                self.cancel_tab_drag(window, cx);
            }
            Stage::Out => self.drag_over(position, window, cx),
            Stage::Cancelled => {}
            Stage::Pressed | Stage::Along(_) => {
                let Some(mut drag) = self.groups.dragged.take() else { return };
                self.drag_along(&mut drag, position, window, cx);
                let is_out = matches!(drag.stage, Stage::Out);
                self.groups.dragged = Some(drag);
                if is_out {
                    self.drag_over(position, window, cx);
                }
            }
        }
    }

    /// `MouseDragHelper.mouseDragged` and `DragHelper.processDrag`, while the tab is in its row.
    fn drag_along(&mut self, drag: &mut TabDrag, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let by = position - drag.pressed;
        if matches!(drag.stage, Stage::Pressed) {
            if by.magnitude() < START_DISTANCE {
                return;
            }
            self.groups.closing = false;
            let area = cx.weak_entity();
            drag.escape = Some(cx.intercept_keystrokes(move |event, window, cx| {
                if event.keystroke.key == "escape" && area.update(cx, |area, cx| area.cancel_tab_drag(window, cx)).unwrap_or_default() {
                    cx.stop_propagation();
                }
            }));
            if !UiSettings::may_drag(window, cx) {
                drag.stage = Stage::Cancelled;
                return;
            }
        }
        let index = self.tabs.iter().position(|tab| tab.in_side(drag.side) && tab.path == drag.path);
        let strip = self.strip(drag.side, window, cx);
        let found = index.zip(strip).and_then(|(index, strip)| {
            let label = strip.label_of(index)?;
            Some((index, strip.places[label].clone()?, strip))
        });
        let Some((index, place, strip)) = found else {
            drag.stage = Stage::Cancelled;
            cx.notify();
            return;
        };
        let Place { row, along: place, .. } = place;
        let top = strip.row_y(row);
        let length = place.end - place.start;
        let start = if let Stage::Along(along) = &drag.stage { along.start } else { place.start };
        if strip.is_drag_out(start + length, by, self.column_width(drag.side, &strip.labels)) {
            drag.stage = Stage::Out;
            cx.notify();
            // GPUI's drag starts with the next motion from an element that can be dragged, as this one is from the next frame on.
            let area = cx.weak_entity();
            window.on_next_frame(|window, _| {
                window.on_next_frame(move |window, cx| {
                    let is_out = |area: &Self, _: &App| area.groups.dragged.as_ref().is_some_and(|drag| matches!(drag.stage, Stage::Out));
                    if !area.read_with(cx, is_out).unwrap_or_default() {
                        return;
                    }
                    let (position, modifiers) = (window.mouse_position(), window.modifiers());
                    let event = MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers };
                    window.dispatch_event(gpui::PlatformInput::MouseMove(event), cx);
                });
            });
            return;
        }
        if !UiSettings::may_drag(window, cx) {
            return;
        }
        cx.notify();
        let Stage::Along(along) = &mut drag.stage else {
            // The first event doesn't move it yet.
            let hold = (strip.along(drag.pressed) - place.start, strip.across(drag.pressed) - top);
            drag.stage = Stage::Along(Along { hold, start: place.start, length, place, top });
            return;
        };
        let start = strip.fit(strip.along(position) - along.hold.0, along.length);
        let before = std::mem::replace(&mut along.start, start);
        let labels = self.met_labels(&strip, index, before..before + length, cx);
        let dragged = Dragged {
            tab: index,
            along: start..start + along.length,
            top: strip.fit_across(strip.across(position) - along.hold.1),
            height: strip.row_height(),
            place: along.place.clone(),
            place_top: along.top,
        };
        if let Some(target) = most_overlapping(&labels, &dragged) {
            // `JBTabsImpl.reallocate`.
            self.move_tab(index, target);
            self.keep_pinned_first();
            let strip = self.strip(drag.side, window, cx);
            let index = self.tabs.iter().position(|tab| tab.in_side(drag.side) && tab.path == drag.path);
            let place = strip.zip(index).and_then(|(strip, index)| {
                let Place { row, along, .. } = strip.places[strip.label_of(index)?].clone()?;
                Some((along, strip.row_y(row)))
            });
            (along.place, along.top) = place.unwrap_or((0. ..0., 0.));
        }
    }

    /// The tabs of a row whose labels the tab `dragged` can meet, itself at `place`, those on top first.
    fn met_labels(&self, strip: &Strip, dragged: usize, place: Range<f32>, cx: &App) -> Vec<MetLabel> {
        let options = TabOptions::get(cx);
        let selected = self.selected(self.groups.dragged.as_ref().map_or_else(|| self.side(), |drag| drag.side));
        let mut labels = vec![];
        for (label, bounds) in strip.labels.iter().zip(&strip.places) {
            let (Some(tab), Some(Place { row, along: bounds, .. })) = (label.tab, bounds) else { continue };
            let bounds = if tab == dragged { place.clone() } else { bounds.clone() };
            // In a column no button is in the middle of a label.
            let button = TabButton::of(&self.tabs[tab], &options).filter(|_| !strip.layout.vertical()).and_then(|_| {
                let state = TabState { pinned: self.tabs[tab].pinned, hovered: false, selected: selected == Some(tab) };
                let layout = label.geometry.layout(strip.given(&bounds, &label.geometry), &options, state);
                let start = bounds.start + f32::from(layout.close_x?);
                Some(start..start + f32::from(TabGeometry::ICON_SIZE))
            });
            labels.push(MetLabel { tab, bounds, top: strip.row_y(*row), button });
        }
        labels.sort_by_key(|label| std::cmp::Reverse(self.tabs[label.tab].order));
        labels
    }

    /// Moves a tab to the place of another, which makes room on the side that the tab came from.
    fn move_tab(&mut self, from: usize, to: usize) {
        let active = self.active.map(|active| self.tabs[active].path.clone());
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active.and_then(|path| self.tabs.iter().position(|tab| tab.path == path));
    }

    /// `MouseDragHelper.cancelDragging`: a tab that moved along its row stays where it is.
    fn cancel_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(drag) = &mut self.groups.dragged else { return false };
        match std::mem::replace(&mut drag.stage, Stage::Cancelled) {
            stage @ (Stage::Pressed | Stage::Cancelled) => {
                drag.stage = stage;
                return false;
            }
            Stage::Along(_) => {}
            Stage::Out => {
                cx.stop_active_drag(window);
                (self.groups.image, self.groups.target) = (None, None);
            }
        }
        cx.notify();
        true
    }

    /// `MyDragSession.process`: moves the image, and shows where the tab would go.
    fn drag_over(&mut self, position: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(side) = self.groups.dragged.as_ref().map(|drag| drag.side) else { return };
        let floats = self.groups.floating.contains_key(&side);
        let area = match self.groups.panes.get(&side) {
            Some(pane) if floats => pane.get(),
            _ => self.groups.area.get(),
        };
        if let Some(image) = &self.groups.image {
            let _ = image.update(cx, |image, cx| image.follow(position, area, window, cx));
        }
        if floats {
            return;
        }
        let target = if DragImage::outside(position, area, window, cx) { None } else { self.drop_place(position, window, cx) };
        if self.groups.target != target {
            self.groups.target = target;
            cx.notify();
        }
    }

    /// `DockableEditorTabbedContainer.processDropOver` and `JBTabsImpl.processDropOver`.
    fn drop_place(&self, position: Point<Pixels>, window: &Window, cx: &App) -> Option<DropPlace> {
        let options = TabOptions::get(cx);
        let drag = self.groups.dragged.as_ref()?;
        let side = self.group_at(position, &options);
        let bounds = self.groups.panes.get(&side)?.get();
        let strip = self.strip(side, window, cx)?;
        let index = strip.drop_index(position, self.column_width(side, &strip.labels));
        let has_others = self.tabs.iter().any(|tab| tab.in_side(side) && tab.path != drag.path);
        let zone = match index {
            _ if !has_others => Some(Zone::Center),
            Some(_) => None,
            None => Zone::at(position, bounds),
        };
        // A row of theirs at the bottom doesn't count.
        let in_pinned_row = options.pinned_apart && options.placement == 0 && (0. ..strip.row_height()).contains(&strip.across(position));
        Some(DropPlace { side, index, zone, in_pinned_row })
    }

    /// `DockableEditorTabbedContainer.getTabsAt`: the group at a point, or the one whose row is a little farther on.
    fn group_at(&self, position: Point<Pixels>, options: &TabOptions) -> usize {
        let mut sides = vec![];
        self.groups.layout.leaves(&mut sides);
        let at = |position: Point<Pixels>| {
            let is_there = |side: &&usize| self.groups.panes.get(side).is_some_and(|pane| pane.get().contains(&position));
            sides.iter().find(is_there).copied()
        };
        let farther = match (options.vertical(), options.after()) {
            (true, _) => px(0.),
            (false, false) => px(DROP_TOLERANCE),
            (false, true) => px(-DROP_TOLERANCE),
        };
        at(position + point(px(0.), farther)).or_else(|| at(position)).unwrap_or_else(|| self.side())
    }

    /// Whether the release ended a drag, and isn't a click.
    fn tab_drag_released(&mut self, position: Point<Pixels>, dock_to: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let window_handle = window.window_handle();
        let is_out = self.groups.dragged.as_ref().is_some_and(|drag| drag.window == window_handle && matches!(drag.stage, Stage::Out));
        // `processDragOutFinish`.
        if is_out && !UiSettings::may_drag(window, cx) {
            self.cancel_tab_drag(window, cx);
        }
        let Some(drag) = self.groups.dragged.take_if(|drag| drag.window == window_handle) else { return false };
        if !drag.has_started() {
            return false;
        }
        self.point_at_tabs(position, window, cx);
        cx.notify();
        let target = self.groups.target.take();
        let index = self.tabs.iter().position(|tab| tab.in_side(drag.side) && tab.path == drag.path);
        // Its place among the shown ones, before they are no longer sorted.
        let start = self.members(drag.side, cx).iter().position(|&member| Some(member) == index).unwrap_or_default();
        // `MyDragSession.process`: not for a window of its own, nor over the middle of an editor. Nor for a tab that stays
        // (`dragOutFinished`).
        let is_kept = |target: DropPlace| target.zone == Some(Zone::Center) || target.keeps(start, drag.side, &TabOptions::get(cx));
        let keeps_order = matches!(drag.stage, Stage::Out) && target.is_none_or(is_kept);
        if !matches!(drag.stage, Stage::Cancelled) && !keeps_order {
            self.stop_sorting(window, cx);
        }
        if matches!(drag.stage, Stage::Out) {
            if let Some(target) = target {
                // `resetDropOver`.
                self.settle_labels(target.side, window, cx);
            }
            self.groups.image = None;
            cx.stop_active_drag(window);
            if let Some(index) = index {
                if let Some(source) = dock_to {
                    if self.over_main_editor(position, window, cx) {
                        self.dock(drag.side, source, cx);
                    }
                } else if let Some(target) = target {
                    self.drop_tab((index, start), drag.side, target, window, cx);
                } else {
                    self.choose_side(index, drag.side);
                    self.detach(index, Some(position), window, cx);
                }
            }
        }
        self.persist(cx);
        true
    }

    /// `DragHelper.disableSortingIfNeed`: tabs that were dragged stay where they are from now on, unless the user wants them sorted
    /// always.
    fn stop_sorting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = TabOptions::get(cx);
        if !options.sorted || options.keep_sorted {
            return;
        }
        jolt_settings::set_tab_options(TabOptions { sorted: false, ..options }, cx);
        let text = |key: &str| ActionTexts::message("messages.IdeBundle", key, &[], cx).unwrap_or_default();
        let title = text("alphabetical.mode.is.on.notification");
        let mut notification = Notification::new("System Messages", title, "", NotificationType::Information);
        let sort = |always: bool| {
            move |_: &mut Window, cx: &mut App| {
                let options = TabOptions::get(cx);
                jolt_settings::set_tab_options(TabOptions { sorted: true, keep_sorted: options.keep_sorted || always, ..options }, cx);
            }
        };
        notification.actions.push(NotificationAction::expiring(text("editor.tabs.enable.sorting"), sort(false)));
        notification.actions.push(NotificationAction::expiring(text("editor.tabs.always.keep.sorting"), sort(true)));
        crate::workbench::notify(window, notification, cx);
    }

    /// `EditorTabbedContainerDragOutDelegate.dragOutFinished` and `DockableEditorTabbedContainer.add`: the tab at `index`, whose label
    /// was at the place `start` of the group `from`, leaves that, and opens in its new place.
    fn drop_tab(&mut self, (index, start): (usize, usize), from: usize, target: DropPlace, window: &mut Window, cx: &mut Context<Self>) {
        if target.keeps(start, from, &TabOptions::get(cx)) {
            return;
        }
        let stays = target.side == from;
        let was_selected = self.selected(from) == Some(index);
        let pinned = self.tabs[index].pinned;
        let place = target.place_without(start, from);
        let others = self.members(target.side, cx).into_iter().filter(|&member| !stays || member != index);
        let others: Vec<_> = others.map(|member| self.tabs[member].pinned).collect();
        let after_pinned = place.and_then(|place| others.get(place.checked_sub(1)?)) == Some(&true);
        let joins_pinned = target.in_pinned_row && after_pinned;
        // `isDroppedToOriginalPlace`.
        let keeps_pin = pinned && stays && place == Some(start);
        let (dest, pin) = match target.zone.filter(|zone| *zone != Zone::Center) {
            // `splitOnDrop`.
            Some(zone) => {
                let (down, before) = (matches!(zone, Zone::Top | Zone::Bottom), matches!(zone, Zone::Left | Zone::Top));
                (self.groups.add(target.side, down, before), pinned)
            }
            None => (target.side, joins_pinned || keeps_pin || is_pinned_at(place, &others, pinned)),
        };
        // On a side of its own group it leaves that for a new one.
        let stays = dest == from;
        if !stays {
            self.select_neighbor(index, from, cx);
        }
        let path_of = |area: &Self, index: usize| area.tabs[index].path.clone();
        let active = self.active.map(|active| path_of(self, active));
        let selected = self.selected(dest).map(|index| path_of(self, index));
        let selected_before = selected.clone();
        let place_of = |area: &Self, path: Option<PathBuf>| area.tabs.iter().position(|tab| Some(&tab.path) == path.as_ref());
        self.choose_side(index, from);
        let index = if !stays && self.tabs[index].in_side(dest) {
            // It is open there already.
            self.remove_view(index, from);
            self.choose_side(index, dest);
            index
        } else {
            let mut tab = self.tabs.remove(index);
            self.active = place_of(self, active.clone());
            self.settle_labels(from, window, cx);
            (tab.side, tab.pinned, tab.preview, tab.order) = (dest, pin, false, added_order());
            let members: Vec<_> = self.unsorted_members(dest).collect();
            let after = |index: usize| index + 1;
            let index = match place {
                Some(place) if place < members.len() => members[place],
                Some(_) => members.last().copied().map_or(self.tabs.len(), after),
                None => place_of(self, selected).map_or(self.tabs.len(), after),
            };
            self.tabs.insert(index, tab);
            index
        };
        self.active = place_of(self, active);
        self.normalize_groups();
        if stays && !was_selected {
            // The selected one is selected again.
            self.groups.activity.entry(dest).or_default().selected();
            cx.notify();
            return;
        }
        self.activate(index, window, cx);
        if !stays {
            self.trim_group(dest, selected_before.as_deref(), cx);
        }
    }

    /// For the debug port: where the dragged tab would go.
    pub(crate) fn drop_target(&self) -> Option<String> {
        self.groups.target.map(|target| format!("{target:?}"))
    }

    /// What `MyDropAreaPainter` paints over the group `side`.
    pub(super) fn drop_area(&self, side: usize, cx: &App) -> Option<AnyElement> {
        let target = self.groups.target.filter(|target| target.side == side)?;
        let is_own = self.groups.dragged.as_ref().is_some_and(|drag| drag.side == side);
        let zone = target.zone.filter(|&zone| !is_own || zone != Zone::Center)?;
        let theme = cx.theme();
        let radius = if theme.is_islands() { px(theme.int("Island.arc", 16) as f32 / 2.) } else { px(0.) };
        let (area, color) = (self.groups.area.get(), drop_area_background(theme));
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
            let part = zone.part(bounds);
            window.paint_quad(gpui::fill(part, color).corner_radii(corner_radii(part, area, radius)));
        };
        Some(gpui::deferred(canvas(|_, _, _| {}, paint).absolute().top_0().left_0().size_full()).into_any_element())
    }
}

/// A label that a dragged one can meet: where it is on the axis of its row, and the top of that row.
struct MetLabel {
    tab: usize,
    bounds: Range<f32>,
    top: f32,
    button: Option<Range<f32>>,
}

/// The label of a dragged tab.
struct Dragged {
    tab: usize,
    /// Where it gets to (`dragRec`).
    along: Range<f32>,
    top: f32,
    height: f32,
    /// The place that it has among the others (`dragOriginalRec`).
    place: Range<f32>,
    place_top: f32,
}

/// `DragHelper.findMostOverlapping`: the tab to change places with, looked for at both ends of the dragged one, else above and
/// below it.
fn most_overlapping(labels: &[MetLabel], dragged: &Dragged) -> Option<usize> {
    let &Dragged { along: Range { start, end }, top, height, ref place, .. } = dragged;
    // `findLabel`: what is on top there, but neither the dragged label, where it was until now, nor a button.
    let label_at = |(at, across): (f32, f32)| {
        let is_there = |label: &&MetLabel| label.bounds.contains(&at) && (label.top..label.top + height).contains(&across);
        let label = labels.iter().find(is_there)?;
        (label.tab != dragged.tab && !label.button.as_ref().is_some_and(|button| button.contains(&at))).then_some(label)
    };
    let overlap = |label: &MetLabel| {
        let along = end.min(label.bounds.end) - start.max(label.bounds.start);
        along.max(0.) * ((top + height).min(label.top + height) - top.max(label.top)).max(0.)
    };
    let most = |points: [(f32, f32); 2], length: &dyn Fn(&MetLabel) -> f32, free: f32| {
        // Not one that is much longer than the way it went.
        let labels = points.into_iter().filter_map(label_at).filter(|label| length(label) <= free + free * 0.3);
        labels.reduce(|most, other| if overlap(other) > overlap(most) { other } else { most }).map(|label| label.tab)
    };
    let free = if start < place.start { place.end - end } else { start - place.start };
    let middle = top + (height / 2.).floor();
    let beside = most([(start, middle), (end, middle)], &|label| label.bounds.end - label.bounds.start, free);
    let center = start + ((end - start) / 2.).floor();
    beside.or_else(|| most([(center, top), (center, top + height)], &|_| height, (top - dragged.place_top).abs()))
}

/// Whether a tab dropped before the one at `place` is pinned there (`DockableEditorTabbedContainer.add`): among the pinned ones it
/// is, whatever it was.
fn is_pinned_at(place: Option<usize>, others: &[bool], pinned: bool) -> bool {
    let Some(place) = place else { return pinned };
    let next = others.get(place).copied();
    if pinned { place == 0 || next == Some(true) || others.get(place - 1) == Some(&true) } else { next == Some(true) }
}

/// Counts the labels added and selected, for `EditorTab::order`.
fn next_order() -> i64 {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// `EditorTab::order` of a new label: below all others (`Container.add`).
pub(super) fn added_order() -> i64 {
    -next_order()
}

/// `EditorTab::order` of a label that is selected: above all others (`JBTabsImpl.doSetSelected`).
pub(super) fn raised_order() -> i64 {
    next_order()
}

/// `EditorWindow.computeIndexToSelect`: of the tabs of a group, the one to select when the selected one at `place` goes.
pub(super) fn neighbor(members: &[usize], place: usize) -> Option<usize> {
    members.get(place.checked_sub(1).unwrap_or(1)).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tabs 100 long with their buttons at 78, overlapping by 1; the later ones on top. The tab 1 was at `before` until now.
    fn labels(before: f32) -> Vec<MetLabel> {
        let bounds = |tab: usize| if tab == 1 { before..before + 100. } else { tab as f32 * 99. ..tab as f32 * 99. + 100. };
        let button = |tab: usize| bounds(tab).start + 78. ..bounds(tab).start + 94.;
        let label = |tab| MetLabel { tab, bounds: bounds(tab), top: 0., button: Some(button(tab)) };
        (0..4).rev().map(label).collect()
    }

    /// The tab 1 dragged to `start`, and down to `top`.
    fn dragged(start: f32, top: f32) -> Dragged {
        Dragged { tab: 1, along: start..start + 100., top, height: 41., place: 99. ..199., place_top: 0. }
    }

    #[test]
    fn a_tab_takes_the_place_of_one_that_it_covers_most_of() {
        let at = |start: f32| most_overlapping(&labels(start - 1.), &dragged(start, 0.));
        assert_eq!(at(130.), None);
        // 77 to the right are enough for 100.
        assert_eq!(at(99. + 76.), None);
        // Its end is over the other's button then.
        assert_eq!(at(99. + 77.), None);
        assert_eq!(at(99. + 95.), Some(2));
        let back = |start: f32| most_overlapping(&labels(start + 1.), &dragged(start, 0.));
        assert_eq!(back(99. - 76.), None);
        assert_eq!(back(99. - 77.), Some(0));
    }

    #[test]
    fn a_tab_takes_the_place_of_one_in_the_next_row() {
        let mut labels = labels(99.);
        labels.push(MetLabel { tab: 4, bounds: 0. ..200., top: 41., button: None });
        // 32 down are enough for 41.
        assert_eq!(most_overlapping(&labels, &dragged(99., 31.)), None);
        assert_eq!(most_overlapping(&labels, &dragged(99., 32.)), Some(4));
    }

    #[test]
    fn a_label_shows_where_the_tab_would_go_but_not_beside_its_own() {
        let place = |index| DropPlace { side: 0, index, zone: None, in_pinned_row: false };
        assert_eq!(place(Some(1)).label(4, None), Some(1));
        assert_eq!(place(Some(4)).label(4, None), Some(4));
        // Out of the row it has a place at its end, where nothing shows.
        assert_eq!(place(None).label(4, None), Some(4));
        assert_eq!(place(None).label(4, Some(1)), None);
        assert_eq!([0, 1, 2, 3, 4].map(|index| place(Some(index)).label(4, Some(1))), [Some(0), None, None, Some(3), Some(4)]);
        assert_eq!(place(Some(4)).label(4, Some(3)), None);
    }

    #[test]
    fn a_dropped_tab_is_pinned_among_pinned_ones() {
        let others = [true, true, false, false];
        assert_eq!([0, 1, 2, 3, 4].map(|place| is_pinned_at(Some(place), &others, true)), [true, true, true, false, false]);
        assert_eq!([0, 1, 2, 3, 4].map(|place| is_pinned_at(Some(place), &others, false)), [true, true, false, false, false]);
        assert!(is_pinned_at(None, &others, true));
    }

    #[test]
    fn a_side_takes_half_of_the_editor_and_its_round_corners() {
        let bounds = Bounds::new(point(px(40.), px(42.)), gpui::size(px(1121.), px(727.)));
        assert_eq!(Zone::at(point(px(100.), px(400.)), bounds), Some(Zone::Left));
        assert_eq!(Zone::at(point(px(400.), px(60.)), bounds), Some(Zone::Top));
        assert_eq!(Zone::at(point(px(400.), px(400.)), bounds), Some(Zone::Center));
        assert_eq!(Zone::at(point(px(400.), px(760.)), bounds), Some(Zone::Bottom));
        assert_eq!(Zone::at(point(px(1150.), px(400.)), bounds), Some(Zone::Right));
        assert_eq!(Zone::at(point(px(400.), px(41.)), bounds), None);
        let right = Zone::Right.part(bounds);
        assert_eq!((right.origin.x, right.size.width), (px(600.), px(561.)));
        let radii = corner_radii(right, bounds, px(8.));
        assert_eq!((radii.top_left, radii.top_right, radii.bottom_right), (px(0.), px(8.), px(8.)));
    }

    /// Three tabs of files that don't exist, the last one selected.
    fn area(cx: &mut gpui::TestAppContext) -> gpui::WindowHandle<EditorArea> {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let area = cx.add_window(|_, cx| EditorArea::new("/nowhere".into(), cx));
        let open = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
            for name in ["a", "b", "c"] {
                let last = area.tabs.len().checked_sub(1);
                EditorTab::open(&mut area.tabs, 0, last, name.into(), false, |_| TabContent::Notice("fixture".into()));
            }
            area.activate(2, window, cx);
        };
        area.update(cx, open).expect("the window");
        area
    }

    #[gpui::test]
    fn a_tab_dropped_on_a_side_of_its_own_group_is_selected_in_the_new_one(cx: &mut gpui::TestAppContext) {
        let drop = |index, cx: &mut gpui::TestAppContext| {
            let dropped = area(cx).update(cx, |area, window, cx| {
                let side = area.side();
                let target = DropPlace { side, index: None, zone: Some(Zone::Right), in_pinned_row: false };
                area.drop_tab((index, index), side, target, window, cx);
                let name = |index: usize| area.tabs[index].name.to_string();
                let new = area.side();
                assert_ne!(new, side);
                (area.active.map(name), area.selected(side).map(name), area.members(side, cx).into_iter().map(name).collect::<Vec<_>>())
            });
            dropped.expect("the window")
        };
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(drop(0, cx), (Some("a".into()), Some("c".into()), names(&["b", "c"])));
        // The selected one: its neighbor takes over.
        assert_eq!(drop(2, cx), (Some("c".into()), Some("b".into()), names(&["a", "b"])));
    }

    /// What is in the group of the selected tab, in the order it shows in, and the selected tab.
    fn tabs(area: &EditorArea, cx: &App) -> (String, String) {
        let name = |index: usize| area.tabs[index].name.to_string();
        let names: Vec<_> = area.members(area.side(), cx).into_iter().map(name).collect();
        (names.join(" "), area.active.map(name).unwrap_or_default())
    }

    fn open(area: &mut EditorArea, names: &[&str], window: &mut Window, cx: &mut Context<EditorArea>) {
        for name in names {
            area.open_at_path(name.into(), OpenMode::Select, window, cx);
        }
    }

    #[gpui::test]
    fn the_options_say_which_tab_is_selected_next(cx: &mut gpui::TestAppContext) {
        let mut close = |on_close| {
            let closed = area(cx).update(cx, |area, window, cx| {
                cx.set_global(TabOptions { on_close, ..TabOptions::default() });
                area.activate(0, window, cx);
                area.activate(1, window, cx);
                area.close(1, cx);
                tabs(area, cx).1
            });
            closed.expect("the window")
        };
        assert_eq!(close(NextTab::Left), "a");
        assert_eq!(close(NextTab::Right), "c");
        assert_eq!(close(NextTab::Recent), "a");
        let closed = area(cx).update(cx, |area, window, cx| {
            cx.set_global(TabOptions { on_close: NextTab::Right, ..TabOptions::default() });
            area.activate(0, window, cx);
            area.activate(2, window, cx);
            // None to the right.
            area.close(2, cx);
            let left = tabs(area, cx).1;
            cx.set_global(TabOptions { on_close: NextTab::Recent, ..TabOptions::default() });
            area.close(1, cx);
            (left, tabs(area, cx).1)
        });
        assert_eq!(closed.expect("the window"), ("b".to_owned(), "a".to_owned()));
    }

    #[gpui::test]
    fn tabs_are_sorted_with_the_pinned_ones_first(cx: &mut gpui::TestAppContext) {
        let shown = area(cx).update(cx, |area, window, cx| {
            open(area, &["b10", "b9", "B1"], window, cx);
            let opened = tabs(area, cx);
            area.tabs[5].pinned = true;
            area.tabs[1].pinned = true;
            cx.set_global(TabOptions { sorted: true, ..TabOptions::default() });
            let sorted = tabs(area, cx);
            cx.set_global(TabOptions::default());
            (opened, sorted, tabs(area, cx))
        });
        let (opened, sorted, back) = shown.expect("the window");
        let pair = |names: &str| (names.to_owned(), "B1".to_owned());
        assert_eq!(opened, pair("a b c b10 b9 B1"));
        assert_eq!(sorted, pair("b B1 a b9 b10 c"));
        assert_eq!(back, opened);
    }

    #[gpui::test]
    fn new_tabs_open_beside_the_selected_one_or_at_the_end(cx: &mut gpui::TestAppContext) {
        let shown = area(cx).update(cx, |area, window, cx| {
            area.activate(0, window, cx);
            open(area, &["d"], window, cx);
            let beside = tabs(area, cx).0;
            cx.set_global(TabOptions { open_at_end: true, ..TabOptions::default() });
            area.activate(0, window, cx);
            open(area, &["e"], window, cx);
            (beside, tabs(area, cx).0)
        });
        assert_eq!(shown.expect("the window"), ("a d b c".to_owned(), "a d b c e".to_owned()));
    }

    #[gpui::test]
    fn beyond_the_limit_the_least_used_tabs_close(cx: &mut gpui::TestAppContext) {
        let shown = area(cx).update(cx, |area, window, cx| {
            cx.set_global(TabOptions { limit: 3, ..TabOptions::default() });
            // Only c was visited: those that never were close first.
            open(area, &["d"], window, cx);
            let first = tabs(area, cx).0;
            open(area, &["e", "f"], window, cx);
            (first, tabs(area, cx).0)
        });
        assert_eq!(shown.expect("the window"), ("b c d".to_owned(), "d e f".to_owned()));
        // Not in the history; unchanged ones and others; the last used of them.
        let mut ranks =
            [closing_rank(Some(1), false), closing_rank(Some(2), true), closing_rank(Some(4), false), closing_rank(None, false)];
        ranks.sort();
        assert_eq!(
            ranks,
            [closing_rank(None, false), closing_rank(Some(2), true), closing_rank(Some(4), false), closing_rank(Some(1), false)]
        );
    }

    #[test]
    fn the_tab_before_the_closed_one_is_selected() {
        assert_eq!(neighbor(&[2, 5, 7], 1), Some(2));
        assert_eq!(neighbor(&[2, 5, 7], 0), Some(5));
        assert_eq!(neighbor(&[2], 0), None);
    }
}
