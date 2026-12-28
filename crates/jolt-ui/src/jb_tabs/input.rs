// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/MouseDragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/DragHelper.java
// - platform/platform-api/src/com/intellij/ui/tabs/impl/JBTabsImpl.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/TabLabel.kt
// - platform/platform-api/src/com/intellij/ui/tabs/impl/singleRow/SingleRowLayoutStrategy.java

//! Presses on the tabs, dragging them, their menu and the list of those that don't fit.

use std::ops::Range;

use gpui::{Context, Modifiers, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window, point, px};

use super::drag::{Dragged, MetLabel, OUT_RATIO, START_DISTANCE, most_overlapping};
use super::layout::TabsLayout;
use super::{DragOutStage, JbTabs, JbTabsEvent, TabsPosition};
use crate::PerformAction;
use crate::UiSettings;
use crate::list_popup::{ListEntry, ListPopup, ListStyle, PopupWindow};
use crate::popup_menu::{ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuItem};

/// The entries that every tab's menu ends with (`navigationActions`).
const NAVIGATION: [(&str, &str); 2] = [("NextTab", "Select Next Tab"), ("PreviousTab", "Select Previous Tab")];

/// A press on a tab, which selects it unless it becomes a drag (`DragHelper`).
pub(super) struct Drag {
    pub id: SharedString,
    /// Where it was pressed, in the window.
    pressed: Point<Pixels>,
    pub stage: Stage,
    /// `MouseDragHelper.dispatchKeyEvent`.
    escape: Option<gpui::Subscription>,
}

pub(super) enum Stage {
    Pressed,
    Along(Along),
    Out,
    /// Nothing until the button is released.
    Cancelled,
}

/// A tab moving along its row or column.
pub(super) struct Along {
    /// How far from the label's corner it was pressed (`myHoldDelta`), along the row and across it.
    hold: (f32, f32),
    /// Where the label is (`dragRec`), and how long it was when it was pressed.
    pub start: f32,
    length: f32,
    /// Its place among the others (`dragOriginalRec`), and the top of the row with it.
    place: Range<f32>,
    top: f32,
}

impl JbTabs {
    /// The keymap's actions on them.
    pub(super) fn perform_action(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let place = NAVIGATION.iter().position(|(id, _)| action.id == *id);
        if !place.is_some_and(|place| self.select_next(place == 0, window, cx)) {
            cx.propagate();
        }
    }

    /// The arrow keys on a tab's label that has the focus, which goes along to the next one.
    pub(super) fn label_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let forward = match event.keystroke.key.as_str() {
            _ if event.keystroke.modifiers.modified() => return,
            "left" => false,
            "right" => true,
            _ => return,
        };
        cx.stop_propagation();
        if let Some(next) = self.next_from(forward) {
            self.select(&next, false, window, cx);
        }
    }

    /// `TabLabel.mousePressed` with the left button.
    pub(super) fn press(&mut self, id: &SharedString, event: &gpui::MouseDownEvent, cx: &mut Context<Self>) {
        let Modifiers { control, alt, platform, shift, .. } = event.modifiers;
        self.closing = shift.then(|| id.clone());
        if shift {
            // The release tells the owner.
        } else if event.click_count == 1 && !control && !alt && !platform && self.tab(id).is_some_and(|tab| tab.enabled) {
            self.drag = Some(Drag { id: id.clone(), pressed: event.position, stage: Stage::Pressed, escape: None });
        }
        cx.notify();
    }

    /// `UIUtil.isCloseClick` as the button is released: over the tab that was pressed.
    pub(super) fn release_closing(&mut self, over: Option<&SharedString>, cx: &mut Context<Self>) {
        if let Some(id) = self.closing.take().filter(|id| Some(id) == over) {
            cx.emit(JbTabsEvent::CloseClicked(id));
        }
    }

    /// The pointer moved with or without a tab.
    pub(super) fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else { return };
        if !event.dragging() {
            // The button was released where nobody told.
            self.end_drag(drag, DragOutStage::Cancelled, cx);
            return;
        }
        let at = event.position.map(|at| at.floor());
        match drag.stage {
            Stage::Out if !UiSettings::may_drag(window, cx) => {
                cx.emit(JbTabsEvent::DraggedOut { id: drag.id.clone(), at, stage: DragOutStage::Cancelled });
                drag.stage = Stage::Cancelled;
            }
            Stage::Out => cx.emit(JbTabsEvent::DraggedOut { id: drag.id.clone(), at, stage: DragOutStage::Moved }),
            Stage::Cancelled => {}
            Stage::Pressed | Stage::Along(_) => self.drag_along(&mut drag, at, window, cx),
        }
        self.drag = Some(drag);
    }

    /// `MouseDragHelper.mouseDragged` and `DragHelper.processDrag`.
    fn drag_along(&mut self, drag: &mut Drag, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let by = at - drag.pressed;
        let can_leave = self.tab(&drag.id).is_some_and(|tab| tab.detachable);
        if matches!(drag.stage, Stage::Pressed) {
            if by.magnitude() < START_DISTANCE || !self.options.draggable && !can_leave {
                return;
            }
            let tabs = cx.weak_entity();
            drag.escape = Some(cx.intercept_keystrokes(move |event, _, cx| {
                let cancel = |tabs: &mut Self, cx: &mut Context<Self>| {
                    let Some(drag) = tabs.drag.take().filter(|drag| !matches!(drag.stage, Stage::Cancelled)) else { return false };
                    let (id, pressed) = (drag.id.clone(), drag.pressed);
                    tabs.end_drag(drag, DragOutStage::Cancelled, cx);
                    tabs.drag = Some(Drag { id, pressed, stage: Stage::Cancelled, escape: None });
                    true
                };
                if event.keystroke.key == "escape" && tabs.update(cx, cancel).unwrap_or_default() {
                    cx.stop_propagation();
                }
            }));
        }
        if !UiSettings::may_drag(window, cx) {
            if matches!(drag.stage, Stage::Pressed) {
                drag.stage = Stage::Cancelled;
            }
            return;
        }
        let Some((label, place, top)) = self.place_of(&drag.id) else {
            drag.stage = Stage::Cancelled;
            return;
        };
        let length = place.end - place.start;
        let start = if let Stage::Along(along) = &drag.stage { along.start } else { place.start };
        if can_leave && self.is_drag_out(start + length, by) {
            cx.emit(JbTabsEvent::DraggedOut { id: drag.id.clone(), at, stage: DragOutStage::Started });
            drag.stage = Stage::Out;
            cx.notify();
            return;
        }
        if !self.options.draggable {
            return;
        }
        cx.notify();
        let Some((bounds, side, heights)) = self.laid_out.as_ref().map(|laid_out| (laid_out.bounds, laid_out.is_side(), laid_out.rows()))
        else {
            return;
        };
        let axes = |at: Point<Pixels>| {
            let at = (at - bounds.origin).map(f32::from);
            if side { (at.y, at.x) } else { (at.x, at.y) }
        };
        let Stage::Along(along) = &mut drag.stage else {
            // The first event doesn't move it yet.
            let (pressed, across) = axes(drag.pressed);
            drag.stage = Stage::Along(Along { hold: (pressed - place.start, across - top), start: place.start, length, place, top });
            return;
        };
        let (header, (rows_top, rows_height, row_height)) = heights;
        let (pointer, across) = axes(at);
        // `ScreenUtil.moveToFit`: into the tabs' part.
        let start = (pointer - along.hold.0).min(header.end - along.length).max(header.start);
        let before = std::mem::replace(&mut along.start, start);
        let dragged = Dragged {
            tab: label,
            along: start..start + along.length,
            top: (across - along.hold.1).min(rows_top + rows_height - row_height).max(rows_top),
            height: row_height,
            place: along.place.clone(),
            place_top: along.top,
        };
        let labels = self.met_labels(label, before..before + length);
        let Some(target) = most_overlapping(&labels, &dragged) else { return };
        let ids = self.laid_out.as_ref().map(|laid_out| [label, target].map(|label| laid_out.ids[label].clone()));
        let Some(places) = ids.and_then(|[from, to]| Some((self.index_of(&from)?, self.index_of(&to)?))) else { return };
        // `JBTabsImpl.reallocate`: to the place that the other one has.
        let tab = self.tabs.remove(places.0);
        self.tabs.insert(places.1, tab);
        self.keep_pinned_first();
        let (window_size, id) = (bounds.size, drag.id.clone());
        self.lay_out(gpui::Bounds::new(bounds.origin, window_size), window, cx);
        if let (Stage::Along(along), Some((_, place, top))) = (&mut drag.stage, self.place_of(&id)) {
            (along.place, along.top) = (place, top);
        }
    }

    /// The labels under the dragged one, those on top first, with the buttons that keep them from being met.
    fn met_labels(&self, dragged: usize, shown_at: Range<f32>) -> Vec<MetLabel> {
        let Some(laid_out) = &self.laid_out else { return vec![] };
        let side = laid_out.is_side();
        let mut labels = vec![];
        for id in &self.stack {
            let Some(label) = laid_out.ids.iter().position(|other| other == id) else { continue };
            let Some(rect) = laid_out.places.labels[label] else { continue };
            let (along, top) = if side {
                (rect.origin.y..rect.origin.y + rect.size.height, rect.origin.x)
            } else {
                (rect.origin.x..rect.origin.x + rect.size.width, rect.origin.y)
            };
            let bounds = if label == dragged { shown_at.clone() } else { along };
            let buttons = laid_out.buttons[label].clone().filter(|_| !side);
            let button = buttons.map(|buttons| bounds.start + buttons.start..bounds.start + buttons.end);
            labels.push(MetLabel { tab: label, bounds, top, button });
        }
        labels
    }

    /// Where a tab's label is along its row or column, and the top of that.
    fn place_of(&self, id: &SharedString) -> Option<(usize, Range<f32>, f32)> {
        let laid_out = self.laid_out.as_ref()?;
        let label = laid_out.ids.iter().position(|other| other == id)?;
        let rect = laid_out.places.labels[label]?;
        let (origin, end) = (rect.origin, rect.origin + point(rect.size.width, rect.size.height));
        Some(if laid_out.is_side() { (label, origin.y..end.y, origin.x) } else { (label, origin.x..end.x, origin.y) })
    }

    /// `SingleRowLayoutStrategy.isDragOut` and `MultiRowLayout.isDragOut`: whether a label that ends at `end` leaves the tabs, dragged
    /// by `by`.
    fn is_drag_out(&self, end: f32, by: Point<Pixels>) -> bool {
        let Some(laid_out) = &self.laid_out else { return false };
        let (_, (_, height, row_height)) = laid_out.rows();
        let by = by.map(f32::from);
        if matches!(laid_out.layout, TabsLayout::Rows(_)) {
            return by.y.abs() > height * OUT_RATIO;
        }
        let aside = if laid_out.is_side() { by.x } else { by.y };
        // `Vertical.isDragOut` looks at the motion across the column here as well.
        end + by.x < 0. || end > laid_out.layout.room() || aside.abs() > row_height * OUT_RATIO
    }

    /// The button was released.
    pub(super) fn mouse_released(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        if matches!(drag.stage, Stage::Pressed) {
            // `TabLabel.mouseReleased`: over the tab that was pressed.
            if self.label_bounds(&drag.id).is_some_and(|bounds| bounds.contains(&event.position)) {
                self.select(&drag.id, true, window, cx);
            }
            cx.notify();
            return;
        }
        self.end_drag(drag, DragOutStage::Finished, cx);
    }

    /// `DragHelper.endDrag`.
    fn end_drag(&mut self, drag: Drag, stage: DragOutStage, cx: &mut Context<Self>) {
        match drag.stage {
            Stage::Along(_) => cx.emit(JbTabsEvent::Moved(drag.id)),
            Stage::Out => cx.emit(JbTabsEvent::DraggedOut { id: drag.id, at: drag.pressed, stage }),
            Stage::Pressed | Stage::Cancelled => {}
        }
        cx.notify();
    }

    /// `TabLabel.handlePopup`.
    pub(super) fn show_menu(&mut self, id: &SharedString, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.menu.clone();
        let mut entries = menu.as_ref().map_or(vec![], |(entries, _)| entries(id, window, cx));
        if self.options.navigation_menu {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            let is_enabled = self.has_navigatable(cx);
            entries.extend(NAVIGATION.map(|(id, text)| {
                let mut item = MenuItem::new(id, ActionTexts::text(id, None, cx).unwrap_or(text.into()));
                item.shortcut = ActionShortcuts::text(id, cx);
                item.set_enabled(is_enabled);
                MenuEntry::Item(item)
            }));
        }
        if entries.is_empty() {
            return;
        }
        self.menu_tab = Some(id.clone());
        let tab = id.clone();
        let choose = move |tabs: &mut Self, entry: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(place) = NAVIGATION.iter().position(|(id, _)| entry == *id) {
                tabs.select_next(place == 0, window, cx);
            } else if let Some((_, on_choose)) = tabs.menu.clone() {
                on_choose(&tab, &entry, window, cx);
            }
        };
        ContextMenu::show(self, |tabs| &mut tabs.context_menu, entries, at, choose, window, cx);
        cx.notify();
    }

    /// `JBTabsImpl.showListPopup`: the tabs out of view, those after the ones in view under a line; `at` selects a row.
    pub fn show_hidden_tabs(&mut self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(laid_out) = &self.laid_out else { return };
        let Some(more) = laid_out.places.more else { return };
        let hidden = laid_out.hidden();
        if hidden.is_empty() {
            return;
        }
        let ids = &laid_out.ids;
        let after = hidden.iter().position(|&label| {
            let start = |rect: gpui::Bounds<f32>| if laid_out.is_side() { rect.origin.y } else { rect.origin.x };
            laid_out.places.labels[label].is_none_or(|rect| start(rect) >= 0.)
        });
        // `getMoreRect`: the popup's corner is the bottom left one of the button's room, which in a row is as high as that.
        let header = laid_out.places.header;
        let corner = match self.options.position {
            TabsPosition::Top | TabsPosition::Bottom => {
                point(more.origin.x - super::arrange::MORE_SHIFT, header.origin.y + header.size.height)
            }
            TabsPosition::Left | TabsPosition::Right => point(more.origin.x, more.origin.y + more.size.height),
        };
        let origin = laid_out.bounds.origin + corner.map(px);
        let mut entries = vec![];
        for (position, &label) in hidden.iter().enumerate() {
            if position > 0 && after == Some(position) {
                entries.push(ListEntry::Separator);
            }
            entries.extend(self.tab(&ids[label]).map(|tab| self.hidden_row(tab, position, window, cx)));
        }
        // `HIDDEN_INFOS_SELECT_INDEX_KEY`.
        let initial_index = at.map(|at| at.min(hidden.len() - 1));
        let popup =
            gpui::AppContext::new(cx, |cx| ListPopup::new(None, entries, cx).with_style(ListStyle { initial_index, ..Default::default() }));
        let (tabs, main) = (cx.weak_entity(), window.window_handle());
        let chosen = move |id: Option<SharedString>, cx: &mut gpui::App| {
            let Some(id) = id else { return };
            let _ = main.update(cx, |_, window, cx| tabs.update(cx, |tabs, cx| tabs.select(&id, true, window, cx)));
        };
        self.list = Some(PopupWindow::open_popup(popup, window.bounds().origin + origin, window, chosen, cx));
    }

    /// `performTabActionInHiddenTabsList`: a press of a row's button closes the tab, or unpins it, and lists the others again.
    pub(super) fn press_hidden_button(
        &mut self,
        id: &SharedString,
        position: usize,
        event: &gpui::ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(list) = self.list.take() {
            list.close(cx);
        }
        let Some(tab) = self.tab(id) else { return };
        match tab.actions.last().map(|action| action.on_press.clone()).filter(|_| tab.pinned) {
            Some(press) => cx.defer_in(window, {
                let event = event.clone();
                move |_, window, cx| press(&event, window, cx)
            }),
            None => self.remove(id, window, cx),
        }
        cx.on_next_frame(window, move |_, window, cx| {
            // Once the tabs are laid out without it.
            cx.on_next_frame(window, move |tabs, window, cx| tabs.show_hidden_tabs(Some(position), window, cx));
            cx.notify();
        });
    }
}
