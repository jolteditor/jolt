// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/util/ElementsChooser.java
// - platform/platform-impl/src/com/intellij/ide/util/MultiStateElementsChooser.java
// - platform/platform-api/src/com/intellij/ui/BooleanTableCellRenderer.java
// - platform/platform-api/src/com/intellij/ui/TableUtil.java (setupCheckboxColumn)

//! A list of elements to mark (`ElementsChooser`): a table with a check box and an element in each
//! row, those not marked greyed. Its one user is a popup that never has the focus, so what the
//! keyboard does to it (Space, Home, End, the speed search that filters it) isn't ported.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::ActiveTheme;
use crate::checkbox;
use crate::colored_text::{ColoredCell, Fragment};
use crate::current_theme::table;
use crate::java2d::RectOutline;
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
        let (shown, measured) = (elements.clone(), elements.clone());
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
            // The cells' renderers take the table's own selection colors, the focused ones.
            table.set_look(TableLook {
                header: false,
                row_height: Some(row_height(cx)),
                focusable: false,
                selection_focused: true,
                ..Default::default()
            });
            table.set_first_column_width(CHECK_COLUMN_WIDTH);
            table.set_multiple_selection();
            table.set_cell_width(move |row, column, window, cx| match measured.borrow().get(row) {
                Some(element) if column > 0 => element_cell(element, false, table::foreground(cx.theme()), cx).preferred_width(window, cx),
                _ => 0.,
            });
            table.set_row_count(count, cx);
            table
        });
        Self { elements, table }
    }

    /// Whether each element is marked, in their order (`getMarkedElements`).
    pub fn marks(&self) -> Vec<bool> {
        self.elements.borrow().iter().map(|element| element.marked).collect()
    }

    fn toggle(&mut self, row: usize, cx: &mut Context<Self>) {
        self.change(|index, marked| (index == row) != marked, cx);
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

impl Render for ElementsChooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `DarculaScrollPaneBorder`: `JBColor.border()` in a `drawRect` with the default stroke.
        let border = cx.theme().color_or("Borders.color", 0x2B2D30);
        div()
            .relative()
            .size_full()
            .child(div().size_full().p(px(1.)).child(self.table.clone()))
            .children(RectOutline::new(window.scale_factor()).elements(border))
    }
}
