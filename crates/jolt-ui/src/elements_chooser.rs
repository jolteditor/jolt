// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/util/ElementsChooser.java
// - platform/platform-impl/src/com/intellij/ide/util/MultiStateElementsChooser.java
// - platform/core-ui/src/ui/BooleanTableCellRenderer.java
// - platform/util/ui/src/com/intellij/ui/TableUtil.java (setupCheckboxColumn)

//! A list of elements to mark (`ElementsChooser`): a table with a check box and an element in each
//! row, those not marked greyed. Space marks the selected ones. While something is typed only the elements it is
//! found in show.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::ActiveTheme;
use crate::checkbox;
use crate::colored_text::{ColoredCell, Fragment};
use crate::current_theme::table;
use crate::name_matcher::MinusculeMatcher;
use crate::table::{Table, TableColumn, TableLook};

/// The scroll pane's preferred size (`JBUI.size(100, 155)`).
pub const PREFERRED_SIZE: gpui::Size<f32> = gpui::Size { width: 100., height: 155. };
/// `TableUtil.setupCheckboxColumn`: a `JCheckBox` without a text, its icon after the border's left
/// inset.
pub(crate) const CHECK_COLUMN_WIDTH: f32 = checkbox::INSETS.1 + checkbox::ICON_SIZE;

/// An element to mark: its text and icon (`getItemText`, `getItemIcon`), and more about it (`ElementProperties`).
#[derive(Clone, Default)]
pub struct Element {
    pub text: SharedString,
    pub icon: Option<SharedString>,
    pub marked: bool,
    /// Follows the text, in parentheses and grey.
    pub location: Option<SharedString>,
    /// The text's color while the element is marked and not selected.
    pub color: Option<Hsla>,
    /// The background while the element is neither selected nor hovered.
    pub background: Option<Hsla>,
}

/// Elements were marked or unmarked (`ElementsMarkListener`), all that one action changed.
pub struct MarksChanged;

pub struct ElementsChooser {
    elements: Rc<RefCell<Vec<Element>>>,
    table: Entity<Table>,
    enabled: Rc<Cell<bool>>,
}

impl EventEmitter<MarksChanged> for ElementsChooser {}

impl ElementsChooser {
    pub fn new(elements: Vec<Element>, cx: &mut Context<Self>) -> Self {
        let count = elements.len();
        let elements = Rc::new(RefCell::new(elements));
        let [shown, measured, copied, searched] = std::array::from_fn(|_| elements.clone());
        let enabled = Rc::new(Cell::new(true));
        let is_enabled = enabled.clone();
        let this = cx.weak_entity();
        let table = cx.new(|cx| {
            let mut table = Table::new(
                vec![TableColumn::new("", CHECK_COLUMN_WIDTH), TableColumn::new("", 0.)],
                move |row, column, state, _, cx| {
                    let Some(element) = shown.borrow().get(row).cloned() else { return crate::tree::paint_nothing() };
                    let enabled = is_enabled.get();
                    if column > 0 {
                        let matcher = state.speed_search.as_deref();
                        let cell = element_cell(&element, enabled, state.selected, state.foreground, matcher, cx);
                        let mut painter = crate::tree::paint_element(cell);
                        if let Some(color) = element.background.filter(|_| !state.selected && !state.hovered) {
                            let cell = painter;
                            painter = Rc::new(move |window, cx| div().size_full().bg(color).child(cell(window, cx)).into_any_element());
                        }
                        return crate::table::framed_cell(painter, state.has_focus);
                    }
                    let this = this.clone();
                    Rc::new(move |_, cx| {
                        let icon = checkbox::icon_path(false, element.marked, enabled, false);
                        // `BooleanTableCellRenderer`: centered both ways, without a border.
                        let left = ((CHECK_COLUMN_WIDTH - checkbox::ICON_SIZE) / 2.).floor();
                        let top = ((row_height(cx) - checkbox::ICON_SIZE) / 2.).floor();
                        let this = this.clone();
                        // The cell's editor, a check box as large as the cell.
                        div()
                            .id(("mark", row))
                            .size_full()
                            .child(div().absolute().left(px(left)).top(px(top)).child(crate::icon(icon).size(px(checkbox::ICON_SIZE))))
                            .on_click(move |_, _, cx| _ = this.update(cx, |this, cx| this.toggle(row, cx)))
                            .into_any_element()
                    })
                },
                cx,
            );
            table.set_look(look(true, cx));
            table.set_first_column_width(CHECK_COLUMN_WIDTH);
            table.set_multiple_selection();
            table.set_cell_width(move |row, column, window, cx| match measured.borrow().get(row) {
                Some(element) if column > 0 => {
                    element_cell(element, true, false, table::foreground(cx.theme()), None, cx).preferred_width(window, cx)
                }
                _ => 0.,
            });
            table.set_cell_text(move |row, column, _| {
                let elements: &[Element] = &copied.borrow();
                elements.get(row).map_or_else(String::new, |it| if column == 0 { it.marked.to_string() } else { it.text.to_string() })
            });
            // `TableSpeedSearch.TO_STRING`: none for a mark.
            table.set_search_cells(move |row, column, _| {
                searched.borrow().get(row).filter(|_| column > 0).map(|element| element.text.to_string()).unwrap_or_default()
            });
            table.set_filtering();
            table.set_row_count(count, cx);
            table
        });
        Self { elements, table, enabled }
    }

    /// `setEnabled`: disabled, no element can be selected or marked.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled.set(enabled);
        let count = self.elements.borrow().len();
        self.table.update(cx, |table, cx| {
            table.set_selectable(enabled);
            table.set_row_count(count, cx);
        });
    }

    /// `selectElements`.
    pub fn select(&mut self, elements: &[usize], cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| table.select_rows(elements, cx));
    }

    /// In a popup that never has the focus (`JBPopup.setFocusable(false)`).
    pub fn unfocusable(self, cx: &mut Context<Self>) -> Self {
        self.table.update(cx, |table, cx| table.set_look(look(false, cx)));
        self
    }

    /// Whether each element is marked, in their order (`getMarkedElements`).
    pub fn marks(&self) -> Vec<bool> {
        self.elements.borrow().iter().map(|element| element.marked).collect()
    }

    fn toggle(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.enabled.get() {
            self.change(|index, marked| (index == row) != marked, cx);
        }
    }

    /// The table's Space: marks the selected elements, or unmarks them if they all are marked (`getNextState`).
    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let selected = self.table.read(cx).selected_rows();
        let marked = self.elements.borrow().iter().enumerate().all(|(row, element)| element.marked || !selected.contains(&row));
        self.change(|row, was| if selected.contains(&row) { !marked } else { was }, cx);
    }

    /// The table's keys apart from every table's (`registerKeyboardAction`, and `BasicTableUI`'s `selectAll`).
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let gpui::Keystroke { key, modifiers, .. } = &event.keystroke;
        let action = match key.as_str() {
            "space" if !modifiers.modified() => {
                cx.stop_propagation();
                return self.toggle_selected(cx);
            }
            "a" if *modifiers == gpui::Modifiers::secondary_key(cx) => "selectAll",
            _ => return,
        };
        cx.stop_propagation();
        self.table.update(cx, |table, cx| table.perform_action(action, cx));
    }

    /// `setAllElementsMarked`.
    pub fn set_all_marked(&mut self, marked: bool, cx: &mut Context<Self>) {
        self.change(|_, _| marked, cx);
    }

    /// `invertSelection`.
    pub fn invert(&mut self, cx: &mut Context<Self>) {
        self.change(|_, marked| !marked, cx);
    }

    fn change(&mut self, mark: impl Fn(usize, bool) -> bool, cx: &mut Context<Self>) {
        let mut changed = false;
        for (index, element) in self.elements.borrow_mut().iter_mut().enumerate() {
            let marked = mark(index, element.marked);
            changed |= marked != element.marked;
            element.marked = marked;
        }
        if changed {
            self.table.update(cx, |_, cx| cx.notify());
            cx.emit(MarksChanged);
        }
    }
}

/// The cells' renderers take the table's own selection colors, the focused ones.
fn look(focusable: bool, cx: &App) -> TableLook {
    TableLook {
        header: false,
        row_height: Some(row_height(cx)),
        focusable,
        selection_focused: true,
        tab_in_cells: false,
        home_and_end_in_rows: true,
        ..Default::default()
    }
}

/// `JBTable.calculateRowHeight`: the tallest renderer's, the check box's.
fn row_height(cx: &App) -> f32 {
    Table::row_height(cx).max(checkbox::HEIGHT)
}

/// `MyElementColumnCellRenderer`: an element that isn't marked, or is in a disabled list, is disabled, unless its row is
/// selected.
fn element_cell(
    element: &Element,
    enabled: bool,
    selected: bool,
    foreground: Hsla,
    matcher: Option<&MinusculeMatcher>,
    cx: &App,
) -> ColoredCell {
    // `NamedColorUtil.getInactiveTextColor`, a disabled `SimpleColoredComponent`'s.
    let inactive = cx.theme().color_or("Component.infoForeground", 0x868A91);
    // `TableCellState.modifyAttributes`: a selected row's texts all have the selection's color.
    let (color, location_color) = match (selected, enabled && element.marked) {
        (true, _) => (foreground, foreground),
        (_, true) => (element.color.unwrap_or(foreground), inactive),
        _ => (inactive, inactive),
    };
    let cell = ColoredCell::new(row_height(cx)).table_border().append(Fragment::new(element.text.clone(), color));
    let cell = crate::speed_search::highlight(cell, 1, matcher);
    let location = element.location.as_ref().filter(|location| !location.is_empty());
    let cell = cell.append_all(location.map(|location| Fragment::new(format!(" ({location})"), location_color)));
    match &element.icon {
        Some(icon) => cell.icon(icon.clone()),
        None => cell,
    }
}

impl Focusable for ElementsChooser {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }
}

impl Render for ElementsChooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::scrollbar::pane_border(self.table.clone(), window, cx).on_key_down(cx.listener(Self::key_down))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn the_keyboard_selects_and_marks(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let (chooser, mut cx) = cx.add_window_view(|window, cx| {
            let elements = (0..5).map(|row| Element { text: format!("{row}").into(), marked: row > 0, ..Default::default() });
            let chooser = ElementsChooser::new(elements.collect(), cx);
            window.focus(&chooser.focus_handle(cx), cx);
            chooser
        });
        let cx = &mut cx;
        let mut after = |keys: &str| {
            cx.simulate_keystrokes(keys);
            chooser.read_with(cx, |chooser, cx| {
                let marked = chooser.marks().iter().map(|marked| if *marked { 'x' } else { '-' }).collect::<String>();
                (chooser.table.read(cx).selection().rows().collect::<Vec<_>>(), marked)
            })
        };
        let state = |rows: &[usize], marked: &str| (rows.to_vec(), marked.to_owned());
        assert_eq!(after("space"), state(&[], "-xxxx"), "nothing is selected");
        assert_eq!(after("down"), state(&[0], "-xxxx"));
        assert_eq!(after("space"), state(&[0], "xxxxx"));
        assert_eq!(after("space"), state(&[0], "-xxxx"));
        assert_eq!(after("shift-down shift-down"), state(&[0, 1, 2], "-xxxx"));
        // Not all are marked: all get it, then none has it.
        assert_eq!(after("space"), state(&[0, 1, 2], "xxxxx"));
        assert_eq!(after("space"), state(&[0, 1, 2], "---xx"));
        assert_eq!(after("down"), state(&[3], "---xx"), "on from the last one");
        assert_eq!(after("end"), state(&[4], "---xx"));
        assert_eq!(after("down"), state(&[4], "---xx"));
        assert_eq!(after("home up"), state(&[0], "---xx"));
        assert_eq!(after("shift-end space"), state(&[0, 1, 2, 3, 4], "xxxxx"));
        assert_eq!(after("up"), state(&[3], "xxxxx"));
        assert_eq!(after("secondary-a space"), state(&[0, 1, 2, 3, 4], "-----"));
    }

    /// The selected rows and the marks after each key, as in IntelliJ.
    #[gpui::test]
    fn keys_are_those_of_the_reference(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        for (keys, expected) in [
            ("pagedown", "4:-xxxx"),
            ("down pagedown pageup", "0:-xxxx 4:-xxxx 0:-xxxx"),
            ("down shift-pagedown shift-pageup", "0:-xxxx 01234:-xxxx 0:-xxxx"),
            ("down shift-end shift-home", "0:-xxxx 01234:-xxxx 0:-xxxx"),
            ("down down shift-home space", "0:-xxxx 1:-xxxx 01:-xxxx 01:xxxxx"),
            ("enter", ":-xxxx"),
            ("down enter", "0:-xxxx 0:-xxxx"),
            ("down right space", "0:-xxxx 0:-xxxx 0:xxxxx"),
            ("down left space", "0:-xxxx 0:-xxxx 0:xxxxx"),
            ("end shift-up shift-up space", "4:-xxxx 34:-xxxx 234:-xxxx 234:-x---"),
            ("down shift-space", "0:-xxxx 0:-xxxx"),
        ] {
            let (chooser, mut cx) = cx.add_window_view(|window, cx| {
                let elements = (0..5).map(|row| Element { text: format!("{row}").into(), marked: row > 0, ..Default::default() });
                let chooser = ElementsChooser::new(elements.collect(), cx);
                window.focus(&chooser.focus_handle(cx), cx);
                chooser
            });
            let cx = &mut cx;
            cx.run_until_parked_with_frame();
            let states = keys.split(' ').map(|key| {
                cx.simulate_keystrokes(key);
                chooser.read_with(cx, |chooser, cx| {
                    let rows: String = chooser.table.read(cx).selection().rows().map(|row| row.to_string()).collect();
                    let marks: String = chooser.marks().iter().map(|marked| if *marked { 'x' } else { '-' }).collect();
                    format!("{rows}:{marks}")
                })
            });
            assert_eq!(states.collect::<Vec<_>>().join(" "), expected, "{keys}");
        }
    }

    /// Keys, text typed (`'al`), and the focus lost and back; then the names that show, marked ones with `+` and selected ones in
    /// brackets, and the text searched for.
    #[gpui::test]
    fn typing_leaves_the_matches(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        for (keys, expected) in [
            ("'al space down space", "alpha+ [alphabet+] 'al'"),
            ("'al space down space backspace", "alpha+ beta gamma [alphabet+] delta 'a'"),
            ("'al space down space backspace backspace backspace", "alpha+ beta gamma [alphabet+] delta ''"),
            ("'al space down space escape", "alpha+ beta gamma [alphabet+] delta"),
            ("down down 'g", "[gamma] 'g'"),
            ("down down 'g space escape", "alpha beta [gamma+] alphabet delta"),
            ("down down 'z", "'z'"),
            ("down down 'z escape", "alpha [beta] gamma alphabet delta"),
            ("down down 'a", "alpha [beta] gamma alphabet delta 'a'"),
            ("down down 'a 'l", "alpha [alphabet] 'al'"),
            ("down down 'a 'l 'q", "'alq'"),
            ("down down 'a 'l 'q backspace", "alpha [alphabet] 'al'"),
            ("'z", "'z'"),
            ("'z escape", "[alpha] beta gamma alphabet delta"),
            ("'a 'l pagedown enter", "alpha [alphabet] 'al'"),
            ("'a 'l down blur", "alpha [alphabet]"),
            ("'a 'l down blur focus", "alpha [alphabet] 'al'"),
            ("'a 'l down blur focus escape", "alpha beta gamma [alphabet] delta"),
        ] {
            let (chooser, mut cx) = cx.add_window_view(|window, cx| {
                let elements = ["alpha", "beta", "gamma", "alphabet", "delta"];
                let elements = elements.map(|text| Element { text: text.into(), ..Default::default() });
                let chooser = ElementsChooser::new(elements.into(), cx);
                window.focus(&chooser.focus_handle(cx), cx);
                chooser
            });
            let cx = &mut cx;
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked_with_frame();
            for key in keys.split(' ') {
                match key.strip_prefix('\'') {
                    Some(text) => cx.simulate_input(text),
                    None if key == "blur" => cx.update(|window, cx| window.blur(cx)),
                    None if key == "focus" => cx.update(|window, cx| window.focus(&chooser.focus_handle(cx), cx)),
                    None => cx.simulate_keystrokes(key),
                }
                cx.run_until_parked_with_frame();
            }
            let state = chooser.update(cx, |chooser, cx| {
                chooser.table.update(cx, |table, _| {
                    let elements = chooser.elements.borrow();
                    let shown = (0..table.row_count()).map(|place| {
                        let element = &elements[table.row_at_place(place)];
                        let name = format!("{}{}", element.text, if element.marked { "+" } else { "" });
                        if table.selection().contains(place) { format!("[{name}]") } else { name }
                    });
                    let shown: Vec<_> = shown.collect();
                    let text = crate::speed_search::SpeedSearchHost::speed_search(table).text().map(|text| format!("'{text}'"));
                    shown.into_iter().chain(text).collect::<Vec<_>>().join(" ")
                })
            });
            assert_eq!(state, expected, "after {keys}");
        }
    }
}
