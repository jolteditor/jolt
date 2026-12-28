// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/ComboBoxTableRenderer.java
// - platform/platform-api/src/com/intellij/openapi/ui/cellvalidators/ValidatingTableCellRendererWrapper.java
// - platform/platform-api/src/com/intellij/ui/components/editors/JBComboBoxTableCellEditorComponent.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaTextFieldUI.java (getMinimumHeight)

//! How an [`EditableTable`](super::EditableTable) draws its cells: texts, those with an icon for what is wrong with them, and those with
//! an arrow that open a list.

use std::rc::Rc;

use gpui::{App, AppContext as _, Bounds, Context, Hsla, IntoElement as _, ParentElement as _, Pixels, SharedString, Styled as _};
use gpui::{Subscription, Window, div, point, px};

use crate::combo_box_label::ComboBoxLabel;
use crate::form::text_at;
use crate::list_popup::{EMPTY_ICON, ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupWindow};
use crate::table::{CELL_INSET, framed_cell};
use crate::text_metrics::{centered, clip_string, java_string_width};
use crate::tree::CellPainter;
use crate::{ActiveTheme as _, FontMetrics};

/// `Table.cellNoFocusBorder`'s top and bottom, whose sides are [`CELL_INSET`].
pub(super) const CELL_INSET_Y: f32 = 2.;
/// `AllIcons.Actions.Checked`.
const CHECKED: &str = "expui/actions/checked.svg";
/// The size of `AllIcons.General.ArrowDown`, `BalloonError` and `BalloonWarning`, and of a value's icon.
const ICON: f32 = 16.;
/// `JLabel.getIconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;
/// `ComboBoxTableRenderer.addIconSize`.
const ARROW_GAP: f32 = 2.;
/// `ValidatingTableCellRendererWrapper.iconBorder`.
const VALIDATION_ICON_INSET: f32 = 3.;
/// `DarculaUIUtil.COMPACT_HEIGHT`.
const COMPACT_HEIGHT: f32 = 20.;

/// One of the values that a cell's list offers.
#[derive(Clone, Debug)]
pub struct CellValue {
    /// `getTextFor`, which is also the cell's text once it is chosen.
    pub text: SharedString,
    /// `getIconFor`.
    pub icon: Option<SharedString>,
    /// `getSeparatorAbove`: a separator's caption, empty for a line alone.
    pub separator_above: Option<SharedString>,
}

impl CellValue {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), icon: None, separator_above: None }
    }

    pub fn icon(self, icon: impl Into<SharedString>) -> Self {
        Self { icon: Some(icon.into()), ..self }
    }

    pub fn separated(self, caption: impl Into<SharedString>) -> Self {
        Self { separator_above: Some(caption.into()), ..self }
    }
}

/// How a cell that opens a list shows its value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CellLook {
    /// With its icon and an arrow (`ComboBoxTableRenderer`).
    #[default]
    Arrow,
    /// A [`ComboBoxLabel`].
    Label,
    /// As the texts of other columns.
    Text,
}

/// Where the list of a cell opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListPlace {
    /// Below the cell, without the focus (`ComboBoxTableRenderer`).
    #[default]
    Below,
    /// Over the cell, which is empty meanwhile (`JBComboBoxTableCellEditorComponent`). It has the focus, and a tick at the cell's value.
    Over {
        /// At least as wide as the cell (`setWide`).
        is_wide: bool,
    },
}

/// The values of a column whose cells open a list of them (`ComboBoxTableRenderer`, `JBComboBoxTableCellEditorComponent`).
#[derive(Clone, Debug)]
pub struct CellList {
    pub values: Vec<CellValue>,
    /// `withClickCount`: how many clicks open the list.
    pub click_count: usize,
    /// `getPreferredSizeMaxValues`: how many of the values the cell would like to have the room for.
    pub measured_values: usize,
    pub look: CellLook,
    pub place: ListPlace,
}

impl CellList {
    pub fn new(values: impl IntoIterator<Item = CellValue>) -> Self {
        let (look, place) = Default::default();
        Self { values: values.into_iter().collect(), click_count: 2, measured_values: usize::MAX, look, place }
    }

    /// A list that one click opens over the cell (`JBComboBoxTableCellEditorComponent`).
    pub fn over_cell(values: impl IntoIterator<Item = CellValue>, look: CellLook) -> Self {
        Self { click_count: 1, look, place: ListPlace::Over { is_wide: false }, ..Self::new(values) }
    }

    /// `setWide`: the list over the cell is at least as wide as it.
    pub fn as_wide_as_cell(self) -> Self {
        Self { place: ListPlace::Over { is_wide: true }, ..self }
    }

    pub fn with_click_count(self, click_count: usize) -> Self {
        Self { click_count, ..self }
    }

    pub fn with_measured_values(self, measured_values: usize) -> Self {
        Self { measured_values, ..self }
    }

    fn icon_of(&self, text: &str) -> Option<SharedString> {
        self.values.iter().find(|value| *value.text == *text)?.icon.clone()
    }

    /// `getPreferredSize`'s width of a cell with `text`.
    pub(super) fn preferred_width(&self, text: &str, window: &Window, cx: &App) -> f32 {
        if self.look == CellLook::Label {
            return ComboBoxLabel::size(text, window, cx).width;
        }
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &SharedString, icon: bool| {
            let text = f32::from(java_string_width(text, &font, theme.ui_font_size, window));
            text + if icon { ICON + ICON_TEXT_GAP } else { 0. }
        };
        let own = width(&text.to_owned().into(), self.icon_of(text).is_some());
        let measured = self.values.iter().take(self.measured_values).map(|value| width(&value.text, value.icon.is_some()));
        measured.fold(own, f32::max) + 2. * CELL_INSET + ICON + ARROW_GAP
    }

    /// The cell with `text`, on the selection's color `background`.
    pub(super) fn cell(&self, text: String, height: f32, color: Hsla, background: Option<Hsla>, has_focus: bool) -> CellPainter {
        if self.look == CellLook::Label {
            let text = SharedString::from(text);
            return Rc::new(move |_, cx| ComboBoxLabel::new(text.clone()).color(color).element(cx).into_any_element());
        }
        let icon = self.icon_of(&text);
        let cell: CellPainter = Rc::new(move |_, cx| {
            let theme = cx.theme();
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
            let baseline = metrics.label_baseline(0, height as i32);
            let font = crate::fonts::ui_font(&theme.ui_font_family);
            let (text, size, icon) = (text.clone(), theme.ui_font_size, icon.clone());
            let label = crate::size_aware(move |area, window: &mut Window, cx: &mut App| {
                let left = CELL_INSET + if icon.is_some() { ICON + ICON_TEXT_GAP } else { 0. };
                let width = f32::from(area.width);
                let shown = clip_string(&text, width - left - CELL_INSET, &font, size, window);
                let view = height - 2. * CELL_INSET_Y;
                // `SwingUtilities.layoutCompoundLabel`: the icon in the middle of the text, and both in that of the cell.
                let tall = ICON.max(metrics.height as f32);
                let icon_y = CELL_INSET_Y + centered(view, tall) + centered(tall, ICON);
                let icon = icon.map(|icon| div().absolute().left(px(CELL_INSET)).top(px(icon_y)).child(crate::icon(icon)));
                // `paintComponent`.
                let arrow = (!text.is_empty()).then(|| {
                    let y = CELL_INSET_Y + ((view - ICON) / 2.).trunc();
                    let arrow = crate::icon("expui/general/chevronDown.svg");
                    div().absolute().left(px(width - CELL_INSET - ICON)).top(px(y)).child(arrow)
                });
                let label = text_at(shown, left, baseline, size, color, cx);
                div().relative().size_full().children(icon).child(label).children(arrow).into_any_element()
            });
            let cell = div().relative().size_full().child(label);
            match background {
                Some(background) => cell.bg(background).into_any_element(),
                None => cell.into_any_element(),
            }
        });
        framed_cell(cell, has_focus)
    }

    /// The list for a cell with `text` that is this wide. Its items' ids are their places. It leaves out the values that aren't
    /// `applicable`.
    fn popup(&self, text: &str, width: f32, applicable: impl Fn(&str) -> bool, cx: &mut App) -> gpui::Entity<ListPopup> {
        if let ListPlace::Over { is_wide } = self.place {
            let values = self.values.iter().enumerate().filter(|(_, value)| applicable(&value.text));
            let items = values.map(|(index, value)| {
                let item = ListItem::new(index.to_string(), value.text.clone());
                ListEntry::Item(item.icon(if *value.text == *text { CHECKED } else { EMPTY_ICON }))
            });
            let min_width = if is_wide { width } else { 0. };
            let style = ListStyle { chooser: true, combo_box: true, min_width, ..Default::default() };
            let entries = items.collect();
            return cx.new(|cx| ListPopup::new(None, entries, cx).with_style(style));
        }
        let mut entries = Vec::new();
        for (index, value) in self.values.iter().enumerate().filter(|(_, value)| applicable(&value.text)) {
            match &value.separator_above {
                Some(caption) if caption.is_empty() => entries.push(ListEntry::Separator),
                Some(caption) => entries.push(ListEntry::Header(caption.clone())),
                None => {}
            }
            let item = ListItem::new(index.to_string(), value.text.clone());
            entries.push(ListEntry::Item(match &value.icon {
                Some(icon) => item.icon(icon.clone()),
                None => item,
            }));
        }
        let selected = self.values.iter().position(|value| *value.text == *text);
        cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_speed_search();
            if let Some(selected) = selected {
                popup.select_initially(&selected.to_string(), cx);
            }
            popup
        })
    }
}

/// The open list of a cell that is edited.
pub(super) struct OpenList {
    popup: gpui::Entity<ListPopup>,
    window: PopupWindow,
    pub(super) place: ListPlace,
    _left: Option<Subscription>,
    _removed: Subscription,
}

impl OpenList {
    /// `showPopup`: shows the list of the cell at `cell` in the window. `closed` hears that it closed and what was
    /// chosen, `leave` that the window lost the focus.
    pub(super) fn show<T: 'static>(
        list: &CellList,
        text: &str,
        applicable: impl Fn(&str) -> bool,
        cell: Bounds<Pixels>,
        closed: impl FnOnce(&mut T, gpui::EntityId, Option<SharedString>, &mut Window, &mut Context<T>) + 'static,
        leave: impl Fn(&mut T, &mut Context<T>) + Copy + 'static,
        shown: impl Fn(&T) -> Option<gpui::AnyWindowHandle> + Copy + 'static,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let popup = list.popup(text, cell.size.width.into(), applicable, cx);
        let values: Vec<_> = list.values.iter().map(|value| value.text.clone()).collect();
        let (this, own, id) = (cx.weak_entity(), window.window_handle(), popup.entity_id());
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            let chosen = chosen.and_then(|index| values.get(index.parse::<usize>().ok()?).cloned());
            // Deferred: the table itself may be closing it.
            cx.defer(move |cx| {
                own.update(cx, |_, window, cx| this.update(cx, |this, cx| closed(this, id, chosen, window, cx))).ok();
            });
        };
        let origin = window.bounds().origin + cell.origin;
        let (shown_window, left) = if list.place == ListPlace::Below {
            let below = origin + point(px(0.), cell.size.height);
            let shown_window = PopupWindow::open_unfocused(popup.clone(), below, window, on_close, cx);
            let is_shown = move |this: &T, cx: &mut App| cx.active_window().is_some_and(|active| shown(this) == Some(active));
            (shown_window, Some(crate::popup_window::close_unless_focused(window, cx, is_shown, leave)))
        } else {
            (PopupWindow::open_popup(popup.clone(), origin, window, on_close, cx), None)
        };
        let closing = popup.downgrade();
        let removed = cx.on_release(move |_, cx| {
            closing.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed)).ok();
        });
        Self { popup, window: shown_window, place: list.place, _left: left, _removed: removed }
    }

    pub(super) fn id(&self) -> gpui::EntityId {
        self.popup.entity_id()
    }

    pub(super) fn window(&self) -> Option<gpui::AnyWindowHandle> {
        self.window.window()
    }

    /// `hidePopup`.
    pub(super) fn close(self, cx: &mut App) {
        self.window.close(cx);
    }
}

/// The top and bottom insets of the border a check box's cell has with the focus (`Table.focusCellHighlightBorder`), each system's.
pub(super) const BOX_FOCUS_INSET: f32 = 2.;

/// The border of a check box's cell with the focus (`JTable.BooleanRenderer`): the theme's. On macOS Java's look and feel puts a line of
/// its own in its place once a window with a table gains or loses the focus: the system's color for cells, the light appearance's in
/// dark themes too.
pub(super) fn box_focus_frame(cx: &App) -> gpui::Div {
    let (width, color) = if cfg!(target_os = "macos") {
        (BOX_FOCUS_INSET, gpui::rgb(0xB3CDFF).into())
    } else {
        (1., crate::current_theme::table::focused_cell_border(cx.theme()))
    };
    div().absolute().inset_0().border(px(width)).border_color(color)
}

/// `DefaultTableCellRenderer`'s label.
pub(super) fn text_cell(text: String, height: f32, color: Hsla) -> CellPainter {
    Rc::new(move |_, cx| {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let baseline = metrics.label_baseline(0, height as i32);
        let (text, size) = (text.clone(), theme.ui_font_size);
        let label = crate::size_aware(move |area, window: &mut Window, cx: &mut App| {
            let shown = clip_string(&text, f32::from(area.width) - 2. * CELL_INSET, &font, size, window);
            text_at(shown, CELL_INSET, baseline, size, color, cx).into_any_element()
        });
        div().relative().size_full().child(label).into_any_element()
    })
}

/// The icon for what is wrong with a cell, or only a warning.
pub(super) fn validation_icon(warning: bool) -> &'static str {
    // `AllIcons.General.BalloonWarning` and `BalloonError`.
    if warning { "expui/status/warning.svg" } else { "expui/status/error.svg" }
}

/// The room that the icon of a cell with something wrong takes from its content.
pub(super) const VALIDATION_ROOM: f32 = ICON + VALIDATION_ICON_INSET;

/// `ValidatingTableCellRendererWrapper`: a cell `height` high with an icon after its content.
pub(super) fn validated_cell(cell: CellPainter, warning: bool, height: f32) -> CellPainter {
    Rc::new(move |window, cx| {
        let y = CELL_INSET_Y + centered(height - 2. * CELL_INSET_Y, ICON);
        let icon = div().absolute().right(px(CELL_INSET + VALIDATION_ICON_INSET)).top(px(y));
        let content = div().absolute().left_0().top_0().right(px(VALIDATION_ROOM)).h_full().child(cell(window, cx));
        div().relative().size_full().child(content).child(icon.child(crate::icon(validation_icon(warning)))).into_any_element()
    })
}

/// The rows' height with the grid's line where the cells are as tall as the text field that edits them (`bindToEditorSize`): a compact
/// field's with its border (`DarculaTextBorder.getBorderInsets`).
pub(super) fn editor_height() -> f32 {
    COMPACT_HEIGHT + 2. * super::EDITOR_BORDER
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Entity, Focusable, Modifiers, MouseButton, Point, TestAppContext, VisualTestContext, size};

    use super::super::{CellCombo, CellEditor, CellKind, EditableModel, EditableTable, Wrong};
    use super::*;
    use crate::table::TableColumn;

    /// Names that need a text without a blank, each with a letter to choose.
    struct Rows(Vec<[String; 2]>, Box<dyn Fn() -> CellKind>);

    impl EditableModel for Rows {
        fn row_count(&self) -> usize {
            self.0.len()
        }

        fn kind(&self, column: usize) -> CellKind {
            if column == 0 { CellKind::Text } else { (self.1)() }
        }

        fn text(&self, row: usize, column: usize) -> String {
            self.0[row][column].clone()
        }

        fn set_text(&mut self, row: usize, column: usize, text: String) {
            self.0[row][column] = text;
        }

        fn validate(&self, _: usize, _: usize, text: &str) -> Option<Wrong> {
            text.contains(' ').then(|| ("A blank".to_owned(), true))
        }

        fn is_applicable(&self, row: usize, _: usize, value: &str) -> bool {
            row != 2 || value != "A"
        }
    }

    struct Shown {
        table: Entity<EditableTable>,
        rows: Rc<RefCell<Rows>>,
    }

    fn letters() -> [CellValue; 3] {
        ["A", "B", "C"].map(CellValue::new)
    }

    fn shown(clicks: usize, cx: &mut TestAppContext) -> (Shown, VisualTestContext) {
        shown_with(CellList::new(letters()).with_click_count(clicks), cx)
    }

    fn shown_with(list: CellList, cx: &mut TestAppContext) -> (Shown, VisualTestContext) {
        let list = Rc::new(list);
        shown_as(move || CellKind::List(list.clone()), cx)
    }

    fn shown_as(kind: impl Fn() -> CellKind + 'static, cx: &mut TestAppContext) -> (Shown, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
            crate::combo_box::bind_keys(cx);
            crate::text_field::bind_keys(cx);
        });
        let texts = [["one", "A"], ["t wo", "B"], ["thr ee", "C"]].map(|row| row.map(str::to_owned));
        let rows = Rc::new(RefCell::new(Rows(texts.to_vec(), Box::new(kind))));
        let model = rows.clone();
        let (table, mut cx) = cx.add_window_view(|_, cx| {
            let columns = ["Name", "Letter"].map(|name| TableColumn::new(name, 100.)).to_vec();
            EditableTable::new(columns, model, EditableTable::editor_row_height(cx), cx)
        });
        cx.simulate_resize(size(px(200.), px(200.)));
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked_with_frame();
        (Shown { table, rows }, cx)
    }

    impl Shown {
        fn bounds(&self, row: usize, column: usize, cx: &VisualTestContext) -> Bounds<Pixels> {
            self.table.read_with(cx, |table, cx| table.table.read(cx).cell_bounds(row, column, cx))
        }

        fn click(&self, row: usize, column: usize, cx: &mut VisualTestContext) {
            cx.simulate_click(self.bounds(row, column, cx).center(), Modifiers::none());
            cx.run_until_parked_with_frame();
        }

        /// The cell that is edited, and whether its list is open.
        fn edited(&self, cx: &VisualTestContext) -> Option<(usize, usize, bool)> {
            self.table.read_with(cx, |table, _| {
                let is_open = table.open_list(|list| Some(list.window.is_open())).unwrap_or(false);
                table.editing.borrow().as_ref().map(|editing| (editing.row, editing.column, is_open))
            })
        }

        fn list(&self, cx: &VisualTestContext) -> Entity<ListPopup> {
            self.table.read_with(cx, |table, _| table.open_list(|list| Some(list.popup.clone()))).expect("a list")
        }

        fn selected(&self, cx: &VisualTestContext) -> Option<usize> {
            self.table.read_with(cx, |table, cx| table.table.read(cx).selected())
        }
    }

    #[gpui::test]
    fn a_cell_opens_its_list(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(1, cx);
        let cx = &mut cx;
        shown.click(1, 1, cx);
        assert_eq!((shown.edited(cx), shown.selected(cx)), (Some((1, 1, true)), Some(1)));
        assert_eq!(shown.list(cx).read_with(cx, |list, _| list.selected_id()), Some("1".into()));
        // Another press there only closes it, and the next opens it again.
        shown.click(1, 1, cx);
        assert_eq!(shown.edited(cx), None);
        shown.click(1, 1, cx);
        assert_eq!(shown.edited(cx), Some((1, 1, true)));
        shown.list(cx).update(cx, |_, cx| cx.emit(ListPopupEvent::Chosen("2".into())));
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.rows.borrow().text(1, 1)), (None, "C".to_owned()));
        // A press elsewhere closes it and goes on.
        shown.click(1, 1, cx);
        shown.click(0, 0, cx);
        assert_eq!((shown.edited(cx), shown.selected(cx)), (Some((0, 0, false)), Some(0)));
        shown.click(2, 1, cx);
        assert_eq!(shown.edited(cx), Some((2, 1, true)));
        shown.list(cx).update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.rows.borrow().text(2, 1)), (None, "C".to_owned()));
    }

    #[gpui::test]
    fn a_list_opens_over_its_cell(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown_with(CellList::over_cell(letters(), CellLook::Label).as_wide_as_cell(), cx);
        let cx = &mut cx;
        shown.click(1, 1, cx);
        assert_eq!((shown.edited(cx), shown.selected(cx)), (Some((1, 1, true)), Some(1)));
        // The first value is selected, whatever the cell has.
        let list = shown.list(cx);
        assert_eq!(list.read_with(cx, |list, _| list.selected_id()), Some("0".into()));
        let at = list.read_with(cx, |list, _| list.screen_bounds()).expect("shown");
        let (frame, cell) = (cx.update(|window, _| window.bounds().origin), shown.bounds(1, 1, cx));
        // Its rows start at the cell, after the border where the list draws one.
        let origin = cx.update(|_, cx| crate::popup_window::shown_at(cell.origin, crate::popup_window::default_content_border(cx)));
        assert_eq!((at.origin - frame, at.size.width >= cell.size.width), (origin, true));
        list.update(cx, |_, cx| cx.emit(ListPopupEvent::Chosen("2".into())));
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.rows.borrow().text(1, 1)), (None, "C".to_owned()));
        // A press on the cell beside the list closes it and opens it again.
        shown.click(1, 1, cx);
        let list = shown.list(cx).entity_id();
        shown.click(1, 1, cx);
        assert_eq!(shown.edited(cx), Some((1, 1, true)));
        assert_ne!(shown.list(cx).entity_id(), list);
        shown.list(cx).update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.rows.borrow().text(1, 1)), (None, "C".to_owned()));
    }

    #[gpui::test]
    fn the_keys_stay_the_tables_while_a_list_is_open(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(2, cx);
        let cx = &mut cx;
        shown.click(1, 1, cx);
        assert_eq!((shown.edited(cx), shown.selected(cx)), (None, Some(1)), "one click is not enough");
        cx.simulate_keystrokes("f2");
        cx.run_until_parked_with_frame();
        assert_eq!(shown.edited(cx), Some((1, 1, true)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.selected(cx)), (None, Some(1)));
        cx.simulate_keystrokes("f2");
        cx.run_until_parked_with_frame();
        cx.simulate_keystrokes("down");
        cx.run_until_parked_with_frame();
        assert_eq!((shown.edited(cx), shown.selected(cx)), (None, Some(2)));
        assert_eq!(shown.rows.borrow().text(1, 1), "B");
        let windows = cx.update(|_, cx| cx.windows().len());
        assert_eq!(windows, 1, "its window closed");
    }

    /// What the reference answers to `DefaultCellEditor`s with combo boxes.
    #[gpui::test]
    fn a_choice_in_a_box_ends_the_editing(cx: &mut TestAppContext) {
        let letters = || ["A", "B", "C"].map(SharedString::from).to_vec();
        let (shown, mut cx) = shown_as(move || CellKind::Combo(CellCombo::new(letters())), cx);
        let cx = &mut cx;
        /// The row that is edited, whether the list is open, what the box and the cell have.
        type State = (Option<(usize, bool, String)>, String);
        let state = |cx: &VisualTestContext| -> State {
            let edited = shown.table.read_with(cx, |table, cx| {
                let editing = table.editing.borrow();
                let editing = editing.as_ref()?;
                let CellEditor::Combo(combo) = &editing.editor else { return None };
                Some((editing.row, combo.read(cx).is_open(), combo.read(cx).selected_text(cx).to_string()))
            });
            (edited, shown.rows.borrow().text(1, 1))
        };
        let edits = |is_open: bool, value: &str| Some((1, is_open, value.to_owned()));
        let is_in_table = |cx: &mut VisualTestContext| cx.update(|window, cx| shown.table.focus_handle(cx).is_focused(window));
        let after = |keys: &str, cx: &mut VisualTestContext| {
            for key in keys.split(' ') {
                cx.simulate_keystrokes(key);
                cx.run_until_parked_with_frame();
            }
            state(cx)
        };
        let again = |cx: &mut VisualTestContext| {
            shown.table.update_in(cx, |table, window, cx| {
                table.stop(false, cx);
                table.model.borrow_mut().set_text(1, 1, "B".into());
                table.select((1, 1), window, cx);
            });
            cx.run_until_parked_with_frame();
        };
        // One click opens the list.
        shown.click(1, 1, cx);
        assert_eq!(state(cx), (edits(true, "B"), "B".into()));
        assert_eq!(after("down", cx), (edits(true, "B"), "B".into()));
        assert_eq!(after("enter", cx), (None, "C".into()));
        assert!(is_in_table(cx));
        again(cx);
        // F2 doesn't. Up does nothing, Down opens it, Escape closes it.
        assert_eq!(after("f2", cx), (edits(false, "B"), "B".into()));
        assert_eq!(after("up", cx), (edits(false, "B"), "B".into()));
        assert_eq!(after("down", cx), (edits(true, "B"), "B".into()));
        assert_eq!(after("escape", cx), (edits(false, "B"), "B".into()));
        for (keys, value) in [
            ("f2 space", "B"),
            ("f2 down down space", "C"),
            ("f2 c", "C"),
            ("f2 down a", "A"),
            ("f2 end", "C"),
            ("f2 down home", "A"),
            ("f2 pagedown", "C"),
            ("f2 left", "B"),
            ("f2 f2", "B"),
        ] {
            again(cx);
            assert_eq!(after(keys, cx), (None, value.into()), "{keys}");
            assert!(is_in_table(cx), "{keys}");
            assert_eq!(cx.update(|_, cx| cx.windows().len()), 1, "{keys}");
        }
        // Tab goes on to the next cell, without what the open list has selected.
        again(cx);
        assert_eq!(after("f2 down down tab", cx), (None, "B".into()));
        assert_eq!(shown.selected(cx), Some(2));
        assert_eq!(cx.update(|_, cx| cx.windows().len()), 1);
    }

    #[gpui::test]
    fn a_box_with_a_text_opens_by_its_arrow(cx: &mut TestAppContext) {
        let letters = || ["A", "B", "C"].map(SharedString::from).to_vec();
        let (shown, mut cx) = shown_as(move || CellKind::Combo(CellCombo::new(letters()).editable()), cx);
        let cx = &mut cx;
        let combo = |cx: &VisualTestContext| {
            shown.table.read_with(cx, |table, _| match table.editing.borrow().as_ref().map(|editing| &editing.editor) {
                Some(CellEditor::Combo(combo)) => Some(combo.clone()),
                _ => None,
            })
        };
        let is_open = |cx: &VisualTestContext| combo(cx).map(|combo| combo.read_with(cx, |combo, _| combo.is_open()));
        shown.click(1, 1, cx);
        assert_eq!(is_open(cx), Some(false));
        shown.table.update(cx, |table, cx| table.stop(false, cx));
        let arrow = shown.bounds(1, 1, cx).top_right() + gpui::point(px(-10.), px(10.));
        cx.simulate_click(arrow, Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(is_open(cx), Some(true));
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked_with_frame();
        assert_eq!((is_open(cx), shown.rows.borrow().text(1, 1)), (None, "C".to_owned()));
        // Typed ones are taken by Enter.
        cx.simulate_keystrokes("f2 x enter");
        cx.run_until_parked_with_frame();
        assert_eq!((is_open(cx), shown.rows.borrow().text(1, 1)), (None, "Cx".to_owned()));
    }

    #[gpui::test]
    fn what_is_wrong_shows_over_the_cell(cx: &mut TestAppContext) {
        let (shown, mut cx) = shown(1, cx);
        let cx = &mut cx;
        // The popup's bottom left, from the cell's top left.
        let popup = |row: usize, cx: &mut VisualTestContext| {
            cx.run_until_parked_with_frame();
            let cell = shown.bounds(row, 0, cx).origin;
            let bounds = shown.table.read_with(cx, |table, _| {
                let editing = table.editing.borrow();
                table.tooltip.popup_bounds().or(editing.as_ref().and_then(|editing| editing.tooltip.popup_bounds()))
            })?;
            let at: Point<Pixels> = bounds.bottom_left() - cell;
            Some((f32::from(at.x), f32::from(at.y)))
        };
        let hover = |row: usize, column: usize, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(shown.bounds(row, column, cx).center(), None, Modifiers::none());
        };
        hover(0, 0, cx);
        assert_eq!(popup(0, cx), None);
        hover(1, 0, cx);
        let (x, y) = popup(1, cx).expect("a popup");
        assert!((x - 40.).abs() <= 1. && (y + 4.).abs() <= 1., "{x}, {y}");
        // With the same message it moves, and leaves out the cell's inset.
        hover(2, 0, cx);
        assert_eq!(popup(2, cx), Some((x, y - CELL_INSET_Y)));
        hover(2, 1, cx);
        assert_eq!(popup(2, cx), None);
        // The editor shows it too, until the text changes.
        shown.click(2, 0, cx);
        assert_eq!(shown.edited(cx), Some((2, 0, false)));
        assert_eq!(popup(2, cx), Some((x, y)));
        cx.simulate_input("x");
        assert_eq!(popup(2, cx), None);
        cx.simulate_keystrokes("backspace");
        assert_eq!(popup(2, cx), None);
        cx.simulate_keystrokes("escape");
        assert_eq!((popup(2, cx), shown.edited(cx)), (None, None));
        cx.simulate_mouse_down(shown.bounds(0, 0, cx).center(), MouseButton::Left, Modifiers::none());
        assert_eq!(popup(0, cx), None);
    }
}
