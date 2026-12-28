// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-api/src/com/intellij/ui/OrderPanel.java.

//! A table of entries to tick (`OrderPanel`): a check box and the entry in each row. Space ticks the selected ones, or clears them if all
//! are ticked, unless one of them can't be changed.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString, Window};

use crate::ActiveTheme as _;
use crate::editable_table::{CellKind, EditableModel, EditableTable};
use crate::elements_chooser::CHECK_COLUMN_WIDTH;
use crate::popup_menu::ActionTexts;
use crate::table::{CellState, TableColumn, TableLook};
use crate::text_metrics::java_string_width;
use crate::tree::CellPainter;

/// The column with the check boxes.
const BOXES: usize = 0;
/// What the column's name gets more than its text and a blank at each side. The header's insets need more than that.
const NAME_ROOM: f32 = 4.;

#[derive(Clone, Debug, PartialEq)]
pub struct OrderEntry {
    pub text: SharedString,
    pub is_checked: bool,
    /// Whether it can be ticked and cleared (`isCheckable`).
    pub is_checkable: bool,
}

impl OrderEntry {
    pub fn new(text: impl Into<SharedString>, is_checked: bool) -> Self {
        Self { text: text.into(), is_checked, is_checkable: true }
    }
}

/// An entry was ticked or cleared (`setChecked`).
pub struct EntryChecked(pub usize, pub bool);

/// Paints an entry in a cell this high, and its width.
type Painter = Rc<dyn Fn(usize, &CellState, f32, &App) -> CellPainter>;
type Measure = Rc<dyn Fn(usize, &Window, &App) -> f32>;

struct Entries {
    entries: Vec<OrderEntry>,
    /// What was ticked and cleared since the owner was told last.
    changes: Vec<(usize, bool)>,
    renderer: Option<(Painter, Measure)>,
}

impl EditableModel for Entries {
    fn row_count(&self) -> usize {
        self.entries.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        if column == BOXES { CellKind::CheckBox } else { CellKind::Text }
    }

    fn text(&self, row: usize, _: usize) -> String {
        self.entries.get(row).map(|entry| entry.text.to_string()).unwrap_or_default()
    }

    fn set_text(&mut self, _: usize, _: usize, _: String) {}

    fn is_checked(&self, row: usize, _: usize) -> bool {
        self.entries.get(row).is_some_and(|entry| entry.is_checked)
    }

    fn set_checked(&mut self, row: usize, _: usize, checked: bool) {
        if let Some(entry) = self.entries.get_mut(row) {
            entry.is_checked = checked;
            self.changes.push((row, checked));
        }
    }

    fn is_editable(&self, row: usize, column: usize) -> bool {
        column == BOXES && self.entries.get(row).is_some_and(|entry| entry.is_checkable)
    }

    fn painter(&self, row: usize, column: usize, state: &CellState, height: f32, cx: &App) -> Option<CellPainter> {
        let (paint, _) = self.renderer.as_ref().filter(|_| column != BOXES)?;
        Some(crate::table::framed_cell(paint(row, state, height, cx), state.has_focus))
    }

    fn width(&self, row: usize, column: usize, window: &Window, cx: &App) -> Option<f32> {
        let (_, measure) = self.renderer.as_ref().filter(|_| column != BOXES)?;
        Some(measure(row, window, cx))
    }
}

pub struct OrderPanel {
    entries: Rc<RefCell<Entries>>,
    table: Entity<EditableTable>,
}

impl EventEmitter<EntryChecked> for OrderPanel {}

impl Focusable for OrderPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl OrderPanel {
    /// Without a header.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_columns(None, CHECK_COLUMN_WIDTH, cx)
    }

    /// With a header that has a name over the check boxes: "Export" for none.
    pub fn with_header(name: Option<SharedString>, window: &Window, cx: &mut Context<Self>) -> Self {
        let export = || ActionTexts::message("messages.UIBundle", "order.entries.panel.export.column.name", &[], cx);
        let name = name.or_else(export).unwrap_or_else(|| "Export".into());
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = f32::from(java_string_width(&format!(" {name} "), &font, theme.ui_font_size, window)) + NAME_ROOM;
        Self::with_columns(Some(name), width, cx)
    }

    fn with_columns(name: Option<SharedString>, width: f32, cx: &mut Context<Self>) -> Self {
        let entries = Rc::new(RefCell::new(Entries { entries: Vec::new(), changes: Vec::new(), renderer: None }));
        let row_height = EditableTable::box_row_height(cx);
        let look = TableLook { header: name.is_some(), row_height: Some(row_height), selection_focused: true, ..Default::default() };
        let boxes = TableColumn::new(name.unwrap_or_default(), width).limits(width, width);
        let model = entries.clone();
        let table = cx.new(|cx| {
            let mut table = EditableTable::with_look(vec![boxes, TableColumn::new("", 0.)], model, look, cx);
            table.set_multiple_selection(cx);
            table.set_space_ticks(BOXES);
            table
        });
        cx.observe(&table, |this, _, cx| {
            let changes = std::mem::take(&mut this.entries.borrow_mut().changes);
            changes.into_iter().for_each(|(row, checked)| cx.emit(EntryChecked(row, checked)));
        })
        .detach();
        Self { entries, table }
    }

    /// Paints the entries with something else than their texts, and tells their widths (`setDefaultRenderer`).
    pub fn set_renderer(
        &mut self,
        paint: impl Fn(usize, &CellState, f32, &App) -> CellPainter + 'static,
        width: impl Fn(usize, &Window, &App) -> f32 + 'static,
        cx: &mut Context<Self>,
    ) {
        self.entries.borrow_mut().renderer = Some((Rc::new(paint), Rc::new(width)));
        cx.notify();
    }

    pub fn table(&self) -> &Entity<EditableTable> {
        &self.table
    }

    pub fn entries(&self) -> Vec<OrderEntry> {
        self.entries.borrow().entries.clone()
    }

    /// `addAll`.
    pub fn add_all(&mut self, entries: impl IntoIterator<Item = OrderEntry>, cx: &mut Context<Self>) {
        let selected = self.table.read(cx).table().read(cx).selected_rows();
        self.entries.borrow_mut().entries.extend(entries);
        self.table.update(cx, |table, cx| table.rows_changed_to(&selected, cx));
    }

    /// Removes an entry. Those selected stay so.
    pub fn remove(&mut self, row: usize, cx: &mut Context<Self>) {
        if row >= self.entries.borrow().entries.len() {
            return;
        }
        let selected = self.table.read(cx).table().read(cx).selected_rows();
        let selected: Vec<usize> = selected.into_iter().filter(|it| *it != row).map(|it| if it > row { it - 1 } else { it }).collect();
        self.entries.borrow_mut().entries.remove(row);
        self.table.update(cx, |table, cx| table.rows_changed_to(&selected, cx));
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.entries.borrow_mut().entries.clear();
        self.table.update(cx, |table, cx| table.rows_changed(cx));
    }
}

impl Render for OrderPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::scrollbar::pane_border(self.table.clone(), window, cx)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, point, px, size};

    use super::*;

    #[gpui::test]
    fn space_ticks_the_selected_entries(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let (panel, mut cx) = cx.add_window_view(|_, cx| {
            let mut panel = OrderPanel::new(cx);
            let entry = |(text, checked): (&'static str, bool)| OrderEntry { is_checkable: text != "c", ..OrderEntry::new(text, checked) };
            panel.add_all([("a", false), ("b", true), ("c", false), ("d", true)].map(entry), cx);
            panel
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(300.), px(140.)));
        cx.run_until_parked_with_frame();
        let told: Rc<RefCell<Vec<(usize, bool)>>> = Rc::default();
        let heard = told.clone();
        cx.update(|_, cx| cx.subscribe(&panel, move |_, EntryChecked(row, checked), _| heard.borrow_mut().push((*row, *checked))).detach());
        let ticked = |cx: &mut gpui::VisualTestContext| -> Vec<bool> {
            panel.read_with(cx, |panel, _| panel.entries().iter().map(|entry| entry.is_checked).collect())
        };
        let row = |row: f32, x: f32| point(px(x), px(1. + 28. * row + 14.));
        cx.simulate_click(row(0., 100.), Modifiers::default());
        cx.simulate_click(row(1., 100.), Modifiers::shift());
        // Not both are ticked: they get it, then none has it.
        cx.simulate_keystrokes("space");
        assert_eq!(ticked(cx), [true, true, false, true]);
        cx.simulate_keystrokes("space");
        assert_eq!(ticked(cx), [false, false, false, true]);
        assert_eq!(told.take(), [(0, true), (1, true), (0, false), (1, false)]);
        // One of them can't be ticked, so none is, nor by a click on its box.
        cx.simulate_click(row(3., 100.), Modifiers::shift());
        cx.simulate_keystrokes("space");
        cx.simulate_click(row(2., 14.), Modifiers::default());
        assert_eq!(ticked(cx), [false, false, false, true]);
        cx.simulate_click(row(3., 14.), Modifiers::default());
        assert_eq!(told.take(), [(3, false)]);
        panel.update(cx, |panel, cx| panel.remove(0, cx));
        cx.run_until_parked_with_frame();
        assert_eq!(panel.read_with(cx, |panel, cx| panel.table.read(cx).table().read(cx).selected_rows()), [2]);
    }
}
