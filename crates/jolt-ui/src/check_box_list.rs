// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/CheckBoxList.java.

//! A list whose rows are check boxes (`CheckBoxList`), with a second text at their right if they have one. A click on a box changes
//! it, as Space does with the boxes of all selected rows; a click elsewhere on a row only selects it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::checkbox::{self, CheckBox, ICON_SIZE, TEXT_GAP};
use crate::jb_list::{self, JbList};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme as _, FontMetrics};

/// `List.focusCellHighlightBorder`, which stands for the boxes' own.
const BORDER: f32 = 1.;
/// The part of a row that belongs to its box (`getCheckBoxDimension`): the icon after the box's margin.
const BOX_WIDTH: f32 = 1. + ICON_SIZE;

/// A row of the list.
#[derive(Clone)]
pub struct CheckItem {
    pub text: SharedString,
    pub checked: bool,
    pub enabled: bool,
    /// Shown small and gray at the row's right (`getSecondaryText`).
    pub second: Option<SharedString>,
}

impl CheckItem {
    pub fn new(text: impl Into<SharedString>, checked: bool) -> Self {
        Self { text: text.into(), checked, enabled: true, second: None }
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn second(mut self, text: impl Into<SharedString>) -> Self {
        self.second = Some(text.into());
        self
    }
}

/// The box of the row with that index was checked or cleared (`CheckBoxListListener`).
pub struct ItemChecked(pub usize, pub bool);

pub struct CheckBoxList {
    items: Rc<RefCell<Vec<CheckItem>>>,
    list: Entity<JbList>,
    enabled: Rc<Cell<bool>>,
}

impl EventEmitter<ItemChecked> for CheckBoxList {}

impl CheckBoxList {
    /// The list, changed by `change` before it shows: whether several rows can be selected, its border.
    pub fn new(items: Vec<CheckItem>, change: impl FnOnce(JbList, &mut Context<JbList>) -> JbList, cx: &mut Context<Self>) -> Self {
        let count = items.len();
        let items = Rc::new(RefCell::new(items));
        let (shown, measured) = (items.clone(), items.clone());
        let enabled = Rc::new(Cell::new(true));
        let shows_enabled = enabled.clone();
        let this = cx.weak_entity();
        let list = cx.new(|cx| {
            let height = row_height(cx);
            let mut list = JbList::new(
                count,
                height,
                move |row, _, _| {
                    let Some(item) = shown.borrow().get(row.item).cloned() else { return crate::tree::paint_nothing() };
                    let is_enabled = item.enabled && shows_enabled.get();
                    let (this, index, is_selected) = (this.clone(), row.item, row.is_selected);
                    Rc::new(move |window, cx| {
                        let this = this.clone();
                        let toggle = move |cx: &mut App| _ = this.update(cx, |this, cx| this.clicked(index, cx));
                        paint(&item, index, (is_enabled, is_selected), toggle, window, cx)
                    })
                },
                cx,
            );
            list.set_cell_width(move |row, window, cx| measured.borrow().get(row.item).map_or(0., |item| item_width(item, window, cx)));
            change(list, cx)
        });
        Self { items, list, enabled }
    }

    pub fn list(&self) -> &Entity<JbList> {
        &self.list
    }

    /// Whether each box is checked, in the rows' order.
    pub fn checked(&self) -> Vec<bool> {
        self.items.borrow().iter().map(|item| item.checked).collect()
    }

    /// `setItemSelected`, of which nobody is told.
    pub fn set_checked(&mut self, index: usize, checked: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.items.borrow_mut().get_mut(index) {
            item.checked = checked;
        }
        self.list.update(cx, |_, cx| cx.notify());
    }

    pub fn set_items(&mut self, items: Vec<CheckItem>, cx: &mut Context<Self>) {
        let count = items.len();
        self.items.replace(items);
        self.list.update(cx, |list, cx| list.set_rows(count, cx));
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled.set(enabled);
        self.list.update(cx, |list, cx| list.set_enabled(enabled, cx));
    }

    fn change(&mut self, index: usize, checked: bool, cx: &mut Context<Self>) {
        self.set_checked(index, checked, cx);
        cx.emit(ItemChecked(index, checked));
    }

    fn clicked(&mut self, index: usize, cx: &mut Context<Self>) {
        let item = self.items.borrow().get(index).cloned();
        if let Some(item) = item.filter(|item| item.enabled && self.enabled.get()) {
            self.change(index, !item.checked, cx);
        }
    }

    /// Space gives all the selected boxes the state that the first of them doesn't have.
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if event.keystroke.key != "space" || modifiers.platform || modifiers.control || modifiers.alt || !self.enabled.get() {
            return;
        }
        let mut selected = self.list.read(cx).selected_items();
        selected.retain(|&index| self.items.borrow().get(index).is_some_and(|item| item.enabled));
        cx.stop_propagation();
        let Some(checked) = selected.first().map(|&first| !self.items.borrow()[first].checked) else { return };
        for index in selected {
            self.change(index, checked, cx);
        }
    }
}

/// The box's icon, or the text where that is taller, in the border.
fn row_height(cx: &App) -> f32 {
    ICON_SIZE.max(metrics(cx).height as f32) + 2. * BORDER
}

fn metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx)
}

/// With the room after it, as much as is left of a check box of its own.
fn second_width(text: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    f32::from(java_string_width(text, &font, crate::fonts::small_font_size(theme.ui_font_size), window)) + checkbox::INSETS.1
}

fn item_width(item: &CheckItem, window: &Window, cx: &App) -> f32 {
    let second = item.second.as_ref().map_or(0., |text| second_width(text, window, cx));
    BORDER + CheckBox::width(&item.text, window, cx) + second + BORDER
}

/// `CellRenderer`.
fn paint(
    item: &CheckItem,
    index: usize,
    (is_enabled, is_selected): (bool, bool),
    toggle: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let color = match is_selected {
        true => jb_list::list_selection_foreground(theme),
        false => theme.color_or("List.foreground", 0xDFE1E5),
    };
    let text_color = if is_enabled { color } else { theme.color_or("CheckBox.disabledText", 0x4C4F56) };
    let (row, metrics, font) = (row_height(cx), metrics(cx), crate::fonts::ui_font(&theme.ui_font_family));
    let text = |text: SharedString, metrics: &FontMetrics, size, color, baseline: i32| {
        let line = div().absolute().top(metrics.top_for_baseline(baseline)).h(metrics.line_height()).line_height(metrics.line_height());
        line.font(font.clone()).text_size(size).text_color(color).whitespace_nowrap().child(text)
    };
    // `layoutCompoundLabel`: the text beside the middle of the icon.
    let centered = |metrics: &FontMetrics| row as i32 / 2 - metrics.height / 2 + metrics.ascent;
    let icon_top = ((row - ICON_SIZE) / 2.).floor();
    let icon = crate::icon(checkbox::icon_path(false, item.checked, is_enabled, false)).size(px(ICON_SIZE));
    let second = item.second.clone().map(|shown| {
        let size = crate::fonts::small_font_size(theme.ui_font_size);
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let color = if is_selected { color } else { crate::color_util::gray() };
        let width = second_width(&shown, window, cx);
        text(shown, &metrics, size, color, centered(&metrics)).right(px(BORDER)).w(px(width))
    });
    div()
        .relative()
        .size_full()
        .child(div().absolute().left(px(BORDER)).top(px(icon_top)).child(icon))
        .child(
            text(item.text.clone(), &metrics, theme.ui_font_size, text_color, centered(&metrics)).left(px(BORDER + ICON_SIZE + TEXT_GAP)),
        )
        .children(second)
        .child(
            div()
                .id(("check-box-list-box", index))
                .absolute()
                .left(px(BORDER))
                .top(px(BORDER))
                .bottom_0()
                .w(px(BOX_WIDTH))
                .on_click(move |_, _, cx| toggle(cx)),
        )
        .into_any_element()
}

impl Focusable for CheckBoxList {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.list.read(cx).focus_handle(cx)
    }
}

impl Render for CheckBoxList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().on_key_down(cx.listener(Self::key_down)).child(self.list.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    fn list(is_multiple: bool, cx: &mut TestAppContext) -> (Entity<CheckBoxList>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            jb_list::bind_keys(cx);
        });
        let (list, cx) = cx.add_window_view(|window, cx| {
            let items = (0..5).map(|index| CheckItem { enabled: index != 2, ..CheckItem::new(format!("Item {index}"), index % 2 == 0) });
            let change = |list: JbList, cx: &mut Context<JbList>| {
                let list = list.without_border().with_first_selected(cx);
                if is_multiple { list.with_multiple_selection() } else { list }
            };
            let list = CheckBoxList::new(items.collect(), change, cx);
            window.focus(&list.focus_handle(cx), cx);
            list
        });
        cx.run_until_parked_with_frame();
        (list, cx)
    }

    fn state(list: &Entity<CheckBoxList>, cx: &VisualTestContext) -> (Vec<usize>, String) {
        list.read_with(cx, |list, cx| {
            let checked = list.checked().iter().map(|checked| if *checked { 'x' } else { '-' }).collect();
            (list.list.read(cx).selected_items(), checked)
        })
    }

    /// Clicks on the second row, which the reference has from 30 to 56, and on others.
    #[gpui::test]
    fn a_click_on_a_box_changes_it(cx: &mut TestAppContext) {
        let (list, mut cx) = list(false, cx);
        let cx = &mut cx;
        let mut after = |x: f32, y: f32, modifiers: Modifiers| {
            cx.simulate_click(point(px(x), px(y)), modifiers);
            cx.run_until_parked_with_frame();
            state(&list, cx)
        };
        let none = Modifiers::none();
        assert_eq!(after(0., 43., none), (vec![1], "x-x-x".into()));
        assert_eq!(after(1., 43., none), (vec![1], "xxx-x".into()));
        assert_eq!(after(25., 43., none), (vec![1], "x-x-x".into()));
        assert_eq!(after(26., 43., none), (vec![1], "x-x-x".into()));
        assert_eq!(after(10., 30., none), (vec![1], "x-x-x".into()));
        assert_eq!(after(10., 31., none), (vec![1], "xxx-x".into()));
        assert_eq!(after(10., 55., none), (vec![1], "x-x-x".into()));
        assert_eq!(after(10., 61., none), (vec![2], "x-x-x".into()), "a disabled box");
        assert_eq!(after(10., 140., none), (vec![4], "x-x-x".into()), "below them");
        assert_eq!(after(10., 6., Modifiers::shift()), (vec![0], "--x-x".into()));
    }

    #[gpui::test]
    fn space_changes_the_selected_boxes(cx: &mut TestAppContext) {
        let (list, mut cx) = list(true, cx);
        let cx = &mut cx;
        // The texts of the rows are clicked, all but the first with the key that adds them.
        let mut after = |rows: &[usize]| {
            for (index, row) in rows.iter().enumerate() {
                let modifiers = if index == 0 { Modifiers::none() } else { cx.read(Modifiers::secondary_key) };
                cx.simulate_click(point(px(60.), px(17. + 26. * *row as f32)), modifiers);
                cx.run_until_parked_with_frame();
            }
            cx.simulate_keystrokes("space");
            state(&list, cx).1
        };
        assert_eq!([after(&[0]), after(&[0]), after(&[2])], ["--x-x", "x-x-x", "x-x-x"]);
        assert_eq!([after(&[0, 1, 2, 3]), after(&[1, 4]), after(&[1, 1])], ["--x-x", "-xx-x", "-xx-x"]);
        list.update(cx, |list, cx| list.set_enabled(false, cx));
        cx.simulate_keystrokes("space");
        assert_eq!(state(&list, cx).1, "-xx-x");
    }
}
