// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/util/ui/table/JBListTable.java
// - platform/platform-impl/src/com/intellij/util/ui/table/JBTableRowEditor.java
// - platform/platform-impl/src/com/intellij/util/ui/table/JBListTableFocusTraversalPolicy.java
// - platform/platform-impl/src/com/intellij/util/ui/table/EditorTextFieldJBTableRowRenderer.java
// - platform/platform-impl/src/com/intellij/ui/EditorTextFieldCellRenderer.java

//! A table whose rows are texts that open into an editor with several fields, as the parameters in a dialog that changes a method do.
//! The row grows to the editor's height and shrinks back once the editing ends.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div, px,
};

use crate::list_selection::TableKey;
use crate::table::{ACTIONS, CellState, Enter, SelectNextRow, SelectPreviousRow, Table, TableColumn, TableEvent, TableLook};
use crate::tree::CellPainter;
use crate::{ActiveTheme as _, FontMetrics};

/// `RowResizeAnimator.ANIMATION_STEP_MILLIS`.
const ANIMATION_STEP: Duration = Duration::from_millis(15);
/// `RowResizeAnimator.RESIZE_AMOUNT_PER_STEP`.
const RESIZE_PER_STEP: f32 = 5.;
/// `JBTableRowEditor.createLabeledPanel`: the gap below the label (`BorderLayout.vgap`).
const LABEL_GAP: f32 = 2.;
/// `AbbreviatingRendererComponent.ABBREVIATION_SUFFIX`.
const ABBREVIATION: char = '\u{2026}';

/// The rows of a [`RowTable`].
pub trait RowTableModel: 'static {
    fn row_count(&self) -> usize;
    /// `getRowRenderer`: often [`code_row`].
    fn painter(&self, row: usize, state: &CellState, cx: &App) -> CellPainter;
    /// `getRowEditor`: what edits a row that is `width` wide. `pressed` is where a press in the row started it.
    fn editor(&self, row: usize, width: f32, pressed: Option<f32>, window: &mut Window, cx: &mut App) -> RowEditor;
    /// `isRowEditable`.
    fn is_editable(&self, _row: usize) -> bool {
        true
    }
    /// `isRowEmpty`: Escape removes such a row.
    fn is_empty(&self, _row: usize) -> bool {
        false
    }
    fn add_row(&mut self) {}
    fn remove_row(&mut self, _row: usize) {}
    fn exchange_rows(&mut self, _row: usize, _other: usize) {}
}

/// What edits a row (`JBTableRowEditor`).
pub struct RowEditor {
    pub view: AnyView,
    /// `getPreferredSize`.
    pub height: f32,
    /// `getFocusableComponents`: Tab goes from one to the next, and from the last to the first.
    pub focusable: Vec<FocusHandle>,
    /// `getPreferredFocusedComponent`, by its place among them.
    pub preferred: usize,
    /// `getValue`: gives the model what was entered.
    pub accept: Rc<dyn Fn(&mut App)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowTableEvent {
    /// The editing of a row ended, and the model has what was entered.
    Edited(usize),
    /// Escape removed a row.
    Removed(usize),
}

struct Editing {
    row: usize,
    editor: RowEditor,
    /// The focus of all in the editor.
    focus: FocusHandle,
    _focus_changes: Vec<Subscription>,
}

/// `RowAnimationState`.
struct RowAnimation {
    row: usize,
    target: f32,
    updated: std::time::Instant,
}

pub struct RowTable {
    model: Rc<RefCell<dyn RowTableModel>>,
    table: Entity<Table>,
    editing: Rc<RefCell<Option<Editing>>>,
    /// Which of an editor's components had the focus last, where the next editor's goes (`myLastFocusedEditorComponentIdx`).
    last_focused: Option<usize>,
    animations: Vec<RowAnimation>,
    is_animating: bool,
}

impl EventEmitter<RowTableEvent> for RowTable {}

impl RowTable {
    /// A table `width` wide by preference over the rows of `model`, each `row_height` high until it is edited.
    pub fn new(model: Rc<RefCell<dyn RowTableModel>>, width: f32, row_height: f32, cx: &mut Context<Self>) -> Self {
        let editing: Rc<RefCell<Option<Editing>>> = Default::default();
        let (shown, edited, rows) = (model.clone(), editing.clone(), model.borrow().row_count());
        let table = cx.new(|cx| {
            let renderer = move |row: usize, _: usize, state: CellState, _: &mut Window, cx: &mut App| {
                if let Some(editing) = edited.borrow().as_ref().filter(|editing| editing.row == row) {
                    return crate::tree::paint_once(render_editor(editing, cx));
                }
                let model = shown.borrow();
                if row < model.row_count() { model.painter(row, &state, cx) } else { crate::tree::paint_nothing() }
            };
            let mut table = Table::new(vec![TableColumn::new("", width)], renderer, cx);
            // `setTableHeader(null)`, `setShowGrid(false)`; the renderers take the table's selection color, which is the focused one's.
            table.set_look(TableLook {
                row_height: Some(row_height),
                header: false,
                grid: false,
                selection_focused: true,
                ..Default::default()
            });
            table.set_row_count(rows, cx);
            table
        });
        cx.subscribe(&table, |this, _, event: &TableEvent, cx| {
            if let TableEvent::RowsExchanged(row, other) = *event {
                this.model.borrow_mut().exchange_rows(row, other);
            }
            if let TableEvent::CellPressed(row, _, _, at) = *event {
                let this = cx.entity();
                cx.defer(move |cx| {
                    cx.with_window(this.entity_id(), |window, cx| this.update(cx, |this, cx| this.pressed(row, at, window, cx)));
                });
            }
            cx.notify();
        })
        .detach();
        Self { model, table, editing, last_focused: None, animations: Vec::new(), is_animating: false }
    }

    pub fn table(&self) -> &Entity<Table> {
        &self.table
    }

    /// The row that is edited.
    pub fn edited_row(&self) -> Option<usize> {
        self.editing.borrow().as_ref().map(|editing| editing.row)
    }

    /// Other rows, none of them selected.
    pub fn rows_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(false, window, cx);
        self.animations.clear();
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| table.set_row_count(rows, cx));
    }

    /// `editCellAt` by a press.
    fn pressed(&mut self, row: usize, at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.edited_row() == Some(row) || !self.table.read(cx).is_enabled() {
            return;
        }
        // `BasicTableUI.mouseDragged` selects nothing while a row is edited.
        self.table.update(cx, |table, _| table.stop_selecting());
        let x = f32::from(at.x - self.table.read(cx).cell_bounds(row, 0, cx).left());
        self.edit(row, Some(x), window, cx);
    }

    /// Edits a row, the one that was edited before keeping what was entered.
    pub fn edit(&mut self, row: usize, pressed: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, window, cx);
        let editor = {
            let model = self.model.borrow();
            if row >= model.row_count() || !model.is_editable(row) {
                return;
            }
            model.editor(row, self.table.read(cx).column_width(0), pressed, window, cx)
        };
        let component = self.last_focused.filter(|index| *index < editor.focusable.len()).unwrap_or(editor.preferred);
        if let Some(component) = editor.focusable.get(component) {
            window.focus(component, cx);
        }
        if editor.height > self.table.read(cx).height_of_row(row, cx) {
            self.resize(row, editor.height, cx);
        }
        let focus = cx.focus_handle().tab_stop(false);
        // As the editing ends by a press on another row, the table has the focus already.
        let components = editor.focusable.iter().enumerate();
        let mut focus_changes: Vec<_> = components
            .map(|(index, component)| cx.on_focus(component, window, move |this, _, _| this.last_focused = Some(index)))
            .collect();
        focus_changes.push(cx.on_focus_out(&focus, window, |this, _, window, cx| {
            // `MyCellEditorRemover`: another window's focus is a temporary loss, and the table's is none.
            if window.is_window_active() && !this.table.focus_handle(cx).is_focused(window) {
                this.stop(true, window, cx);
            }
        }));
        self.editing.replace(Some(Editing { row, editor, focus, _focus_changes: focus_changes }));
        self.table.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// `stopCellEditing`, or `cancelCellEditing`.
    pub fn stop(&mut self, commits: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else { return };
        // `saveFocusIndex`, and `JTable.removeEditor`, which takes the focus back.
        if let Some(focused) = editing.editor.focusable.iter().position(|focus| focus.is_focused(window)) {
            self.last_focused = Some(focused);
            window.focus(&self.table.focus_handle(cx), cx);
        }
        if commits {
            (editing.editor.accept)(cx);
            cx.emit(RowTableEvent::Edited(editing.row));
        }
        let height = self.table.read(cx).usual_row_height(cx);
        self.resize(editing.row, height, cx);
        self.table.update(cx, |table, cx| table.rows_updated(cx));
        cx.notify();
    }

    /// `RowResizeAnimator.resize`.
    fn resize(&mut self, row: usize, target: f32, cx: &mut Context<Self>) {
        self.animations.retain(|animation| animation.row != row);
        self.animations.push(RowAnimation { row, target, updated: cx.background_executor().now() });
        if std::mem::replace(&mut self.is_animating, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(ANIMATION_STEP).await;
                if !this.update(cx, |this, cx| this.animate(cx)).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    /// `doAnimationStep`: whether rows are still to grow or shrink.
    fn animate(&mut self, cx: &mut Context<Self>) -> bool {
        let (now, rows) = (cx.background_executor().now(), self.model.borrow().row_count());
        let animations = &mut self.animations;
        self.table.update(cx, |table, cx| {
            let usual = table.usual_row_height(cx);
            animations.retain_mut(|animation| {
                if animation.row >= rows {
                    return false;
                }
                let height = table.height_of_row(animation.row, cx);
                let steps = (now - animation.updated).as_secs_f32() / ANIMATION_STEP.as_secs_f32();
                let most = (RESIZE_PER_STEP * steps).floor();
                let left = animation.target - height;
                let next = if left.abs() <= most { animation.target } else { height + most.copysign(left) };
                animation.updated = now;
                table.set_row_height(animation.row, (next != usual).then_some(next), cx);
                next != animation.target
            });
            table.scroll_selection_to_visible(cx);
        });
        self.is_animating = !self.animations.is_empty();
        self.is_animating
    }

    /// `processKeyBinding` for a key that a table takes, by the name of its action: whether that is all it does.
    fn takes(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (is_editing, is_table) = (self.edited_row().is_some(), self.table.focus_handle(cx).is_focused(window));
        match action {
            "selectNextColumnCell" | "selectPreviousColumnCell" => {
                self.step_focus(action == "selectNextColumnCell", window, cx);
                true
            }
            "startEditing" => {
                match self.table.read(cx).selected().filter(|_| !is_editing) {
                    Some(row) => self.edit(row, None, window, cx),
                    None => self.stop(true, window, cx),
                }
                true
            }
            // Enter with Shift only ends the editing.
            "selectPreviousRowCell" => {
                self.accept(window, cx);
                true
            }
            "cancel" => {
                let row = self.table.read(cx).selected();
                let removed = row.filter(|row| self.model.borrow().is_empty(*row));
                self.stop(false, window, cx);
                if let Some(row) = removed {
                    self.remove(row, cx);
                }
                is_editing
            }
            "selectPreviousRow" | "selectNextRow" if is_editing => {
                let row = self.table.read(cx).selected();
                self.stop(true, window, cx);
                // The table goes to the other row, and then that one is edited.
                cx.defer_in(window, move |this, window, cx| {
                    let selected = this.table.read(cx).selected();
                    if let Some(next) = selected.filter(|_| selected != row) {
                        this.edit(next, None, window, cx);
                    }
                });
                false
            }
            _ => {
                if !is_table {
                    self.stop(true, window, cx);
                }
                false
            }
        }
    }

    /// Tab: to the next component of the editor, or out of the table.
    fn step_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.editing.borrow().as_ref().and_then(|editing| {
            let (components, count) = (&editing.editor.focusable, editing.editor.focusable.len());
            let step = if forward { 1 } else { count.checked_sub(1)? };
            let focused = components.iter().position(|focus| focus.is_focused(window))?;
            Some(components[(focused + step) % count].clone())
        });
        match next {
            Some(next) => window.focus(&next, cx),
            None if forward => window.focus_next(cx),
            None => window.focus_prev(cx),
        }
    }

    /// Enter in an editor: the editing ends, and the next row is selected.
    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.edited_row() else { return };
        self.stop(true, window, cx);
        if row + 1 < self.model.borrow().row_count() {
            self.table.update(cx, |table, cx| table.select(Some(row + 1), cx));
        }
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edited_row().is_some() {
            return self.accept(window, cx);
        }
        let selected = self.table.read(cx).selected();
        if let Some(row) = selected {
            self.edit(row, None, window, cx);
        }
    }

    /// `JTable.autoStartsEdit`: a letter edits the selected row, and goes to the component that gets the focus.
    fn typed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (keystroke, selected) = (event.keystroke.clone(), self.table.read(cx).selected());
        let modifiers = keystroke.modifiers;
        let is_typed = keystroke.key_char.as_ref().is_some_and(|text| !text.chars().any(char::is_control));
        if !is_typed || modifiers.platform || modifiers.control || modifiers.alt || !self.table.focus_handle(cx).is_focused(window) {
            return;
        }
        let Some(row) = selected.filter(|_| self.edited_row().is_none()) else { return };
        self.edit(row, None, window, cx);
        if self.edited_row().is_some() {
            cx.stop_propagation();
            // Once the editor is drawn, so that its component takes the text.
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |_, window, cx| {
                    window.defer(cx, move |window, cx| _ = window.dispatch_keystroke(keystroke, cx));
                });
            });
        }
    }

    /// The model's row goes, the row after it or the last one is selected.
    fn remove(&mut self, row: usize, cx: &mut Context<Self>) {
        self.model.borrow_mut().remove_row(row);
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.change_rows(rows, |at| if at == row { None } else { Some(at - usize::from(at > row)) }, cx);
            table.select(rows.checked_sub(1).map(|last| row.min(last)), cx);
        });
        cx.emit(RowTableEvent::Removed(row));
        cx.notify();
    }

    /// The Add button: a new row, which is edited from its first component on.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, window, cx);
        let before = self.model.borrow().row_count();
        self.last_focused = None;
        self.model.borrow_mut().add_row();
        let rows = self.model.borrow().row_count();
        self.table.update(cx, |table, cx| {
            table.append_rows(rows - before, cx);
            table.select(rows.checked_sub(1), cx);
        });
        if rows > before {
            self.edit(rows - 1, None, window, cx);
        }
    }

    /// The Remove button.
    pub fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(true, window, cx);
        let selected = self.table.read(cx).selected();
        if let Some(row) = selected {
            self.remove(row, cx);
            window.focus(&self.table.focus_handle(cx), cx);
        }
    }

    /// The Up and Down buttons (`TableToolbarDecorator.MoveRunnable`): a row that is edited goes on being so.
    pub fn move_selected(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let is_editing = self.edited_row().is_some();
        self.stop(true, window, cx);
        let (selected, rows) = (self.table.read(cx).selected(), self.model.borrow().row_count());
        let Some((row, to)) = selected.and_then(|row| Some((row, row.checked_add_signed(by).filter(|to| *to < rows)?))) else { return };
        self.model.borrow_mut().exchange_rows(row, to);
        self.table.update(cx, |table, cx| table.select(Some(to), cx));
        window.focus(&self.table.focus_handle(cx), cx);
        if is_editing {
            self.edit(to, None, window, cx);
        }
        cx.notify();
    }
}

/// `MyCellEditor.getTableCellEditorComponent`: the presses on it never reach the table (`MouseEventHandler.CONSUMER`).
fn render_editor(editing: &Editing, cx: &App) -> AnyElement {
    div()
        .size_full()
        .overflow_hidden()
        .bg(cx.theme().color_or("Panel.background", 0x191A1C))
        .track_focus(&editing.focus)
        .on_any_mouse_down(|_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(editing.editor.view.clone())
        .into_any_element()
}

impl Focusable for RowTable {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.focus_handle(cx)
    }
}

impl Render for RowTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The table's own keys, before the table has them. Those that a component of the editor takes don't get here.
        let named = |name: &'static str| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if this.takes(name, window, cx) {
                    cx.stop_propagation();
                }
            }
        };
        let (previous, next) = (named("selectPreviousRow"), named("selectNextRow"));
        div()
            .id("row-table")
            .size_full()
            .capture_action(cx.listener(move |this, _: &SelectPreviousRow, window, cx| previous(this, window, cx)))
            .capture_action(cx.listener(move |this, _: &SelectNextRow, window, cx| next(this, window, cx)))
            .capture_action(cx.listener(|this, key: &TableKey, window, cx| {
                if this.takes(&key.action, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, action: &crate::PerformAction, window, cx| {
                // The keymap's actions for tables are the focused table's alone.
                let is_table = this.table.focus_handle(cx).is_focused(window);
                if let Some((_, name)) = ACTIONS.iter().find(|(id, _)| is_table && action.id == *id)
                    && this.takes(name, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                this.enter(window, cx);
                cx.stop_propagation();
            }))
            .on_key_down(cx.listener(Self::typed))
            .child(self.table.clone())
    }
}

/// A row's text in the editor's font (`EditorTextFieldJBTableRowRenderer`), cut short with three dots where it is too long
/// (`AbbreviatingRendererComponent`).
pub fn code_row(text: impl Into<SharedString>, state: &CellState, cx: &App) -> CellPainter {
    let (text, width, color): (SharedString, _, _) = (text.into(), state.width, state.foreground);
    let theme = cx.theme();
    // `getTableCellRendererComponent`: the editor's font in the table's size.
    let (font, size) = (theme.editor_font(), theme.ui_font_size);
    let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
    let (_, ascent) = metrics.spaced_line(theme.line_spacing());
    let shown = abbreviated(&text, width, |letter| {
        let id = cx.text_system().resolve_font(&font);
        // `FontMetrics.charWidth`.
        cx.text_system().advance(id, size, letter).map_or(0., |advance| f32::from(advance.width).round())
    });
    Rc::new(move |_, _| {
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(ascent))
                    .h(metrics.line_height())
                    .line_height(metrics.line_height())
                    .font(font.clone())
                    .text_size(size)
                    .text_color(color)
                    .whitespace_nowrap()
                    .child(shown.clone()),
            )
            .into_any_element()
    })
}

/// How high a [`code_row`] is: a line of the editor's font in the table's size (`AbbreviatingRendererComponent.getPreferredSize`).
pub fn code_row_height(cx: &App) -> f32 {
    let theme = cx.theme();
    let font = theme.editor_font();
    let (height, _) = FontMetrics::new(&font.family, theme.ui_font_size, font.weight, cx).spaced_line(theme.line_spacing());
    let least = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
    // `JBTable.getRowHeight`.
    height.max(least.height) as f32
}

/// `AbbreviatingRendererComponent.appendAbbreviated`, for one line.
fn abbreviated(text: &SharedString, room: f32, width_of: impl Fn(char) -> f32) -> SharedString {
    if width_of('m') * text.chars().count() as f32 <= room {
        return text.clone();
    }
    let mut width = width_of(ABBREVIATION);
    for (index, letter) in text.char_indices() {
        width += width_of(letter);
        if width >= room {
            return format!("{}{ABBREVIATION}", &text[..index]).into();
        }
    }
    text.clone()
}

/// A component of a row's editor `width` wide with a small label above it (`JBTableRowEditor.createLabeledPanel`).
pub fn labeled(label: impl Into<SharedString>, component: impl IntoElement, width: f32, cx: &App) -> gpui::Div {
    let (size, metrics) = small_label(cx);
    let theme = cx.theme();
    let label = div().flex_none().relative().w_full().h(px(metrics.height as f32)).child(crate::form::text_at(
        label,
        0.,
        metrics.ascent,
        size,
        theme.color_or("Label.foreground", 0xDFE1E5),
        cx,
    ));
    div().flex_none().flex().flex_col().w(px(width)).gap(px(LABEL_GAP)).child(label).child(component)
}

/// How high [`labeled`] is with a component `height` high.
pub fn labeled_height(height: f32, cx: &App) -> f32 {
    small_label(cx).1.height as f32 + LABEL_GAP + height
}

/// `UIUtil.ComponentStyle.SMALL`.
fn small_label(cx: &App) -> (gpui::Pixels, FontMetrics) {
    let theme = cx.theme();
    let size = crate::fonts::small_font_size(theme.ui_font_size);
    (size, FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx))
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point, size};

    use super::*;
    use crate::text_field::TextField;

    /// Rows of two words, the first one of which can't be edited where it is "fixed".
    #[derive(Clone)]
    struct Words(Rc<RefCell<Vec<[String; 2]>>>, Rc<RefCell<Vec<Entity<TextField>>>>);

    struct Fields(Vec<Entity<TextField>>);

    impl Render for Fields {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().children(self.0.iter().map(|field| div().w(px(100.)).h(px(30.)).child(field.clone())))
        }
    }

    impl RowTableModel for Words {
        fn row_count(&self) -> usize {
            self.0.borrow().len()
        }

        fn painter(&self, row: usize, state: &CellState, cx: &App) -> CellPainter {
            code_row(self.0.borrow()[row].join(" "), state, cx)
        }

        fn editor(&self, row: usize, width: f32, pressed: Option<f32>, _: &mut Window, cx: &mut App) -> RowEditor {
            let fields: Vec<_> = self.0.borrow()[row].iter().map(|word| new_field(word, cx)).collect();
            self.1.replace(fields.clone());
            let (rows, entered) = (self.0.clone(), fields.clone());
            RowEditor {
                focusable: fields.iter().map(|field| field.focus_handle(cx)).collect(),
                view: cx.new(|_| Fields(fields)).into(),
                height: 60.,
                preferred: usize::from(pressed.is_some_and(|x| x >= width / 2.)),
                accept: Rc::new(move |cx| {
                    let words = entered.iter().map(|field| field.read(cx).text().to_owned()).collect::<Vec<_>>();
                    rows.borrow_mut()[row] = words.try_into().expect("two words");
                }),
            }
        }

        fn is_editable(&self, row: usize) -> bool {
            self.0.borrow()[row][0] != "fixed"
        }

        fn is_empty(&self, row: usize) -> bool {
            self.0.borrow()[row].iter().all(String::is_empty)
        }

        fn add_row(&mut self) {
            self.0.borrow_mut().push(Default::default());
        }

        fn remove_row(&mut self, row: usize) {
            self.0.borrow_mut().remove(row);
        }

        fn exchange_rows(&mut self, row: usize, other: usize) {
            self.0.borrow_mut().swap(row, other);
        }
    }

    fn new_field(text: &str, cx: &mut App) -> Entity<TextField> {
        cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(text, cx);
            field.move_to_end(cx);
            field
        })
    }

    const ROW: f32 = 20.;

    struct Shown {
        table: Entity<RowTable>,
        words: Words,
    }

    fn shown(cx: &mut TestAppContext) -> (Shown, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
            crate::text_field::bind_keys(cx);
        });
        let rows = [["a", "b"], ["c", "d"], ["", ""], ["fixed", ""], ["e", "f"]].map(|row| row.map(str::to_owned));
        let words = Words(Rc::new(RefCell::new(rows.to_vec())), Default::default());
        let model = Rc::new(RefCell::new(words.clone()));
        let (table, mut cx) = cx.add_window_view(|_, cx| RowTable::new(model, 200., ROW, cx));
        cx.simulate_resize(size(px(200.), px(200.)));
        cx.update(|window, cx| {
            window.activate_window();
            window.focus(&table.focus_handle(cx), cx);
        });
        cx.run_until_parked_with_frame();
        (Shown { table, words }, cx)
    }

    impl Shown {
        /// The selected row, the edited one and which of its fields has the focus.
        fn state(&self, cx: &mut VisualTestContext) -> (Option<usize>, Option<usize>, Option<usize>) {
            let fields = self.words.1.borrow().clone();
            let focused = cx.update(|window, cx| fields.iter().position(|field| field.focus_handle(cx).is_focused(window)));
            self.table.read_with(cx, |table, cx| (table.table.read(cx).selected(), table.edited_row(), focused))
        }

        fn heights(&self, cx: &VisualTestContext) -> Vec<f32> {
            self.table.read_with(cx, |table, cx| {
                let rows = table.table.read(cx);
                (0..rows.row_count()).map(|row| rows.height_of_row(row, cx)).collect()
            })
        }

        fn press(&self, x: f32, y: f32, cx: &mut VisualTestContext) {
            cx.simulate_click(point(px(x), px(y)), Modifiers::none());
            rest(cx);
        }

        fn keys(&self, keys: &str, cx: &mut VisualTestContext) -> (Option<usize>, Option<usize>, Option<usize>) {
            cx.simulate_keystrokes(keys);
            rest(cx);
            self.state(cx)
        }
    }

    /// Until the rows are as high as they are to be.
    fn rest(cx: &mut VisualTestContext) {
        for _ in 0..12 {
            cx.advance_clock(ANIMATION_STEP);
            cx.run_until_parked_with_frame();
        }
    }

    #[gpui::test]
    fn a_row_opens_and_closes(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        cx.simulate_click(point(px(20.), px(30.)), Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(shown.heights(cx)[1], ROW);
        let grown: Vec<f32> = (0..9)
            .map(|_| {
                cx.advance_clock(ANIMATION_STEP);
                cx.run_until_parked_with_frame();
                shown.heights(cx)[1]
            })
            .collect();
        assert_eq!(grown, [25., 30., 35., 40., 45., 50., 55., 60., 60.]);
        assert_eq!(shown.state(cx), (Some(1), Some(1), Some(0)));
        // The rows below are further down now. A press in the other half would go to the second field, but the first had the focus.
        shown.press(150., 130., cx);
        assert_eq!(shown.state(cx), (Some(4), Some(4), Some(0)));
        assert_eq!(shown.heights(cx), [ROW, ROW, ROW, ROW, 60.]);
        // A press in the editor is not the table's.
        shown.press(50., 135., cx);
        assert_eq!(shown.state(cx), (Some(4), Some(4), Some(0)));
        shown.press(50., 70., cx);
        assert_eq!(shown.state(cx), (Some(3), None, None), "a row that can't be edited");
        assert_eq!(shown.heights(cx), [ROW; 5]);
    }

    #[gpui::test]
    fn a_press_chooses_the_first_field(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        shown.press(150., 10., &mut cx);
        assert_eq!(shown.state(&mut cx), (Some(0), Some(0), Some(1)));
    }

    #[gpui::test]
    fn the_keys_go_from_row_to_row(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        assert_eq!(shown.keys("down enter", cx), (Some(0), Some(0), Some(0)));
        // Tab goes round in the editor.
        assert_eq!(shown.keys("tab", cx).2, Some(1));
        assert_eq!(shown.keys("tab", cx).2, Some(0));
        assert_eq!(shown.keys("shift-tab", cx).2, Some(1));
        cx.simulate_input("x");
        assert_eq!(shown.keys("enter", cx), (Some(1), None, None));
        assert_eq!(shown.words.0.borrow()[0], ["a", "bx"]);
        // The next one starts where the last one was left, and Escape gives up what is entered.
        assert_eq!(shown.keys("enter", cx), (Some(1), Some(1), Some(1)));
        cx.simulate_input("y");
        assert_eq!(shown.keys("escape", cx), (Some(1), None, None));
        assert_eq!(shown.words.0.borrow()[1], ["c", "d"]);
        // An empty row goes.
        assert_eq!(shown.keys("down enter", cx), (Some(2), Some(2), Some(1)));
        assert_eq!(shown.keys("escape", cx), (Some(2), None, None));
        assert_eq!(shown.heights(cx), [ROW; 4]);
        // A letter opens a row, and goes to its field.
        assert_eq!(shown.keys("up", cx), (Some(1), None, None));
        assert_eq!(shown.keys("z", cx), (Some(1), Some(1), Some(1)));
        assert_eq!(shown.keys("f2", cx), (Some(1), None, None));
        assert_eq!(shown.words.0.borrow()[1], ["c", "dz"]);
        // On macOS a field has the arrows up and down for itself.
        if cfg!(not(target_os = "macos")) {
            assert_eq!(shown.keys("enter up", cx), (Some(0), Some(0), Some(1)));
            assert_eq!(shown.keys("up", cx), (Some(0), None, None));
            shown.keys("down", cx);
        }
        // The row after the last is none.
        shown.table.update(cx, |table, cx| table.table.update(cx, |table, cx| table.select(Some(3), cx)));
        assert_eq!(shown.keys("enter enter", cx), (Some(3), None, None));
    }

    #[gpui::test]
    fn the_buttons_change_the_rows(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        assert_eq!(shown.keys("down enter tab", cx), (Some(0), Some(0), Some(1)));
        shown.table.update_in(cx, |table, window, cx| table.move_selected(1, window, cx));
        rest(cx);
        assert_eq!(shown.state(cx), (Some(1), Some(1), Some(1)));
        assert_eq!(shown.words.0.borrow()[..2], [["c", "d"], ["a", "b"]]);
        assert_eq!(shown.heights(cx), [ROW, 60., ROW, ROW, ROW]);
        // A new row starts with its first field.
        shown.table.update_in(cx, RowTable::add);
        rest(cx);
        assert_eq!(shown.state(cx), (Some(5), Some(5), Some(0)));
        assert_eq!(shown.heights(cx), [ROW, ROW, ROW, ROW, ROW, 60.]);
        shown.table.update_in(cx, RowTable::remove_selected);
        rest(cx);
        assert_eq!((shown.state(cx), shown.words.0.borrow().len()), ((Some(4), None, None), 5));
    }

    #[gpui::test]
    fn the_editing_ends_when_the_focus_goes(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(cx);
        let cx = &mut cx;
        shown.press(20., 10., cx);
        cx.simulate_input("x");
        // The table is no other place.
        cx.update(|window, cx| window.focus(&shown.table.focus_handle(cx), cx));
        rest(cx);
        assert_eq!(shown.state(cx), (Some(0), Some(0), None));
        let field = shown.words.1.borrow()[0].clone();
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        rest(cx);
        let other = cx.update(|window, cx| {
            let other = cx.focus_handle();
            window.focus(&other, cx);
            other
        });
        rest(cx);
        assert_eq!((shown.state(cx), shown.words.0.borrow()[0][0].clone()), ((Some(0), None, None), "ax".to_owned()));
        assert!(cx.update(|window, _| other.is_focused(window)));
    }

    #[test]
    fn a_long_text_is_cut_short() {
        // As in the reference: 400 pixels for letters 8 wide.
        let text = " boolean a_name_too_long_for_the_row // Default value: false".into();
        assert_eq!(abbreviated(&text, 400., |_| 8.), " boolean a_name_too_long_for_the_row // Default \u{2026}");
        assert_eq!(abbreviated(&text, 480., |_| 8.), text);
    }
}
