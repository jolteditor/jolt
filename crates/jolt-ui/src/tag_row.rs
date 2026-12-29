// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/execution-impl/src/com/intellij/execution/ui/BeforeRunComponent.java.

//! Tags in an order, such as the steps before a launch (`BeforeRunComponent`): numbered, dragged to another place, and followed by a
//! button that adds one. They go on in the next row when one is full.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Bounds, Context, DragMoveEvent, EntityId, EventEmitter, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px,
};

use crate::drop_target::{self, NoImage};
use crate::help_tooltip::HelpTooltip;
use crate::icon;
use crate::inplace_button::{self, InplaceButton};
use crate::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use crate::tag_button::TagButton;

const ADD: &str = "expui/general/add.svg";
/// Where the dragged tag would go.
const DROP_PLACE: &str = "general/dropPlace.svg";
const DROP_PLACE_SIZE: (f32, f32) = (2., 20.);
/// At both sides of it.
const DROP_PLACE_GAP: f32 = 2.;
/// `FragmentedSettingsBuilder.TAG_VGAP`.
const ROW_GAP: f32 = 6.;
/// `Box.createVerticalStrut`.
const LEAST_HEIGHT: f32 = 30.;
/// `FlowLayout`'s gaps around the button.
const ADD_GAP: f32 = 5.;
/// After the button and after the link.
const AFTER_ADD: f32 = 5.;
/// Around the pointer, what is there is under it.
const REACH: f32 = 5.;

/// A tag, by whose `key` its owner knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct RowTag {
    pub key: usize,
    pub text: SharedString,
    pub icon: Option<SharedString>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TagRowEvent {
    /// The button or the link that adds a tag was pressed, whose list goes under these bounds.
    Add(Bounds<Pixels>),
    /// A tag was double-clicked.
    Edit(usize),
    /// The tags or their order are others now.
    Changed,
}

struct DraggedTag {
    owner: EntityId,
    key: usize,
}

pub struct TagRow {
    tags: Vec<RowTag>,
    /// The text of the link, which is only there while there are no tags.
    add_text: SharedString,
    /// The tags' tooltip, about editing them.
    tooltip: Option<SharedString>,
    focus: HashMap<usize, FocusHandle>,
    places: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    button: Rc<Cell<Bounds<Pixels>>>,
    /// The tag with the drop place after it, or none for the first place.
    mark: Option<Option<usize>>,
}

impl EventEmitter<TagRowEvent> for TagRow {}

impl TagRow {
    pub fn new(add_text: impl Into<SharedString>, _: &mut Context<Self>) -> Self {
        Self {
            tags: Vec::new(),
            add_text: add_text.into(),
            tooltip: None,
            focus: HashMap::new(),
            places: Rc::default(),
            button: Rc::default(),
            mark: None,
        }
    }

    pub fn set_tooltip(&mut self, tooltip: Option<SharedString>, cx: &mut Context<Self>) {
        self.tooltip = tooltip;
        cx.notify();
    }

    pub fn tags(&self) -> &[RowTag] {
        &self.tags
    }

    pub fn set_tags(&mut self, tags: Vec<RowTag>, cx: &mut Context<Self>) {
        self.focus.retain(|key, _| tags.iter().any(|tag| tag.key == *key));
        self.tags = tags;
        cx.notify();
    }

    fn index(&self, key: usize) -> Option<usize> {
        self.tags.iter().position(|tag| tag.key == key)
    }

    fn remove(&mut self, key: usize, cx: &mut Context<Self>) {
        self.tags.retain(|tag| tag.key != key);
        self.focus.remove(&key);
        cx.emit(TagRowEvent::Changed);
        cx.notify();
    }

    /// `getReplaceButton`: the place in the order that the dragged tag would take, if it is another one.
    fn new_place(&self, dragged: usize, pointer: Point<Pixels>) -> Option<usize> {
        let reach = point(px(REACH), px(REACH));
        let area = Bounds::from_corners(pointer - reach, pointer + reach);
        let places = self.places.borrow();
        let place = |tag: &RowTag| places.get(&tag.key).copied();
        let over = self.tags.iter().position(|tag| place(tag).is_some_and(|place| place.intersects(&area)))?;
        if over == dragged {
            return None;
        }
        let left = place(&self.tags[over])?.center().x > pointer.x;
        let to = match (over < dragged, left) {
            (true, false) => over + 1,
            (false, true) => over - 1,
            _ => over,
        };
        (to != dragged).then_some(to)
    }

    fn dragged_over(&mut self, key: usize, pointer: Point<Pixels>, inside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dragged) = self.index(key) else { return };
        let to = self.new_place(dragged, pointer).filter(|_| inside);
        // `getDropButton`: after the tag before the new place.
        let mark = to.map(|to| if to > dragged { Some(to) } else { to.checked_sub(1) });
        if self.mark != mark {
            self.mark = mark;
            cx.notify();
        }
        drop_target::show_pointer(mark.is_some(), window, cx);
    }

    fn dropped(&mut self, key: usize, pointer: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.mark = None;
        cx.notify();
        let Some(dragged) = self.index(key) else { return };
        let Some(to) = self.new_place(dragged, pointer) else { return };
        let tag = self.tags.remove(dragged);
        self.tags.insert(to, tag);
        cx.emit(TagRowEvent::Changed);
        if let Some(focus) = self.focus.get(&key) {
            window.focus(focus, cx);
        }
    }

    fn render_tag(&self, index: usize, mark: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tag = &self.tags[index];
        let (key, owner) = (tag.key, cx.entity_id());
        let (places, this, dragging) = (self.places.clone(), cx.weak_entity(), cx.weak_entity());
        // Each has its number.
        let text = format!("{}. {}", index + 1, tag.text);
        let mut button = TagButton::new(("tag", key), text, move |_, cx| _ = this.update(cx, |this, cx| this.remove(key, cx)));
        button = button.focus_handle(self.focus[&key].clone());
        button = button.on_double_click(cx.listener(move |_, _, _, cx| cx.emit(TagRowEvent::Edit(key))));
        if let Some(icon) = &tag.icon {
            button = button.icon(icon.clone());
        }
        if let Some(tooltip) = &self.tooltip {
            button = button.help(HelpTooltip::new(tooltip.clone()));
        }
        div()
            .id(("tag-place", key))
            .relative()
            .flex()
            .items_center()
            .on_drag(DraggedTag { owner, key }, move |_, _, _, cx| {
                _ = dragging.update(cx, |this, _| this.mark = None);
                NoImage::new(cx)
            })
            .child(canvas(move |area, _, _| _ = places.borrow_mut().insert(key, area), |_, _, _, _| {}).absolute().size_full())
            .child(button)
            .child(div().px(px(DROP_PLACE_GAP)).child(drop_place(mark)))
    }
}

/// The room for the line that shows where a dragged tag goes, and the line if it is there.
fn drop_place(shown: bool) -> impl IntoElement {
    let (width, height) = DROP_PLACE_SIZE;
    div().flex_none().w(px(width)).h(px(height)).children(shown.then(|| icon(DROP_PLACE).area(px(width), px(height))))
}

impl Render for TagRow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for tag in &self.tags {
            self.focus.entry(tag.key).or_insert_with(|| cx.focus_handle().tab_stop(true));
        }
        self.places.borrow_mut().clear();
        // The drag may have ended elsewhere.
        let mark = self.mark.filter(|_| cx.has_active_drag());
        let id = cx.entity_id();
        let tags: Vec<_> = (0..self.tags.len()).map(|index| self.render_tag(index, mark == Some(Some(index)), cx)).collect();
        let (measured, pressed) = (self.button.clone(), self.button.clone());
        let add = InplaceButton::new("add-tag", ADD)
            .help(HelpTooltip::new(self.add_text.clone()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(TagRowEvent::Add(pressed.get()))));
        let area = canvas(move |area, _, _| measured.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let add = div().relative().flex_none().size(px(inplace_button::SIZE)).child(area).child(add);
        let button = self.button.clone();
        let link = self.tags.is_empty().then(|| {
            let link = LinkLabel::new("add-tag-link", self.add_text.clone()).action();
            // `FlowLayout`: in the middle of the row, rounded down.
            let top = ((LEAST_HEIGHT - LinkLabel::size(&self.add_text, false, window, cx).1) / 2.).floor();
            div()
                .h(px(LEAST_HEIGHT))
                .pt(px(top))
                .pl(px(ACTION_FOCUS_INSET))
                .pr(px(ACTION_FOCUS_INSET + AFTER_ADD))
                .child(link.on_click(cx.listener(move |_, _, _, cx| cx.emit(TagRowEvent::Add(button.get())))))
        });
        div()
            .id("tag-row")
            .flex()
            .flex_wrap()
            .content_start()
            .items_center()
            .py(px(ROW_GAP))
            .gap_y(px(ROW_GAP))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedTag>, window, cx| {
                let drag = event.drag(cx);
                if drag.owner == id {
                    let (key, pointer) = (drag.key, event.event.position);
                    this.dragged_over(key, pointer, event.bounds.contains(&pointer), window, cx);
                }
            }))
            .on_drop(cx.listener(move |this, drag: &DraggedTag, window, cx| {
                if drag.owner == id {
                    this.dropped(drag.key, window.mouse_position(), window, cx);
                }
            }))
            .child(div().h(px(LEAST_HEIGHT)))
            .child(drop_place(mark == Some(None)))
            .children(tags)
            .child(div().p(px(ADD_GAP)).pr(px(ADD_GAP + AFTER_ADD)).child(add))
            .children(link)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;

    fn row(cx: &mut TestAppContext) -> (gpui::Entity<TagRow>, Rc<RefCell<Vec<TagRowEvent>>>, VisualTestContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (row, mut cx) = cx.add_window_view(|_, cx| {
            let mut row = TagRow::new("Add", cx);
            row.set_tags(["A", "B", "C", "D"].into_iter().enumerate().map(|(key, text)| tag(key, text)).collect(), cx);
            row
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let kept = events.clone();
        cx.update(|_, cx| cx.subscribe(&row, move |_, event, _| kept.borrow_mut().push(event.clone())).detach());
        cx.run_until_parked_with_frame();
        (row, events, cx)
    }

    fn tag(key: usize, text: &'static str) -> RowTag {
        RowTag { key, text: text.into(), icon: None }
    }

    fn texts(row: &gpui::Entity<TagRow>, cx: &mut VisualTestContext) -> String {
        row.read_with(cx, |row, _| row.tags.iter().map(|tag| tag.text.to_string()).collect())
    }

    fn place(row: &gpui::Entity<TagRow>, key: usize, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        row.read_with(cx, |row, _| row.places.borrow()[&key])
    }

    /// Drags a tag to a point of another one, `share` of the way along it, and tells where the drop place showed.
    fn drag(row: &gpui::Entity<TagRow>, (from, to): (usize, usize), share: f32, cx: &mut VisualTestContext) -> Option<Option<usize>> {
        let (from, to) = (place(row, from, cx), place(row, to, cx));
        let start = from.origin + point(px(20.), px(17.));
        let end = to.origin + point(to.size.width * share, px(17.));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(start + point(px(6.), px(0.)), MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::none());
        row.read_with(cx, |row, _| row.mark)
    }

    /// `getReplaceButton`, `getDropButton`.
    #[gpui::test]
    fn a_tag_goes_beside_the_one_it_is_dropped_on(cx: &mut TestAppContext) {
        let (row, events, mut cx) = row(cx);
        let cx = &mut cx;
        let cases = [
            // From left to right: after the other from its right half, before it from its left one.
            ((0, 2), 0.8, Some(Some(2)), "BCAD"),
            ((0, 2), 0.2, Some(Some(1)), "BACD"),
            // From right to left.
            ((3, 1), 0.2, Some(Some(0)), "ADBC"),
            ((3, 1), 0.8, Some(Some(1)), "ABDC"),
            ((3, 0), 0.2, Some(None), "DABC"),
            // Beside itself nothing changes.
            ((0, 1), 0.2, None, "ABCD"),
            ((1, 0), 0.8, None, "ABCD"),
            ((1, 1), 0.8, None, "ABCD"),
        ];
        for (tags, share, mark, order) in cases {
            row.update(cx, |row, cx| row.set_tags(vec![tag(0, "A"), tag(1, "B"), tag(2, "C"), tag(3, "D")], cx));
            cx.run_until_parked_with_frame();
            events.borrow_mut().clear();
            assert_eq!(drag(&row, tags, share, cx), mark, "{tags:?} {share}");
            let end = cx.update(|window, _| window.mouse_position());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
            assert_eq!(texts(&row, cx), order, "{tags:?} {share}");
            assert_eq!(events.borrow().len(), usize::from(order != "ABCD"));
        }
    }

    #[gpui::test]
    fn escape_and_leaving_the_row_drop_nothing(cx: &mut TestAppContext) {
        let (row, events, mut cx) = row(cx);
        let cx = &mut cx;
        assert_eq!(drag(&row, (0, 2), 0.8, cx), Some(Some(2)));
        cx.simulate_keystrokes("escape");
        let end = cx.update(|window, _| window.mouse_position());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::none());
        assert_eq!(drag(&row, (0, 2), 0.8, cx), Some(Some(2)));
        let away = end + point(px(0.), px(200.));
        cx.simulate_mouse_move(away, MouseButton::Left, Modifiers::none());
        assert_eq!(row.read_with(cx, |row, _| row.mark), None);
        cx.simulate_mouse_up(away, MouseButton::Left, Modifiers::none());
        assert_eq!((texts(&row, cx).as_str(), events.borrow().len()), ("ABCD", 0));
    }

    #[gpui::test]
    fn the_button_adds_and_the_link_only_without_tags(cx: &mut TestAppContext) {
        let (row, events, mut cx) = row(cx);
        let cx = &mut cx;
        let button = row.read_with(cx, |row, _| row.button.get());
        cx.simulate_click(button.center(), Modifiers::none());
        assert_eq!(events.borrow().as_slice(), [TagRowEvent::Add(button)]);
        events.borrow_mut().clear();
        row.update(cx, |row, cx| row.set_tags(Vec::new(), cx));
        cx.run_until_parked_with_frame();
        let button = row.read_with(cx, |row, _| row.button.get());
        // The link after the button has the list under the button too.
        cx.simulate_click(button.center() + point(px(26.), px(0.)), Modifiers::none());
        assert_eq!(events.borrow().as_slice(), [TagRowEvent::Add(button)]);
    }
}
