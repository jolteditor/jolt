// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/util/ElementsChooser.java
// - platform/platform-impl/src/com/intellij/ide/util/MultiStateElementsChooser.java
// - platform/core-ui/src/ui/BooleanTableCellRenderer.java
// - platform/util/ui/src/com/intellij/ui/TableUtil.java (setupCheckboxColumn)

//! A list of elements to mark (`ElementsChooser`): a table with a check box and an element in each
//! row, those not marked greyed. Space marks the selected ones. The speed search that filters them isn't ported.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::ActiveTheme;
use crate::checkbox;
use crate::colored_text::{ColoredCell, Fragment};
use crate::current_theme::table;
use crate::table::{Table, TableColumn, TableLook};

/// The scroll pane's preferred size (`JBUI.size(100, 155)`).
pub const PREFERRED_SIZE: gpui::Size<f32> = gpui::Size { width: 100., height: 155. };
/// `TableUtil.setupCheckboxColumn`: a `JCheckBox` without a text, its icon after the border's left
/// inset.
const CHECK_COLUMN_WIDTH: f32 = checkbox::INSETS.1 + checkbox::ICON_SIZE;

/// An element to mark: its text and icon (`getItemText`, `getItemIcon`).
#[derive(Clone)]
pub struct Element {
    pub text: SharedString,
    pub icon: Option<SharedString>,
    pub marked: bool,
}

/// Elements were marked or unmarked (`ElementsMarkListener`), all that one action changed.
pub struct MarksChanged;

pub struct ElementsChooser {
    elements: Rc<RefCell<Vec<Element>>>,
    table: Entity<Table>,
}

impl EventEmitter<MarksChanged> for ElementsChooser {}

impl ElementsChooser {
    pub fn new(elements: Vec<Element>, cx: &mut Context<Self>) -> Self {
        let count = elements.len();
        let elements = Rc::new(RefCell::new(elements));
        let (shown, measured, copied) = (elements.clone(), elements.clone(), elements.clone());
        let this = cx.weak_entity();
        let table = cx.new(|cx| {
            let mut table = Table::new(
                vec![TableColumn::new("", CHECK_COLUMN_WIDTH), TableColumn::new("", 0.)],
                move |row, column, state, _, cx| {
                    let Some(element) = shown.borrow().get(row).cloned() else { return crate::tree::paint_nothing() };
                    if column > 0 {
                        return crate::tree::paint_element(element_cell(&element, state.selected, state.foreground, cx));
                    }
                    let this = this.clone();
                    Rc::new(move |_, cx| {
                        let icon = checkbox::icon_path(false, element.marked, true, false);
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
                Some(element) if column > 0 => element_cell(element, false, table::foreground(cx.theme()), cx).preferred_width(window, cx),
                _ => 0.,
            });
            table.set_cell_text(move |row, column, _| {
                let elements: &[Element] = &copied.borrow();
                elements.get(row).map_or_else(String::new, |it| if column == 0 { it.marked.to_string() } else { it.text.to_string() })
            });
            table.set_row_count(count, cx);
            table
        });
        Self { elements, table }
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
        self.change(|index, marked| (index == row) != marked, cx);
    }

    /// The table's Space: marks the selected elements, or unmarks them if they all are marked (`getNextState`).
    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        let selection = self.table.read(cx).selection().clone();
        let marked = self.elements.borrow().iter().enumerate().all(|(row, element)| element.marked || !selection.contains(row));
        self.change(|row, was| if selection.contains(row) { !marked } else { was }, cx);
    }

    /// The table's keys apart from every table's (`registerKeyboardAction`, `installActions`, and `BasicTableUI`'s `selectAll`).
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let gpui::Keystroke { key, modifiers, .. } = &event.keystroke;
        let action = match key.as_str() {
            "space" if !modifiers.modified() => {
                cx.stop_propagation();
                return self.toggle_selected(cx);
            }
            "home" if !modifiers.modified() => "selectFirstRow",
            "end" if !modifiers.modified() => "selectLastRow",
            "home" if *modifiers == gpui::Modifiers::shift() => "selectFirstRowExtendSelection",
            "end" if *modifiers == gpui::Modifiers::shift() => "selectLastRowExtendSelection",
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
    TableLook { header: false, row_height: Some(row_height(cx)), focusable, selection_focused: true, ..Default::default() }
}

/// `JBTable.calculateRowHeight`: the tallest renderer's, the check box's.
fn row_height(cx: &App) -> f32 {
    Table::row_height(cx).max(checkbox::HEIGHT)
}

/// `MyElementColumnCellRenderer`: an element that isn't marked is disabled, unless its row is
/// selected.
fn element_cell(element: &Element, selected: bool, foreground: gpui::Hsla, cx: &App) -> ColoredCell {
    // `NamedColorUtil.getInactiveTextColor`, a disabled `SimpleColoredComponent`'s.
    let color = if selected || element.marked { foreground } else { cx.theme().color_or("Component.infoForeground", 0x868A91) };
    let cell = ColoredCell::new(row_height(cx)).table_border().append(Fragment::new(element.text.clone(), color));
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
            let elements = (0..5).map(|row| Element { text: format!("{row}").into(), icon: None, marked: row > 0 });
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
}
