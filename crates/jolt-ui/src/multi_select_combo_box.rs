// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/MultiSelectComboBox.kt.

//! A combo box in which several items are chosen (`MultiSelectComboBox`): it shows them side by side, each with a cross that
//! takes it out again, and its list has the others.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
    size,
};

use crate::combo_box::{ComboBox, ComboBoxEvent, EditorComponent};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics, icon};

/// `mySelectedPanel`'s `FlowLayout`: above and below the chosen items.
const ROW_GAP: f32 = 2.;
/// The rigid area between them.
const GAP: f32 = 5.;
/// An item's own `FlowLayout`: around its text and its cross.
const ITEM_GAP: f32 = 2.;
/// An item's border, above it.
const ITEM_BORDER: f32 = 2.;
const CROSS: f32 = 16.;

/// The user changed what is chosen.
pub struct SelectionChanged;

pub struct MultiSelectComboBox {
    items: Vec<SharedString>,
    /// The places of the chosen ones in `items`, in the order in which they were chosen.
    selected: Vec<usize>,
    /// The places of the others, in the list's order: one taken out goes last.
    others: Vec<usize>,
    enabled: bool,
    combo_box: Entity<ComboBox>,
    _chosen: Subscription,
}

impl EventEmitter<SelectionChanged> for MultiSelectComboBox {}

impl Focusable for MultiSelectComboBox {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.combo_box.focus_handle(cx)
    }
}

impl MultiSelectComboBox {
    /// With none of `items` chosen.
    pub fn new(items: Vec<SharedString>, cx: &mut Context<Self>) -> Self {
        let combo_box = cx.new(|cx| ComboBox::with_component(items.clone(), chosen_items(Vec::new(), None), cx));
        let chosen = cx.subscribe(&combo_box, |this, _, event: &ComboBoxEvent, cx| match event {
            ComboBoxEvent::Changed(index) => this.choose(*index, cx),
        });
        Self { others: (0..items.len()).collect(), items, selected: Vec::new(), enabled: true, combo_box, _chosen: chosen }
    }

    /// The places of the chosen items, in the order in which they were chosen.
    pub fn selected(&self) -> &[usize] {
        &self.selected
    }

    pub fn items(&self) -> &[SharedString] {
        &self.items
    }

    /// Chooses the items at these places alone, without an event; they show in the items' order.
    pub fn set_selected(&mut self, selected: &[usize], cx: &mut Context<Self>) {
        (self.selected, self.others) = (0..self.items.len()).partition(|index| selected.contains(index));
        self.update_boxes(cx);
    }

    /// Other items, of which those that were chosen stay so.
    pub fn set_items(&mut self, items: Vec<SharedString>, cx: &mut Context<Self>) {
        let chosen: Vec<_> = self.selected.iter().map(|&index| self.items[index].clone()).collect();
        let selected: Vec<_> = (0..items.len()).filter(|&index| chosen.contains(&items[index])).collect();
        self.items = items;
        self.set_selected(&selected, cx);
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        self.combo_box.update(cx, |combo_box, cx| combo_box.set_enabled(enabled, cx));
        self.update_boxes(cx);
    }

    /// The width that a layout gives it.
    pub fn lay_out(&mut self, width: f32, cx: &mut Context<Self>) {
        self.combo_box.update(cx, |combo_box, _| combo_box.lay_out(width));
    }

    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        self.combo_box.read(cx).preferred_width(window, cx)
    }

    /// `selectItem`: the one at this place in the list.
    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.others.len() {
            self.selected.push(self.others.remove(index));
            self.update_boxes(cx);
            cx.emit(SelectionChanged);
        }
    }

    /// `deselectItem`.
    fn take_out(&mut self, item: usize, cx: &mut Context<Self>) {
        if self.selected.contains(&item) {
            self.selected.retain(|&other| other != item);
            self.others.push(item);
            self.update_boxes(cx);
            cx.emit(SelectionChanged);
        }
    }

    /// `updateSelectedDisplay`.
    fn update_boxes(&mut self, cx: &mut Context<Self>) {
        let text = |&index: &usize| self.items[index].clone();
        let (chosen, others): (Vec<_>, _) =
            (self.selected.iter().map(|index| (*index, text(index))).collect(), self.others.iter().map(text));
        let others = others.collect();
        let this = cx.weak_entity();
        let combo_box = self.combo_box.downgrade();
        let on_press = Rc::new(move |cx: &mut App| drop(combo_box.update(cx, |combo_box, cx| combo_box.close_list(cx))));
        let on_click = Rc::new(move |item: usize, cx: &mut App| drop(this.update(cx, |this, cx| this.take_out(item, cx))));
        let crosses = self.enabled.then_some(Crosses { on_press, on_click });
        self.combo_box.update(cx, |combo_box, cx| combo_box.set_component(others, chosen_items(chosen, crosses), cx));
        cx.notify();
    }
}

/// What the crosses do while the box is enabled.
#[derive(Clone)]
struct Crosses {
    /// A press closes the list, as one anywhere outside of it does.
    on_press: Rc<dyn Fn(&mut App)>,
    on_click: Rc<dyn Fn(usize, &mut App)>,
}

/// An item's width with `text`, before the gap to the next one.
fn item_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let text = java_string_width(text, &crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window);
    f32::from(text) + CROSS + 3. * ITEM_GAP
}

/// `mySelectedPanel`.
fn chosen_items(items: Vec<(usize, SharedString)>, crosses: Option<Crosses>) -> EditorComponent {
    let items = Rc::new(items);
    let measured = items.clone();
    EditorComponent {
        size: Rc::new(move |window, cx| {
            let theme = cx.theme();
            let text = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
            let width: f32 = measured.iter().map(|(_, text)| item_width(text, window, cx)).sum();
            let gaps = measured.len().saturating_sub(1) as f32 * GAP;
            let height = if measured.is_empty() { 0. } else { ITEM_BORDER + text.max(CROSS) };
            size(width + gaps, height + 2. * ROW_GAP)
        }),
        draw: Rc::new(move |width, window, cx| draw_items(&items, crosses.as_ref(), width, window, cx)),
    }
}

fn draw_items(items: &[(usize, SharedString)], crosses: Option<&Crosses>, width: f32, window: &Window, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    let color = match crosses {
        Some(_) => theme.color_or("Label.foreground", 0xD1D3D9),
        None => theme.color_or("Label.disabledForeground", 0x4C4F56),
    };
    let background = theme.color_or("Panel.background", 0x191A1C);
    let row = (metrics.height as f32).max(CROSS);
    let mut left = 0.;
    let mut shown = Vec::new();
    for (place, (item, text)) in items.iter().enumerate() {
        let wide = item_width(text, window, cx);
        // `FlowLayout`: what doesn't fit goes to the next row, below the box.
        if place > 0 && left + wide > width {
            break;
        }
        let item = *item;
        let cross = div()
            .id(("cross", item))
            .absolute()
            .left(px(wide - ITEM_GAP - CROSS))
            .top(px(ITEM_BORDER + ((row - CROSS) / 2.).floor()))
            .size(px(CROSS))
            .child(icon("expui/general/closeSmall.svg"))
            .when_some(crosses.cloned(), |cross, Crosses { on_press, on_click }| {
                cross
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        on_press(cx);
                        // The box around it opens its list.
                        cx.stop_propagation();
                    })
                    .on_click(move |_, _, cx| on_click(item, cx))
            });
        let baseline = metrics.label_baseline(ITEM_BORDER as i32, row as i32);
        shown.push(
            div()
                .absolute()
                .left(px(left))
                .top(px(ROW_GAP))
                .w(px(wide))
                .h(px(ITEM_BORDER + row))
                .bg(background)
                .child(
                    div()
                        .absolute()
                        .left(px(ITEM_GAP))
                        .top(metrics.top_for_baseline(baseline))
                        .line_height(metrics.line_height())
                        .font(crate::fonts::ui_font(&theme.ui_font_family))
                        .text_size(theme.ui_font_size)
                        .text_color(color)
                        .whitespace_nowrap()
                        .child(text.clone()),
                )
                .child(cross),
        );
        left += wide + GAP;
    }
    div().relative().size_full().overflow_hidden().children(shown).into_any_element()
}

impl Render for MultiSelectComboBox {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex_none().child(self.combo_box.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    use super::*;

    const WIDTH: f32 = 300.;

    /// A box with the first `chosen` of its items chosen, and what its events said.
    #[allow(clippy::type_complexity)]
    fn combo_box(chosen: usize, cx: &mut TestAppContext) -> (Entity<MultiSelectComboBox>, Rc<RefCell<Vec<String>>>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Light", cx).expect("the theme");
            crate::combo_box::bind_keys(cx);
        });
        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        let told = events.clone();
        let (combo, cx) = cx.add_window_view(|_, cx| {
            let items = ["Java", "Kotlin", "Python", "Go", "Rust", "TypeScript"].map(SharedString::from).to_vec();
            let mut combo = MultiSelectComboBox::new(items, cx);
            combo.set_selected(&(0..chosen).collect::<Vec<_>>(), cx);
            combo.lay_out(WIDTH, cx);
            cx.subscribe_self(move |combo: &mut MultiSelectComboBox, _: &SelectionChanged, _| told.borrow_mut().push(names(combo)))
                .detach();
            combo
        });
        cx.run_until_parked_with_frame();
        (combo, events, cx)
    }

    fn names(combo: &MultiSelectComboBox) -> String {
        combo.selected.iter().map(|&index| combo.items[index].as_ref()).collect::<Vec<_>>().join(" ")
    }

    /// The chosen items, the others, and whether the list is open.
    fn state(combo: &Entity<MultiSelectComboBox>, cx: &mut VisualTestContext) -> (String, String, bool) {
        cx.run_until_parked_with_frame();
        combo.read_with(cx, |combo, cx| {
            let list = combo.combo_box.read(cx);
            (names(combo), list.items().iter().map(|item| item.as_ref()).collect::<Vec<_>>().join(" "), list.is_open())
        })
    }

    fn click(x: f32, cx: &mut VisualTestContext) {
        cx.simulate_click(point(px(x), px(16.)), Modifiers::default());
    }

    /// Where the cross of the first of the chosen items is.
    fn first_cross(combo: &Entity<MultiSelectComboBox>, cx: &mut VisualTestContext) -> f32 {
        cx.run_until_parked_with_frame();
        cx.update(|window, cx| {
            let combo = combo.read(cx);
            // `ComboBox.padding` inside the insets.
            3. + 9. + item_width(&combo.items[combo.selected[0]], window, cx) - ITEM_GAP - CROSS / 2.
        })
    }

    fn as_told(chosen: &str, others: &str, open: bool) -> (String, String, bool) {
        (chosen.into(), others.into(), open)
    }

    /// Each step's outcome is the reference build's.
    #[gpui::test]
    fn chooses_with_the_keys(cx: &mut TestAppContext) {
        let (combo, events, mut cx) = combo_box(2, cx);
        let cx = &mut cx;
        cx.update(|window, cx| window.focus(&combo.focus_handle(cx), cx));
        let steps = [
            ("up", as_told("Java Kotlin", "Python Go Rust TypeScript", false)),
            ("space", as_told("Java Kotlin", "Python Go Rust TypeScript", false)),
            ("down", as_told("Java Kotlin", "Python Go Rust TypeScript", true)),
            ("down", as_told("Java Kotlin Python", "Go Rust TypeScript", true)),
            ("up", as_told("Java Kotlin Python", "Go Rust TypeScript", true)),
            ("space", as_told("Java Kotlin Python", "Go Rust TypeScript", true)),
            ("enter", as_told("Java Kotlin Python", "Go Rust TypeScript", false)),
            ("alt-down", as_told("Java Kotlin Python", "Go Rust TypeScript", true)),
            ("escape", as_told("Java Kotlin Python", "Go Rust TypeScript", false)),
            ("r", as_told("Java Kotlin Python", "Go Rust TypeScript", false)),
            ("end", as_told("Java Kotlin Python TypeScript", "Go Rust", false)),
            ("pagedown", as_told("Java Kotlin Python TypeScript Rust", "Go", false)),
            ("home", as_told("Java Kotlin Python TypeScript Rust Go", "", false)),
            ("down", as_told("Java Kotlin Python TypeScript Rust Go", "", false)),
        ];
        for (key, outcome) in steps {
            cx.simulate_keystrokes(key);
            assert_eq!(state(&combo, cx), outcome, "after {key}");
        }
        assert_eq!(events.borrow().len(), 4);
    }

    #[gpui::test]
    fn an_open_list_stays_as_tall(cx: &mut TestAppContext) {
        let (combo, _, mut cx) = combo_box(2, cx);
        let cx = &mut cx;
        cx.update(|window, cx| window.focus(&combo.focus_handle(cx), cx));
        cx.simulate_keystrokes("down");
        cx.run_until_parked_with_frame();
        let list = *cx.windows().last().expect("the list");
        let height = |cx: &mut VisualTestContext| {
            cx.run_until_parked_with_frame();
            list.update(cx, |_, window, _| window.bounds().size.height).expect("the list")
        };
        let before = height(cx);
        for _ in 0..4 {
            cx.simulate_keystrokes("down");
            assert_eq!(height(cx), before);
        }
        assert_eq!(state(&combo, cx), as_told("Java Kotlin Python Go Rust TypeScript", "", true));
    }

    #[gpui::test]
    fn chooses_with_the_mouse(cx: &mut TestAppContext) {
        let (combo, events, mut cx) = combo_box(2, cx);
        let cx = &mut cx;
        let all = "Python Go Rust TypeScript";
        // The box is a button, next to the names and on them.
        for x in [200., 20., WIDTH - 10.] {
            click(x, cx);
            assert_eq!(state(&combo, cx), as_told("Java Kotlin", all, true), "at {x}");
            click(x, cx);
            assert_eq!(state(&combo, cx), as_told("Java Kotlin", all, false), "at {x}");
        }
        // A cross, with the list open and closed: its item goes last in the list.
        click(200., cx);
        click(first_cross(&combo, cx), cx);
        assert_eq!(state(&combo, cx), as_told("Kotlin", "Python Go Rust TypeScript Java", false));
        click(first_cross(&combo, cx), cx);
        assert_eq!(state(&combo, cx), as_told("", "Python Go Rust TypeScript Java Kotlin", false));
        assert_eq!(*events.borrow(), ["Kotlin", ""]);
    }

    #[gpui::test]
    fn disabled_does_nothing(cx: &mut TestAppContext) {
        let (combo, events, mut cx) = combo_box(2, cx);
        let cx = &mut cx;
        combo.update(cx, |combo, cx| combo.set_enabled(false, cx));
        cx.run_until_parked_with_frame();
        for x in [first_cross(&combo, cx), 200., WIDTH - 10.] {
            click(x, cx);
            assert_eq!(state(&combo, cx), as_told("Java Kotlin", "Python Go Rust TypeScript", false));
        }
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn other_items_keep_the_chosen_ones(cx: &mut TestAppContext) {
        let (combo, events, mut cx) = combo_box(2, cx);
        let cx = &mut cx;
        combo.update(cx, |combo, cx| combo.set_items(["Go", "Kotlin", "Zig"].map(SharedString::from).to_vec(), cx));
        assert_eq!(state(&combo, cx), as_told("Kotlin", "Go Zig", false));
        assert!(events.borrow().is_empty());
    }
}
