// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaComboBoxUI.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaComboBoxRenderer.kt
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaJBPopupComboPopup.java
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrRowImpl.kt (the popup's rows)
// - platform/platform-api/src/com/intellij/openapi/ui/ComboBoxWithWidePopup.java (what is measured)
// - platform/platform-api/src/com/intellij/openapi/ui/ComboBoxWithEditableItem.kt
// - platform/platform-api/src/com/intellij/ui/list/LeftRightRenderer.kt
// - platform/platform-impl/src/com/intellij/ui/ComboboxSpeedSearch.java
// - plugins/git4idea/backend/src/merge/dialog/FlatComboBoxUI.kt (the flat style)

//! A combo box (`DarculaComboBoxUI`): its body with 3 pixels of focus room around it, the
//! value 12 pixels in on the 21 pixel baseline, a chevron in the 31 pixel arrow area, and a popup
//! list below it whose text lines up with the value: `DarculaComboBoxUI.CustomComboPopup`, whose arrows choose at once, or
//! with a speed search `DarculaJBPopupComboPopup`. Both are windows of their own.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    ParentElement, Render, SharedString, Styled, Window, actions, div, px,
};

mod value_editor;

pub use value_editor::BoxEditor;
use value_editor::ValueEditor;

use crate::copied_rows::CopiesRows;
use crate::lcr_row;
use crate::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use crate::text_field::TextField;
use crate::text_metrics::java_string_width;
use crate::type_ahead::TypeAhead;
use crate::{ActiveTheme, FontMetrics, PerformAction};

/// The focus room around the body (`DarculaComboBoxBorder`).
pub const INSETS: f32 = 3.;
/// A combo box's height: its body's with the focus room.
pub fn height(cx: &App) -> f32 {
    body_height(cx) + 2. * INSETS
}
/// `ComboBox.padding`, inside the insets.
fn padding(cx: &App) -> gpui::Edges<gpui::Pixels> {
    cx.theme().insets("ComboBox.padding", jolt_theme::Insets::new(1, 9, 1, 6))
}
/// How far the divider is from the top and bottom of the arrow button: its rectangle's insets, which don't depend on the box's
/// (`getArrowButtonRect`), and under the outline (`DarculaUIUtil.LW`).
const DIVIDER_INSET: f32 = ARROW_RECT_INSET + 1.;
/// The insets of a box with a border in a table's cell, above and at its sides (`DarculaComboBoxUI.getBorderInsets`).
const CELL_INSETS: (f32, f32) = (2., 3.);
/// The width of that border (`CellEditor.border.width`).
const CELL_BORDER: f32 = 2.;
/// The popup's rows (`List.rowHeight`).
fn popup_row(cx: &App) -> f32 {
    crate::current_theme::list::row_height(cx.theme()).into()
}
/// The popup's text, 16 pixels from its edge.
const POPUP_TEXT_X: f32 = 16.;
/// How far left of the combo box the popup sits for its text to line up with the value (`getPopupHorizontalShift`).
/// It is from the box's left inset and its padding.
fn popup_shift(left_inset: f32, cx: &App) -> f32 {
    POPUP_TEXT_X - left_inset - f32::from(padding(cx).left)
}
/// A Swing popup's border at both sides (`CustomComboPopup.configurePopup`), which `show` takes off a list as wide as the box or
/// its items. `updateUI` takes the border itself away for good as the popup first shows, where the window draws one: on macOS in
/// a dark theme and on Windows.
fn popup_sides(shown_before: bool, cx: &App) -> f32 {
    let theme = cx.theme();
    let window_border = cfg!(target_os = "windows") || cfg!(target_os = "macos") && theme.is_dark();
    match theme.defaults().get("ComboPopup.border") {
        _ if shown_before && window_border => 0.,
        Some(jolt_theme::Value::Border(jolt_theme::Border::Empty(insets) | jolt_theme::Border::Line { widths: insets, .. })) => {
            (insets.left + insets.right) as f32
        }
        // `JBUI.Borders.empty()` on macOS, else a line (`IdeBorderFactory.createBorder`).
        _ if cfg!(target_os = "macos") => 0.,
        _ => 2.,
    }
}
/// An item's icon and the gap after it (`listCellRenderer`).
const ICON_SIZE: f32 = 16.;
/// `DarculaComboBoxUI.paintArrow` draws the chevron a pixel below its place in the arrow button.
const CHEVRON_SHIFT: f32 = 1.;
/// The arrow button's rectangle's insets above, below and at the right (`getArrowButtonRect`).
const ARROW_RECT_INSET: f32 = 3.;
/// `FlatComboBoxUI`, Git's dialogs' combo boxes that join into one field: square, its body inside
/// `outer` insets (top, left, bottom, right), lines along its top and bottom and at the sides
/// `left` and `right` ask for, no arrow button background, and the chevron drawn as two lines.
#[derive(Clone, Copy, Debug)]
pub struct Flat {
    pub outer: (f32, f32, f32, f32),
    pub left: bool,
    pub right: bool,
}

impl Flat {
    /// The body's height inside the outer insets.
    pub fn height(&self, cx: &App) -> f32 {
        body_height(cx) + self.outer.0 + self.outer.2
    }
}

/// A combo box's least width (`DarculaComboBoxUI.getMinimumSize`): `ComboBox.minimumSize`, the arrow area, the insets and,
/// from `getSizeWithButton`, the padding's left.
pub fn minimum_width(cx: &App) -> f32 {
    least_width(2. * INSETS, cx) + f32::from(padding(cx).left)
}

/// The least preferred width with `insets` at the sides together (`getSizeWithButton`, with no editor): `ComboBox.minimumSize`
/// and the arrow button.
fn least_width(insets: f32, cx: &App) -> f32 {
    let theme = cx.theme();
    let least: f32 = theme.size("ComboBox.minimumSize", crate::Size::new(49, 24)).width.into();
    least + insets + theme.int("Component.arrowAreaWidth", 23) as f32
}

/// The background of the list, which is that of the box (`BasicComboPopup.configureList`, `DarculaJBPopupComboPopup.configureList`),
/// whatever the box itself is painted with.
fn list_background(cx: &App) -> Hsla {
    cx.theme().color_or("ComboBox.background", 0x26282C)
}

/// The body's height (`ComboBox.minimumSize`), inside a combo box's insets.
fn body_height(cx: &App) -> f32 {
    cx.theme().size("ComboBox.minimumSize", crate::Size::new(49, 24)).height.into()
}
/// `DarculaEditorTextFieldBorder.getBorderInsets` in a combo box: at the top and at the bottom.
const EDITOR_FIELD_INSET: i32 = 2;
/// `Component.arrowAreaWidth`, which a flat combo box's arrow button takes with its right inset.
const ARROW_AREA_WIDTH: f32 = 28.;
/// `FlatComboBoxUI.paintArrow`'s chevron: 9 by 5.
const FLAT_ARROW: (f32, f32) = (9., 5.);

actions!(
    combo_box,
    [
        SelectNext,
        SelectPrevious,
        SelectFirst,
        SelectLast,
        SelectPageDown,
        SelectPageUp,
        Confirm,
        Cancel,
        TogglePopup,
        TogglePopupUp,
        SpacePopup
    ]
);

/// `SimpleListCellRenderer`'s border: the list cells' paddings (`UIUtil.getListCellHPadding`, 7
/// outside the Mac and Windows 10 looks, and `getListCellVPadding`).
const SIMPLE_RENDERER_PADDING_X: f32 = 7.;
const SIMPLE_RENDERER_PADDING_Y: f32 = 1.;
/// `BasicComboBoxRenderer`'s border.
const BASIC_RENDERER_BORDER: f32 = 1.;

/// The renderer whose sizes a combo box takes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Renderer {
    /// A Kotlin UI DSL `listCellRenderer` row.
    ListCellRenderer,
    /// `GroupedComboBoxRenderer`: a `SimpleColoredComponent` with its own padding around the text.
    Grouped,
    /// `SimpleListCellRenderer.create`, inside the list cells' paddings.
    Simple,
    /// `DarculaComboBoxRenderer`, the new UI's `createRenderer` when none is set: a label with no
    /// border when it draws the closed combo box (`index < 0`).
    Default,
    /// One that returns a `JLabel` as it is.
    Label,
    /// `EditorComboBoxRenderer`, a `BasicComboBoxRenderer` in the editor's font.
    Editor,
    /// A `ColoredListCellRenderer`.
    Colored,
}

impl Renderer {
    /// How far the text is from the renderer's side.
    fn text_inset(self) -> f32 {
        match self {
            Self::Grouped => crate::list_popup::COLORED_ROW_INSET,
            _ => 0.,
        }
    }
}

/// What an item has at its right end, after its text and grey text.
#[derive(Clone, Debug, Default)]
pub struct ItemEnd {
    pub icon: Option<SharedString>,
    pub text: SharedString,
}

/// `JLabel.getIconTextGap`.
const LABEL_ICON_GAP: f32 = 4.;
/// `CustomComboPopup.customizeListRendererComponent`'s border around a renderer in the popup, and its rows then
/// (`UIUtil.updateListRowHeight`).
const SWING_POPUP_BORDER: (f32, f32) = (2., 8.);
fn swing_popup_row(cx: &App) -> f32 {
    popup_row(cx) + 2. * SWING_POPUP_BORDER.0
}
/// `JComboBox.maximumRowCount`.
const SWING_POPUP_ROWS: usize = 8;
/// `AbstractPopup.showUnderneathOf`: how far in a popup under a component is.
const UNDERNEATH_INSET: f32 = 2.;

/// `LeftRightRenderer`'s spacer between an item and its end: the gaps of a `FlowLayout` without components, inside its border.
const END_SPACER: f32 = 2. * (5. + 2.);

/// `LeftRightRenderer` of a `ColoredListCellRenderer` and a `SimpleListCellRenderer`: an item with something at its right
/// end, which the item covers where there is no room for both. The item is on `background`, its end on what is behind both.
#[derive(Clone, IntoElement)]
struct LeftRightRow {
    icon: Option<SharedString>,
    text: SharedString,
    grey: Option<SharedString>,
    end: ItemEnd,
    height: f32,
    background: Hsla,
    selected: bool,
}

impl LeftRightRow {
    /// The item without its end.
    fn main(&self, cx: &App) -> crate::colored_text::ColoredCell {
        let theme = cx.theme();
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let grey = if self.selected { foreground } else { theme.color_or("Label.infoForeground", 0x73767C) };
        let mut cell = crate::colored_text::ColoredCell::new(self.height).ipad(SIMPLE_RENDERER_PADDING_X, SIMPLE_RENDERER_PADDING_X);
        if let Some(icon) = &self.icon {
            cell = cell.icon(icon.clone());
        }
        cell = cell.append(crate::colored_text::Fragment::new(self.text.clone(), foreground));
        if let Some(text) = &self.grey {
            cell = cell.append(crate::colored_text::Fragment::new(format!("  {text}"), grey));
        }
        cell
    }

    fn end_width(&self, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let icon = if self.end.icon.is_some() { ICON_SIZE + LABEL_ICON_GAP } else { 0. };
        2. * SIMPLE_RENDERER_PADDING_X + icon + f32::from(java_string_width(&self.end.text, &font, theme.ui_font_size, window))
    }

    fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        self.main(cx).preferred_width(window, cx) + END_SPACER + self.end_width(window, cx)
    }
}

impl gpui::RenderOnce for LeftRightRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let cell = self.main(cx);
        let (main_width, end_width) = (cell.preferred_width(window, cx), self.end_width(window, cx));
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let icon_width = if self.end.icon.is_some() { ICON_SIZE + LABEL_ICON_GAP } else { 0. };
        let top = metrics.top_for_baseline(metrics.label_baseline(0, self.height as i32));
        let end = div()
            .absolute()
            .right_0()
            .w(px(end_width))
            .h_full()
            .children(self.end.icon.map(|icon| {
                div()
                    .absolute()
                    .left(px(SIMPLE_RENDERER_PADDING_X))
                    .top(px(((self.height - ICON_SIZE) / 2.).floor()))
                    .child(crate::icon(icon))
            }))
            .child(
                div()
                    .absolute()
                    .left(px(SIMPLE_RENDERER_PADDING_X + icon_width))
                    .top(top)
                    .line_height(metrics.line_height())
                    .font(font)
                    .text_size(theme.ui_font_size)
                    .text_color(foreground)
                    .whitespace_nowrap()
                    .child(self.end.text),
            );
        // The spacer is on the item's background too.
        let main = div().absolute().left_0().w(px(main_width)).h_full().bg(self.background).child(cell);
        let spacer = div().absolute().left(px(main_width)).right(px(end_width)).h_full().bg(self.background);
        div().relative().size_full().overflow_hidden().child(end).child(spacer).child(main)
    }
}

/// The keys of a focused combo box (`BasicComboBoxUI`'s actions): Down opens the popup, or moves down in it as Up moves up;
/// Home, End and the page keys choose an item with it closed too; Space, or Option with Up or Down, toggles it; Enter chooses
/// the item under the mouse and Escape closes it, both going on to the dialog when it is closed.
pub fn bind_keys(cx: &mut App) {
    let context = Some("ComboBox");
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("home", SelectFirst, context),
        KeyBinding::new("end", SelectLast, context),
        KeyBinding::new("pagedown", SelectPageDown, context),
        KeyBinding::new("pageup", SelectPageUp, context),
        KeyBinding::new("alt-down", TogglePopup, context),
        KeyBinding::new("alt-up", TogglePopupUp, context),
        KeyBinding::new("enter", Confirm, context),
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new("space", SpacePopup, context),
    ]);
    crate::speed_search::bind_keys(SEARCHED, cx);
}

/// The key context of a box with a speed search, besides its own.
const SEARCHED: &str = "SearchedComboBox";
const KEY_CONTEXTS: &str = "ComboBox SearchedComboBox";

/// Which popup lists the items (`ComboBox.setSwingPopup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupKind {
    /// `DarculaComboBoxUI.CustomComboPopup`, a combo box's by default: the keys choose items at once.
    Swing,
    /// `DarculaJBPopupComboPopup`: a list popup with a speed search, where Enter or a click chooses.
    List,
}

/// The keys that move in the items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Down,
    Up,
    PageDown,
    PageUp,
    First,
    Last,
}

impl Move {
    fn of_action(id: &str) -> Option<Self> {
        Some(match id {
            "EditorDown" => Self::Down,
            "EditorUp" => Self::Up,
            "EditorPageDown" => Self::PageDown,
            "EditorPageUp" => Self::PageUp,
            _ => return None,
        })
    }

    fn key(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::PageDown => "pagedown",
            Self::PageUp => "pageup",
            Self::First => "home",
            Self::Last => "end",
        }
    }

    /// The item it goes to from `current` of `count`, a page being as many rows as the popup shows (`rows`).
    fn target(self, current: Option<usize>, count: usize, rows: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        Some(match (self, current) {
            (Self::Down, current) => current.map_or(0, |index| index + 1),
            (Self::Up, current) => current?.saturating_sub(1),
            // From before the first one without an item.
            (Self::PageDown, current) => current.map_or(rows - 1, |index| index + rows),
            (Self::PageUp, current) => current.unwrap_or_default().saturating_sub(rows),
            (Self::First, _) => 0,
            (Self::Last, _) => last,
        })
        .map(|index| index.min(last))
    }
}

/// `DarculaJBPopupComboPopup.getMaximumRowCount`: `max(10, getMaximumRowCount())`, 8 by default.
const LIST_POPUP_ROWS: usize = 10;

/// How an item shows in a list popup: its text in bold, its level in the list and its tooltip there.
#[derive(Clone, Debug, Default)]
pub struct ItemStyle {
    pub bold: bool,
    pub indent: usize,
    pub tooltip: Option<SharedString>,
    /// Its color, also in the box; the selected row in the list keeps the selection's.
    pub color: Option<gpui::Hsla>,
    /// It can't be chosen (`LcrInitParams.selectable`), and is gray.
    pub disabled: bool,
}

/// A component of its owner's that a box shows in place of a text field (`ComboBoxEditor.getEditorComponent`). The items are
/// for it to take: none of them stays selected.
#[derive(Clone)]
pub struct EditorComponent {
    /// `getPreferredSize`.
    pub size: std::rc::Rc<dyn Fn(&Window, &App) -> gpui::Size<f32>>,
    /// Draws it in the width that it gets.
    pub draw: std::rc::Rc<dyn Fn(f32, &mut Window, &mut App) -> gpui::AnyElement>,
}

pub enum ComboBoxEvent {
    Changed(usize),
}

/// What choosing an item does in a box where some can be edited (`ComboBoxWithEditableItem`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// It is the value, as in other boxes.
    Fixed,
    /// Its text goes to the editor, where it can be changed (`EditableItem`).
    Editable,
    /// It asks for a text of its own (`SelectEditableItem`), which doesn't become one of the items.
    New,
}

pub struct ComboBox {
    items: Vec<SharedString>,
    /// See [`Self::with_editable_items`].
    kinds: Vec<ItemKind>,
    /// Grey text after an item (`SimpleColoredComponent` fragments), such as "Recommended".
    secondary: Vec<Option<SharedString>>,
    /// The families the list draws the items in, by index.
    families: Vec<Option<SharedString>>,
    /// The font of the items, in the box and in the list, when it isn't the UI's.
    item_font: Option<(gpui::Font, gpui::Pixels)>,
    /// The items' looks, by index.
    styles: Vec<ItemStyle>,
    selected: usize,
    width: f32,
    /// The width a layout gave it, which leaves its preferred one alone (`setBounds`).
    laid_out_width: Option<f32>,
    enabled: bool,
    open: bool,
    focus_handle: FocusHandle,
    /// Icons before the items, by index.
    icons: Vec<Option<SharedString>>,
    /// An editable combo box's editor (`ComboBox.setEditable`): its text is the value, and choosing
    /// an item puts the item in it.
    editor: Option<ValueEditor>,
    /// See [`Self::set_editable`].
    is_editable: bool,
    component: Option<EditorComponent>,
    /// See [`Self::set_fixed_field`].
    fixed_field: Option<crate::field_extensions::Extension>,
    /// Items drawn by a `SimpleListCellRenderer`, a label inside the list cells' paddings, rather
    /// than a `listCellRenderer` row.
    renderer: Renderer,
    flat: Option<Flat>,
    /// What the items have at their right ends (`LeftRightRenderer`), if they do.
    ends: Vec<ItemEnd>,
    /// Whether the item in the closed box is on the list's background.
    on_list_background: bool,
    /// `JComponent.outline = error`.
    error: bool,
    /// A text the box has room for although no item shows it (`set_measured`).
    measured: Option<SharedString>,
    /// The body's height inside the insets, where the box's preferred height isn't the default.
    body_height: Option<f32>,
    popup: PopupKind,
    /// The item last chosen in an editable box (`getSelectedItem`), whatever has been typed since.
    chosen: Option<usize>,
    /// The text of an editable box last committed: its first one, a chosen item's, or what the editor had when it lost the
    /// focus.
    committed: SharedString,
    /// Where a Swing popup's list was when it last closed, which its next opening starts from.
    scrolled: Option<f32>,
    /// `JComboBox.setMaximumRowCount`.
    maximum_rows: Option<usize>,
    /// The columns of the editor's text field.
    editor_columns: Option<usize>,
    /// The text its width comes from in place of its items' (`setPrototypeDisplayValue`).
    prototype: Option<SharedString>,
    /// How wide a grouped renderer's items are.
    item_width: f32,
    /// See [`Self::set_may_be_narrow`].
    may_be_narrow: bool,
    /// Whether the popup opens with no items too (`TextFieldWithHistory`).
    opens_empty: bool,
    completed: Option<Completed>,
    /// See [`Self::set_popup_hint`].
    popup_hint: Option<SharedString>,
    /// The letters typed to choose an item, and when.
    typed: TypeAhead,
    /// Its own speed search, with the popup closed too.
    search: Option<SpeedSearch>,
    /// Whether the mouse button that opened the popup is still down.
    pressed: bool,
    /// Whether the popup may open now (`setPopupVisible` overridden).
    may_open: Option<Box<dyn Fn(&App) -> bool>>,
    /// What it is as the editor of a table's cell, which it fills.
    cell: Option<InCell>,
    separators: Vec<(usize, SharedString)>,
    /// The popup while it shows, and where the box is in its window, below which it goes.
    list: Option<OpenList>,
    bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
}

/// A combo box in a table's cell (`JComboBox.isTableCellEditor`).
struct InCell {
    /// Whether it has a border, which shows the focus and what is wrong; `ComboBoxCellEditor` takes it away.
    has_border: bool,
    outline: Option<crate::form::Outline>,
    /// Its value while none of the items is selected.
    value: SharedString,
    /// Told when an item is chosen, even the one it has, which ends the editing (`DefaultCellEditor.EditorDelegate`).
    chosen: std::rc::Rc<dyn Fn(&mut Window, &mut App)>,
    /// A press on the cell that goes on to the box once it shows.
    pressed: Option<gpui::Point<gpui::Pixels>>,
}

/// `ComboBoxWithWidePopup.myMinLength`.
const MIN_LENGTH: usize = 20;

/// What is measured of a value that is a string while the box has no size (`ComboBoxWithWidePopup.AdjustingListCellRenderer`).
fn shortened(value: &str) -> SharedString {
    value.chars().take(MIN_LENGTH).collect::<String>().into()
}

/// What a `ComboBoxWithAutoCompletion` has besides others: its value is the item that its text names.
struct Completed {
    /// The item last put in the editor (`ComboBoxCompositeEditor.getItem`).
    item: Option<usize>,
    /// Called when the mouse is pressed in the box's window.
    on_press: Box<dyn Fn(&mut App)>,
}

impl EventEmitter<ComboBoxEvent> for ComboBox {}

/// `ComboBox.installComboBoxCopyAction`, for a box that isn't editable.
impl CopiesRows for ComboBox {
    fn copied_rows(&self, cx: &App) -> Vec<String> {
        vec![self.selected_text(cx).to_string()]
    }
}

impl Focusable for ComboBox {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.shown_editor() {
            Some(editor) => editor.focus_handle(cx),
            None => self.focus_handle.clone(),
        }
    }
}

/// A combo box's list popup while it shows (`DarculaJBPopupComboPopup.myPopup`).
struct OpenList {
    popup: gpui::Entity<crate::list_popup::ListPopup>,
    window: crate::list_popup::PopupWindow,
    /// Closes the popup with the combo box's window left for another than the popup's.
    _left: gpui::Subscription,
    /// Closes it with the combo box (`ancestorRemoved`).
    _removed: gpui::Subscription,
}

impl ComboBox {
    pub fn new(items: Vec<SharedString>, selected: usize, cx: &mut Context<Self>) -> Self {
        Self {
            items,
            kinds: Vec::new(),
            secondary: Vec::new(),
            families: Vec::new(),
            item_font: None,
            styles: Vec::new(),
            selected,
            width: 0.,
            laid_out_width: None,
            enabled: true,
            open: false,
            focus_handle: cx.focus_handle().tab_stop(true),
            icons: Vec::new(),
            editor: None,
            is_editable: true,
            component: None,
            fixed_field: None,
            renderer: Renderer::ListCellRenderer,
            flat: None,
            ends: Vec::new(),
            on_list_background: false,
            error: false,
            measured: None,
            body_height: None,
            popup: PopupKind::Swing,
            chosen: None,
            committed: SharedString::default(),
            scrolled: None,
            maximum_rows: None,
            editor_columns: None,
            prototype: None,
            item_width: 0.,
            may_be_narrow: false,
            opens_empty: false,
            completed: None,
            popup_hint: None,
            typed: TypeAhead::default(),
            search: None,
            pressed: false,
            may_open: None,
            cell: None,
            separators: Vec::new(),
            list: None,
            bounds: Default::default(),
        }
    }

    /// Lets it be narrower than its look and feel's least width, for short items: a `ComboBox` on its own
    /// (`isUsePreferredSizeAsMinimum`), where one of the UI DSL's `Row.comboBox` isn't.
    pub fn set_may_be_narrow(&mut self) {
        self.may_be_narrow = true;
    }

    /// Shows the items in a list popup of its own, with a speed search (`setSwingPopup(false)`).
    pub fn set_list_popup(&mut self) {
        self.popup = PopupKind::List;
    }

    /// Typing finds the items with that anywhere in their texts, shown over the box (`ComboboxSpeedSearch.installOn`). Space doesn't
    /// open the popup then.
    pub fn set_speed_search(&mut self) {
        self.search = Some(SpeedSearch::new(Comparator::DEFAULT));
    }

    /// Whether a key that moves in the matches did.
    fn move_in_search(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.search.is_some() && self.search_navigate(key, cx)
    }

    fn end_search(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() {
            self.hide_search(cx);
        }
    }

    /// Makes it a `TextFieldWithHistory`: its text isn't one of the items until one is chosen, and it opens without any too.
    pub fn set_history(&mut self) {
        (self.chosen, self.opens_empty) = (None, true);
    }

    /// Makes an editable box a `ComboBoxWithAutoCompletion`, whose completion is told of the presses in its window.
    pub fn set_completed(&mut self, on_press: impl Fn(&mut App) + 'static) {
        self.completed = Some(Completed { item: self.chosen, on_press: Box::new(on_press) });
    }

    /// A line under the list.
    pub fn set_popup_hint(&mut self, hint: Option<SharedString>) {
        self.popup_hint = hint;
    }

    /// The value of a [`Self::set_completed`] box (`ComboBoxWithAutoCompletion.getSelectedItem`): the item that the text
    /// names, or without a text the one last chosen.
    pub fn completed_item(&self, cx: &App) -> Option<usize> {
        let text = self.selected_text(cx);
        if text.is_empty() { self.chosen } else { self.items.iter().position(|item| *item == text) }
    }

    /// Other items (`MutableCollectionComboBoxModel.update`), which empties the editor, then a value for it.
    pub fn replace_items(&mut self, items: Vec<SharedString>, value: &str, cx: &mut Context<Self>) {
        self.items = items;
        self.set_value("", cx);
        self.set_value(value, cx);
    }

    /// `setSelectedItem` with an item or another text.
    pub fn set_value(&mut self, value: &str, cx: &mut Context<Self>) {
        self.chosen = self.items.iter().position(|item| **item == *value);
        self.selected = self.chosen.unwrap_or(0);
        self.committed = value.to_owned().into();
        if let Some(completed) = &mut self.completed {
            completed.item = self.chosen;
        }
        if let Some(editor) = self.editor.clone() {
            editor.swap_text(value, cx);
        }
        cx.notify();
    }

    /// Asks `may_open` before the popup opens (`setPopupVisible` overridden).
    pub fn set_may_open(&mut self, may_open: impl Fn(&App) -> bool + 'static) {
        self.may_open = Some(Box::new(may_open));
    }

    /// Separators, with a caption or an empty one, above the items at these indices (`listCellRenderer`'s `separator`).
    pub fn set_separators(&mut self, separators: Vec<(usize, SharedString)>) {
        self.separators = separators;
    }

    /// Whether the popup shows (`isPopupVisible`).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Whether its items are drawn by a renderer that takes the popup's insets (`ComboBoxPopup.isRendererWithInsets`).
    fn has_insets(&self) -> bool {
        self.ends.is_empty() && !matches!(self.renderer, Renderer::Simple | Renderer::Label | Renderer::Editor | Renderer::Colored)
    }

    /// `showPopup`: the list below the combo box, its content on the box's (`getPopupHorizontalShift`), at least as wide as the
    /// box and the same overhang at both sides (`CustomComboPopup.show`, `DarculaJBPopupComboPopup.show`), at most
    /// `maximumRowCount` rows or `max(10, maximumRowCount)`. The box keeps the focus.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.items.is_empty() && !self.opens_empty {
            return;
        }
        if self.list.is_none() && self.may_open.as_ref().is_none_or(|may_open| may_open(cx)) {
            self.restore_text(cx);
            self.show_list(window, cx);
        }
    }

    /// The arrow button pressed, which shows a Swing popup itself (`BasicComboPopup.togglePopup`): without items too, and the
    /// text typed stays.
    fn open_by_press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup == PopupKind::List {
            return self.open(window, cx);
        }
        if self.list.is_none() && self.may_open.as_ref().is_none_or(|may_open| may_open(cx)) {
            self.show_list(window, cx);
        }
    }

    /// `ComboBox.setPopupVisible`: the editor gets the selected item back, whatever has been typed since.
    fn restore_text(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.clone().filter(|_| !self.opens_empty && self.cell.is_none()) else { return };
        if self.completed.is_some() {
            // The selected item is the one typed, and none for another text.
            let item = self.completed_item(cx);
            let Some(completed) = &mut self.completed else { return };
            if completed.item.is_none() || completed.item != item {
                completed.item = item;
                let text = item.map(|item| self.items[item].clone()).unwrap_or_default();
                if editor.text(cx) != text.as_ref() {
                    editor.swap_text(&text, cx);
                }
            }
            return;
        }
        let committed = self.committed.clone();
        if editor.text(cx) != committed.as_ref() {
            match &editor {
                ValueEditor::TextField(field) => field.update(cx, |field, cx| field.set_text(&committed, cx)),
                ValueEditor::Editor(editor) => editor.set_text(&committed, cx),
            }
        }
        self.chosen = self.items.iter().position(|item| *item == committed);
    }

    /// The list's rows.
    fn entries(&self, cx: &App) -> Vec<crate::list_popup::ListEntry> {
        use crate::list_popup::{ItemFont, ListEntry, ListItem};
        let mut entries = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            if let Some((_, caption)) = self.separators.iter().find(|(at, _)| *at == index) {
                entries.push(if caption.is_empty() { ListEntry::Separator } else { ListEntry::Header(caption.clone()) });
            }
            let mut entry = ListItem::new(index.to_string(), item.clone());
            entry.icon = self.icons.get(index).cloned().flatten();
            entry.comment = self.secondary.get(index).cloned().flatten();
            entry.font = match self.families.get(index).cloned().flatten() {
                Some(family) => Some(ItemFont { font: gpui::font(family), size: None, counts: false }),
                None => self.item_font.clone().map(|(font, size)| ItemFont { font, size: Some(size), counts: true }),
            };
            if let Some(style) = self.styles.get(index).cloned() {
                (entry.bold, entry.indent, entry.tooltip, entry.color) = (style.bold, style.indent, style.tooltip, style.color);
                entry.enabled = !style.disabled;
                if style.disabled {
                    // `greyForeground`.
                    entry.color = entry.color.or(Some(cx.theme().color_or("Label.infoForeground", 0x73767C)));
                }
            }
            if let Some(row) = self.left_right_row(index, cx) {
                // What it covers its end with.
                let focused = !matches!(self.renderer, Renderer::Simple | Renderer::Label);
                let selection = crate::jb_list::selection_background(cx.theme(), focused);
                let render = move |selected, _: &mut Window, _: &mut App| {
                    let row = row.clone();
                    let background = if selected { selection } else { row.background };
                    let row = LeftRightRow { selected, background, ..row };
                    let (y, x) = SWING_POPUP_BORDER;
                    div().size_full().px(px(x)).py(px(y)).child(row).into_any_element()
                };
                let render = std::rc::Rc::new(render);
                entry.custom = Some(crate::list_popup::CustomRow {
                    height: swing_popup_row(cx),
                    width: 0.,
                    selection: None,
                    inset: None,
                    background: None,
                    render,
                });
            }
            entries.push(ListEntry::Item(entry));
        }
        entries
    }

    fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::list_popup::{ListPopup, ListStyle, PopupWindow};
        self.open = true;
        let entries = self.entries(cx);
        let bounds = self.bounds.get();
        // Moved for its items to start where the value does (`getPopupHorizontalShift`).
        let (swing, insets) = (self.popup == PopupKind::Swing, self.has_insets());
        let shift = if !insets { 0. } else { popup_shift(self.flat.map_or(self.insets().1, |flat| flat.outer.1), cx) };
        // `ComboBoxWithWidePopup.getMinimumPopupWidth`: as wide as the box would like to be.
        let border = 2. * (INSETS - self.insets().1);
        let natural = if swing { self.natural_width(window, cx) - border } else { 0. };
        let width = f32::from(bounds.size.width);
        let wide = if swing { width.max(natural) - popup_sides(self.scrolled.is_some(), cx) } else { width };
        let style = ListStyle {
            min_width: if shift == 0. { wide } else { wide.max(width + 2. * shift) },
            max_rows: Some(self.maximum_rows.unwrap_or(if swing { SWING_POPUP_ROWS } else { LIST_POPUP_ROWS })),
            whole_rows: swing,
            fixed_width: swing,
            combo_box: true,
            flat: !insets,
            colored_cells: self.renderer == Renderer::Colored,
            plain_separators: self.renderer == Renderer::Colored,
            unfocused: matches!(self.renderer, Renderer::Simple | Renderer::Label),
            // `DarculaJBPopupComboPopup.show`: at least as tall as the box.
            min_height: if swing { 0. } else { bounds.size.height.into() },
            colored_rows: self.renderer == Renderer::Grouped,
            background: Some(list_background(cx)),
            // `BasicComboPopup.getPopupHeightForRowCount`: as tall as the combo box without rows.
            empty_height: swing.then(|| f32::from(bounds.size.height)),
            ..Default::default()
        };
        // `getSelectedIndex`: none when a cell's text isn't an item's.
        let selected = match &self.editor {
            Some(editor) if self.cell.is_some() => {
                let text = editor.text(cx);
                self.items.iter().position(|item| **item == *text)
            }
            Some(_) => self.chosen,
            None => self.selected_index(),
        };
        let (scrolled, hint) = (self.scrolled.filter(|_| swing), self.popup_hint.clone());
        let popup = cx.new(|cx| {
            let mut popup = ListPopup::new(None, entries, cx).with_style(style).with_hint(hint);
            if !swing {
                popup = popup.with_speed_search();
            }
            popup.scroll_to(scrolled.unwrap_or_default());
            match selected {
                Some(selected) if swing => popup.select_from(&selected.to_string(), scrolled, cx),
                Some(selected) => popup.select_initially(&selected.to_string(), cx),
                None => popup.select_nothing(),
            }
            popup
        });
        // `DarculaJBPopupComboPopup.show`: without a shift it shows underneath the box (`AbstractPopup.showUnderneathOf`).
        let left = if !swing && shift == 0. { UNDERNEATH_INSET } else { -shift };
        let origin = window.bounds().origin + bounds.bottom_left() + gpui::point(px(left), px(0.));
        let this = cx.weak_entity();
        let own = window.window_handle();
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            // Deferred: the combo box itself may be handing the popup the key that closes it.
            cx.defer(move |cx| {
                own.update(cx, |_, window, cx| {
                    this.update(cx, |this, cx| {
                        this.scrolled = this.list.take().map(|list| list.popup.read(cx).scrolled());
                        (this.open, this.pressed) = (false, false);
                        if let Some(index) = chosen.and_then(|id| id.parse().ok()) {
                            this.choose(index, window, cx);
                        }
                        cx.notify();
                    })
                })
                .ok();
            });
        };
        let popup_window = PopupWindow::open_unfocused(popup.clone(), origin, window, on_close, cx);
        let left = cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                return;
            }
            // Which window is active is known once the activation settles.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                this.update(cx, |this: &mut Self, cx| {
                    let popup = this.list.as_ref().and_then(|list| list.window.window());
                    if cx.active_window().is_some_and(|active| Some(active) != popup && active != own) {
                        this.close_list(cx);
                    }
                })
                .ok();
            })
            .detach();
        });
        let removed = cx.on_release(|this, cx| {
            if let Some(list) = &this.list {
                list.popup.update(cx, |_, cx| cx.emit(crate::list_popup::ListPopupEvent::Dismissed));
            }
        });
        self.list = Some(OpenList { popup, window: popup_window, _left: left, _removed: removed });
        cx.notify();
    }

    /// `hidePopup`.
    pub fn close_list(&mut self, cx: &mut Context<Self>) {
        if let Some(list) = &self.list {
            list.popup.update(cx, |_, cx| cx.emit(crate::list_popup::ListPopupEvent::Dismissed));
        }
    }

    /// Hands a key to the open list (`PopupDispatcher`), whether it took it.
    fn list_key(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.list.as_ref().is_some_and(|list| list.popup.update(cx, |popup, cx| popup.key(keystroke, window, cx)))
    }

    /// `BasicComboBoxUI`'s moves: in an open Swing popup they choose the item at once, but the arrows in a cell only select it in the
    /// list as a list popup's do. With the popup closed Down opens it, Up does nothing, and the others choose too.
    fn move_to(&mut self, to: Move, window: &mut Window, cx: &mut Context<Self>) {
        match to {
            Move::PageDown | Move::PageUp => self.end_search(cx),
            _ if self.move_in_search(to.key(), cx) => return,
            _ => {}
        }
        let current = match &self.list {
            Some(_) if self.popup == PopupKind::List || self.cell.is_some() && matches!(to, Move::Down | Move::Up) => {
                self.list_named_key(to.key(), window, cx);
                return;
            }
            Some(list) => list.popup.read(cx).selected_id().and_then(|id| id.parse::<usize>().ok()),
            None => match to {
                Move::Down => return self.open(window, cx),
                Move::Up => return,
                _ => self.selected_index(),
            },
        };
        if let Some(index) = to
            .target(current, self.items.len(), self.maximum_rows.unwrap_or(SWING_POPUP_ROWS))
            .filter(|index| self.cell.is_some() || current != Some(*index))
        {
            self.select_shown(index, window, cx);
        }
    }

    /// Chooses an item, which the open list shows too.
    fn select_shown(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.show_selected(index, cx);
        self.select_with_focus(index, window, cx);
    }

    fn show_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(list) = &self.list {
            list.popup.update(cx, |popup, cx| {
                popup.select_initially(&index.to_string(), cx);
                cx.notify();
            });
        }
    }

    /// Chooses an item by its first letters (`JComboBox.selectWithKeyChar`), whether the key is such a letter.
    fn type_letter(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // An editor has the focus, which the box alone would answer.
        let Some(letter) = TypeAhead::letter(keystroke).filter(|_| self.shown_editor().is_none() && self.component.is_none()) else {
            return false;
        };
        let text = |index: usize| self.items.get(index).map(ToString::to_string);
        if let Some(index) = self
            .typed
            .find(letter, self.items.len(), self.selected_index(), text)
            .filter(|index| self.cell.is_some() || *index != self.selected)
        {
            self.select_shown(index, window, cx);
        }
        true
    }

    /// The mouse with the button that opened the popup still down (`BasicComboPopup.Handler`): it selects the item under it.
    fn drag_to(&mut self, position: gpui::Point<gpui::Pixels>, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(list) = self.list.as_ref().filter(|_| self.pressed && self.popup == PopupKind::Swing) else { return false };
        let screen = window.bounds().origin + position;
        list.popup.update(cx, |popup, cx| popup.screen_bounds().is_some_and(|bounds| popup.select_at(screen - bounds.origin, cx)))
    }

    /// The button let go: over an item it chooses that one, over the box it leaves the popup open, elsewhere it closes it.
    fn release_at(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup == PopupKind::Swing && self.pressed && !self.bounds.get().contains(&position) {
            let selects = self.list.as_ref().is_some_and(|list| list.popup.read(cx).selected_id().is_some());
            if self.drag_to(position, window, cx) && selects {
                self.list_named_key("enter", window, cx);
            } else {
                self.close_list(cx);
            }
        }
        self.pressed = false;
    }

    fn list_named_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.list_key(&gpui::Keystroke { key: key.to_owned(), ..Default::default() }, window, cx)
    }

    /// Outlines the box as invalid (`JComponent.outline = error`).
    pub fn set_error(&mut self, error: bool, cx: &mut Context<Self>) {
        if self.error != error {
            self.error = error;
            cx.notify();
        }
    }

    /// Paints the combo box as `FlatComboBoxUI` does.
    pub fn set_flat(&mut self, flat: Flat) {
        self.flat = Some(flat);
    }

    /// The items drawn by a `SimpleListCellRenderer` (`SimpleListCellRenderer.create`).
    pub fn set_simple_renderer(&mut self) {
        self.renderer = Renderer::Simple;
    }

    /// The items drawn by the combo box UI's own renderer, as when no renderer is set
    /// (`DarculaComboBoxUI.createRenderer`).
    pub fn set_default_renderer(&mut self) {
        self.renderer = Renderer::Default;
    }

    /// The rows shown before the list scrolls (`JComboBox.setMaximumRowCount`).
    pub fn set_maximum_rows(&mut self, rows: usize) {
        self.maximum_rows = Some(rows);
    }

    /// A `BasicComboBoxEditor` of its owner's own as the editor, whose text field has nine columns
    /// (`DarculaComboBoxUI.createEditor` takes them from the default one).
    pub fn set_basic_editor(&mut self) {
        self.editor_columns = Some(9);
    }

    /// Selects the text typed so far, as a box does whose owner calls `setSelectedItem` on every change of the document:
    /// opening the list then keeps it.
    pub fn commit_text(&mut self, cx: &App) {
        if let Some(editor) = &self.editor {
            self.committed = editor.text(cx).into();
        }
    }

    /// An editable combo box showing `text`, with `items` to choose from, edited in a text field
    /// (`ComboBox.setEditable`).
    pub fn editable(items: Vec<SharedString>, text: &str, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(text, cx);
            // The combo box opens and moves its list on Up and Down (`BasicComboBoxUI.Handler`).
            field.claim_keys(&["up", "down"]);
            field
        });
        Self::with_editor(items, text, ValueEditor::TextField(editor), cx)
    }

    /// A combo box where some items can be edited (`ComboBoxWithEditableItem`): it is editable while such a one is chosen.
    pub fn with_editable_items(items: Vec<(SharedString, ItemKind)>, selected: usize, cx: &mut Context<Self>) -> Self {
        let (items, kinds): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let mut combo = Self { kinds, ..Self::editable(items, "", cx) };
        combo.select_kind(selected, cx);
        combo
    }

    /// `ComboBoxWithEditableItem.setSelectedItem`.
    fn select_kind(&mut self, index: usize, cx: &mut Context<Self>) {
        let kind = self.kinds.get(index).copied().unwrap_or(ItemKind::Fixed);
        let text = self.items.get(index).filter(|_| kind != ItemKind::New).cloned().unwrap_or_default();
        self.chosen = (kind != ItemKind::New).then_some(index);
        (self.selected, self.committed, self.is_editable) = (index, text.clone(), kind != ItemKind::Fixed);
        if let Some(editor) = &self.editor {
            editor.set_text(&text, cx);
        }
        cx.notify();
    }

    /// Makes it the editor of a table's cell of this size, `pressed` if that started the editing. `chosen` is told of each choice.
    pub fn set_cell_editor(
        &mut self,
        size: gpui::Size<f32>,
        has_border: bool,
        value: &str,
        pressed: Option<gpui::Point<gpui::Pixels>>,
        chosen: impl Fn(&mut Window, &mut App) + 'static,
    ) {
        let value = value.to_owned().into();
        self.selected = self.items.iter().position(|item| *item == value).unwrap_or(usize::MAX);
        self.cell = Some(InCell { has_border, outline: None, value, chosen: std::rc::Rc::new(chosen), pressed });
        self.width = size.width;
        self.body_height = Some(size.height - 2. * self.insets().0);
    }

    /// Outlines a box with a border in a cell for what is wrong with its value.
    pub fn set_cell_outline(&mut self, outline: Option<crate::form::Outline>) {
        if let Some(cell) = &mut self.cell {
            cell.outline = outline;
        }
    }

    /// `getBorderInsets`: above and below, and at the sides.
    fn insets(&self) -> (f32, f32) {
        match &self.cell {
            Some(cell) if cell.has_border => CELL_INSETS,
            Some(_) => (0., 0.),
            None => (INSETS, INSETS),
        }
    }

    /// An editable combo box edited in an editor, which shows `text`.
    pub fn editable_in(editor: std::rc::Rc<dyn BoxEditor>, items: Vec<SharedString>, text: &str, cx: &mut Context<Self>) -> Self {
        Self::with_editor(items, text, ValueEditor::Editor(editor), cx)
    }

    /// Draws the items in the list as an `EditorComboBoxRenderer`.
    pub fn set_editor_renderer(&mut self) {
        self.renderer = Renderer::Editor;
    }

    fn with_editor(items: Vec<SharedString>, text: &str, editor: ValueEditor, cx: &mut Context<Self>) -> Self {
        let chosen = items.iter().position(|item| item.as_ref() == text);
        let committed = SharedString::from(text.to_owned());
        Self { editor: Some(editor), chosen, committed, ..Self::new(items, chosen.unwrap_or(0), cx) }
    }

    /// An editable combo box showing `component`, with `items` to choose from.
    pub fn with_component(items: Vec<SharedString>, component: EditorComponent, cx: &mut Context<Self>) -> Self {
        Self { component: Some(component), renderer: Renderer::Label, ..Self::new(items, 0, cx) }
    }

    /// Shows another component with other items, also in the list if it is open: that stays as large as it is and has none
    /// selected.
    pub fn set_component(&mut self, items: Vec<SharedString>, component: EditorComponent, cx: &mut Context<Self>) {
        (self.items, self.component) = (items, Some(component));
        if let Some(list) = &self.list {
            let entries = self.entries(cx);
            list.popup.update(cx, |popup, cx| popup.replace_entries(entries, cx));
        }
        cx.notify();
    }

    /// Shows the value in a text field that can't be edited (an editable `ComboBox` whose editor isn't): the item's icon before
    /// its text, `button` after it, and the arrow button divided from the field, a press on which only takes the focus. The list's
    /// rows are a `ColoredListCellRenderer`'s, and its separators lines from side to side.
    pub fn set_fixed_field(&mut self, button: crate::field_extensions::Extension) {
        self.fixed_field = Some(button);
        self.renderer = Renderer::Colored;
    }

    /// Draws the items by a `ColoredListCellRenderer`, their grey texts three blanks after them.
    pub fn set_colored_renderer(&mut self) {
        self.renderer = Renderer::Colored;
    }

    /// The text field of an editable combo box.
    pub fn editor(&self) -> Option<&gpui::Entity<TextField>> {
        self.editor.as_ref().and_then(ValueEditor::text_field)
    }

    /// The editor of a box made with one ([`Self::editable_in`]).
    pub fn box_editor(&self) -> Option<&dyn BoxEditor> {
        match self.editor.as_ref()? {
            ValueEditor::Editor(editor) => Some(&**editor),
            ValueEditor::TextField(_) => None,
        }
    }

    /// Icons to show before the items, by index.
    pub fn set_icons(&mut self, icons: Vec<Option<SharedString>>, cx: &mut Context<Self>) {
        self.icons = icons;
        cx.notify();
    }

    /// A fixed width; by default the box is as wide as its widest item needs.
    /// The box's whole height (`getPreferredSize` overridden), its insets included.
    pub fn set_height(&mut self, height: f32) {
        self.body_height = Some(height - 2. * INSETS);
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    /// The columns of an editor of its own (`JTextField(int)`), whose width it asks for.
    pub fn set_editor_columns(&mut self, columns: usize) {
        self.editor_columns = Some(columns);
    }

    pub fn lay_out(&mut self, width: f32) {
        self.laid_out_width = Some(width);
    }

    /// `JComboBox.setEditable` of a box with an editor. Without it, the renderer draws the selected item, which the editor gets
    /// when it is back.
    pub fn set_editable(&mut self, editable: bool, cx: &mut Context<Self>) {
        if self.is_editable == editable {
            return;
        }
        self.is_editable = editable;
        if let Some(editor) = self.editor.as_ref().filter(|_| editable) {
            let item = self.edited_item(cx).and_then(|item| self.items.get(item)).cloned().unwrap_or_default();
            editor.set_text(&item, cx);
        }
        cx.notify();
    }

    fn shown_editor(&self) -> Option<&ValueEditor> {
        self.editor.as_ref().filter(|_| self.is_editable)
    }

    /// `getSelectedItem` of a box with an editor.
    fn edited_item(&self, cx: &App) -> Option<usize> {
        if self.completed.is_some() { self.completed_item(cx) } else { self.chosen }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        if !enabled {
            self.close_list(cx);
        }
        if let Some(editor) = self.editor.clone() {
            editor.set_enabled(enabled, cx);
        }
        cx.notify();
    }

    /// The items.
    pub fn items(&self) -> &[SharedString] {
        &self.items
    }

    /// Grey text to show after the items, by index.
    pub fn set_secondary(&mut self, secondary: Vec<Option<SharedString>>, cx: &mut Context<Self>) {
        self.secondary = secondary;
        cx.notify();
    }

    /// Draws the items by a `GroupedComboBoxRenderer`, each `max_width` wide (its `maxWidth`).
    pub fn set_grouped_renderer(&mut self, max_width: f32) {
        self.renderer = Renderer::Grouped;
        self.item_width = max_width;
    }

    /// The families the list draws the items in, by index: a font list's own ones.
    pub fn set_families(&mut self, families: Vec<Option<SharedString>>) {
        self.families = families;
    }

    /// Draws the items in a font of their own, in the box and in the list.
    pub fn set_item_font(&mut self, font: gpui::Font, size: gpui::Pixels) {
        self.item_font = Some((font, size));
    }

    /// The font the value is drawn in.
    fn value_font(&self, cx: &App) -> (gpui::Font, gpui::Pixels) {
        let theme = cx.theme();
        self.item_font.clone().unwrap_or_else(|| (crate::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size))
    }

    /// Shows the items by a `LeftRightRenderer`, with these at their right ends.
    pub fn set_ends(&mut self, ends: Vec<ItemEnd>, cx: &mut Context<Self>) {
        self.ends = ends;
        cx.notify();
    }

    /// Items with something at their ends keep the list's background in the closed box, all but the ends, as those of a renderer that
    /// sets it itself do (`ImplementationViewComponent.createRenderer`).
    pub fn keep_list_background(&mut self) {
        self.on_list_background = true;
    }

    /// An item in the list.
    fn left_right_row(&self, index: usize, cx: &App) -> Option<LeftRightRow> {
        Some(LeftRightRow {
            icon: self.icons.get(index).cloned().flatten(),
            text: self.items.get(index)?.clone(),
            grey: self.secondary.get(index).cloned().flatten(),
            end: self.ends.get(index)?.clone(),
            height: popup_row(cx),
            background: if self.on_list_background { cx.theme().color_or("List.background", 0x26282C) } else { list_background(cx) },
            selected: false,
        })
    }

    /// The items' looks, by index.
    pub fn set_styles(&mut self, styles: Vec<ItemStyle>, cx: &mut Context<Self>) {
        self.styles = styles;
        cx.notify();
    }

    /// Makes room for a text that no item shows. IntelliJ measures items while the box has no size yet with only the
    /// first [`MIN_LENGTH`] characters of values that are strings, which their renderer then may not know
    /// (`ComboBoxWithWidePopup.AdjustingListCellRenderer`).
    pub fn set_measured(&mut self, value: &str) {
        self.measured = Some(shortened(value));
    }

    pub fn set_items(&mut self, items: Vec<SharedString>, selected: usize, cx: &mut Context<Self>) {
        self.items = items;
        self.selected = selected.min(self.items.len().saturating_sub(1));
        cx.notify();
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    fn selected_index(&self) -> Option<usize> {
        Some(self.selected).filter(|index| self.component.is_none() && *index < self.items.len())
    }

    /// The selected item (`getItem`): in an editable box the text last committed, whatever has been typed since.
    pub fn item(&self, cx: &App) -> SharedString {
        if self.editor.is_some() { self.committed.clone() } else { self.selected_text(cx) }
    }

    /// The value: an editable box's editor text, else the selected item.
    pub fn selected_text(&self, cx: &App) -> SharedString {
        match &self.editor {
            Some(editor) => editor.text(cx).into(),
            None => {
                let item = self.items.get(self.selected).or(self.cell.as_ref().map(|cell| &cell.value));
                item.cloned().unwrap_or_default()
            }
        }
    }

    pub fn set_selected(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.items.len() && index != self.selected {
            self.selected = index;
            cx.notify();
        }
    }

    /// The preferred width (`BasicComboBoxUI.getMinimumSize` with `DarculaComboBoxUI`): the
    /// renderer's widest item (`getDisplaySize`, a `listCellRenderer` row: the text, and a grey
    /// text after the row's 6 pixel gap) with the padding (`ComboBox.padding`, 9 left and 6 right),
    /// the insets (3 each side) and the arrow button (`Component.arrowAreaWidth` and the right
    /// inset); at least the minimum width (`ComboBox.minimumSize`, 49) with the left inset and the
    /// arrow button.
    /// An item's text width as its renderer measures it: a `listCellRenderer` row's text is a
    /// `SimpleColoredComponent`, as wide as its `TextLayout` rounded up; a label renderer's is a
    /// `JLabel`, `FontMetrics.stringWidth`.
    fn text_width(&self, text: &str, font: &gpui::Font, size: gpui::Pixels, window: &Window) -> f32 {
        match self.renderer {
            Renderer::ListCellRenderer | Renderer::Grouped | Renderer::Colored => {
                crate::text_metrics::java_text_width(text, font, size, window).ceil()
            }
            Renderer::Simple | Renderer::Default | Renderer::Label | Renderer::Editor => {
                f32::from(java_string_width(text, font, size, window))
            }
        }
    }

    pub fn preferred_width(&self, window: &Window, cx: &App) -> f32 {
        if self.width > 0. { self.width } else { self.natural_width(window, cx) }
    }

    /// The text its natural width comes from, whatever its items (`JComboBox.setPrototypeDisplayValue`). It counts in full
    /// only where the box is measured once it is `laid_out`.
    pub fn set_prototype(&mut self, text: &'static str, laid_out: bool) {
        self.prototype = Some(if laid_out { text.into() } else { shortened(text) });
    }

    /// The width its items and its editor ask for (`DarculaComboBoxUI.getPreferredSize`), whatever one was set.
    pub fn natural_width(&self, window: &Window, cx: &App) -> f32 {
        self.items_width(window, cx).max(self.editor_width(window, cx))
    }

    /// The width a text field in it asks for (`getSizeWithButton`): its columns' or, as `createEditor` leaves it without any, its
    /// text's, with the padding, the insets and the arrow button's area.
    fn editor_width(&self, window: &Window, cx: &App) -> f32 {
        let Some(editor) = self.editor().filter(|_| self.cell.is_none()) else {
            return 0.;
        };
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        let text = match self.editor_columns {
            // `JTextField.getColumnWidth`.
            Some(columns) => columns as f32 * width("m"),
            None => width(editor.read(cx).text()),
        };
        let padding = padding(cx);
        let insets = self.flat.map_or(2. * INSETS, |flat| flat.outer.1 + flat.outer.3);
        text + insets + f32::from(padding.left + padding.right) + theme.int("Component.arrowAreaWidth", 23) as f32
    }

    /// The width its items ask for (`BasicComboBoxUI.getMinimumSize`).
    fn items_width(&self, window: &Window, cx: &App) -> f32 {
        if self.prototype.is_some() {
            return self.label_renderer_width(0., 0., window, cx);
        }
        if !self.ends.is_empty() {
            let rows = (0..self.items.len()).filter_map(|index| self.left_right_row(index, cx));
            let widest = rows.map(|row| row.preferred_width(window, cx)).fold(0., f32::max);
            return self.width_around(widest, popup_row(cx), cx);
        }
        match self.renderer {
            Renderer::Simple => return self.label_renderer_width(SIMPLE_RENDERER_PADDING_X, SIMPLE_RENDERER_PADDING_Y, window, cx),
            Renderer::Default | Renderer::Label => return self.label_renderer_width(0., 0., window, cx),
            Renderer::Editor => return self.label_renderer_width(BASIC_RENDERER_BORDER, BASIC_RENDERER_BORDER, window, cx),
            // Its item is as tall as a row (`GroupedComboBoxRenderer.layout`).
            Renderer::Grouped => return self.width_around(self.item_width, popup_row(cx), cx),
            Renderer::Colored => return self.colored_width(window, cx),
            Renderer::ListCellRenderer => {}
        }
        let (font, size) = self.value_font(cx);
        let text = |text: &str| self.text_width(text, &font, size, window);
        let display = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let icon = if self.icons.get(index).is_some_and(Option::is_some) { ICON_SIZE + lcr_row::GAP } else { 0. };
                icon + match self.secondary.get(index).cloned().flatten() {
                    Some(secondary) => text(item) + lcr_row::GAP + text(&secondary),
                    None => text(item),
                }
            })
            .chain(self.measured.iter().map(|value| text(value)))
            .fold(0., f32::max);
        // A `SimpleColoredComponent` with a pixel above and below, and `LcrRowImpl.applyCellConstraints`' pixel above it.
        let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
        self.width_around(display, metrics.height as f32 + 2. + 1., cx)
    }

    /// The width with a `ColoredListCellRenderer`, whose rows are at least as tall as a list's (`UIUtil.updateListRowHeight`).
    fn colored_width(&self, window: &Window, cx: &App) -> f32 {
        use crate::colored_text::{ICON_TEXT_GAP, TEXT_BORDER};
        let (font, size) = self.value_font(cx);
        let widest = self.items.iter().enumerate().map(|(index, item)| {
            let icon = if self.icons.get(index).is_some_and(Option::is_some) { ICON_SIZE + ICON_TEXT_GAP } else { 0. };
            let secondary = self.secondary.get(index).cloned().flatten();
            let text = secondary.map_or(self.text_width(item, &font, size, window), |secondary| {
                let start = crate::list_popup::colored_comment_x(item, &font, size, window);
                (start + crate::text_metrics::java_text_width(&secondary, &font, size, window)).ceil()
            });
            icon + text
        });
        let around = 2. * (crate::list_popup::COLORED_CELL_PADDING + TEXT_BORDER);
        self.width_around(widest.fold(0., f32::max) + around, popup_row(cx), cx)
    }

    /// `BasicComboBoxUI.getMinimumSize` around items of a size: a square arrow button, as wide as they are tall inside the
    /// padding, then `getSizeWithButton`'s padding once more. The UI DSL's grid, which has these renderers' combo boxes, gives
    /// them their minimum size at least.
    fn width_around(&self, width: f32, height: f32, cx: &App) -> f32 {
        let padding = padding(cx);
        let (left, right) = (f32::from(padding.left), f32::from(padding.right));
        let arrow_button = height + f32::from(padding.top + padding.bottom);
        let width = width + left + right + 2. * INSETS + arrow_button + left;
        if self.may_be_narrow { width } else { width.max(minimum_width(cx)) }
    }

    /// The preferred width with a label renderer (`DarculaComboBoxUI.getSizeWithButton` over
    /// `BasicComboBoxUI.getMinimumSize`): the renderer's widest item inside its border (a
    /// `SimpleListCellRenderer`'s list cell paddings, `UIUtil.getListCellHPadding` and
    /// `getListCellVPadding`; none for `DarculaComboBoxRenderer`), with the combo's padding
    /// (`ComboBox.padding`, `getDisplaySize`), the insets and a square arrow button as wide as that
    /// is tall (`ComboBox.squareButton`), then the padding's left once more.
    fn label_renderer_width(&self, cell_padding_x: f32, cell_padding_y: f32, window: &Window, cx: &App) -> f32 {
        let theme = cx.theme();
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let size = theme.ui_font_size;
        let metrics = FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx);
        let width = |text: &str| f32::from(java_string_width(text, &font, size, window));
        let text = match &self.prototype {
            Some(prototype) => width(prototype),
            None => self.items.iter().map(|item| width(item)).fold(0., f32::max),
        };
        // `getDisplaySize`: an editor counts too, and an `EditorTextField` is taller than the renderer.
        let editor_height = if self.completed.is_some() { (metrics.height + 2 * EDITOR_FIELD_INSET) as f32 } else { 0. };
        let component = self.component.as_ref().map(|component| (component.size)(window, cx)).unwrap_or_default();
        let renderer_width = (text + 2. * cell_padding_x).max(component.width);
        let renderer_height = (metrics.height as f32 + 2. * cell_padding_y).max(editor_height).max(component.height);
        let padding = padding(cx);
        let (pad_top, pad_left, pad_bottom, pad_right) =
            (f32::from(padding.top), f32::from(padding.left), f32::from(padding.bottom), f32::from(padding.right));
        let display_width = renderer_width + pad_left + pad_right;
        let display_height = renderer_height + pad_top + pad_bottom;
        // `getSizeWithButton`: the insets, then the square arrow button and the left padding again.
        let insets = self.flat.map_or(2. * INSETS, |flat| flat.outer.1 + flat.outer.3);
        (display_width + insets + display_height + pad_left).max(least_width(insets, cx))
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::Down, window, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::Up, window, cx);
    }

    fn select_first(&mut self, _: &SelectFirst, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::First, window, cx);
    }

    fn select_last(&mut self, _: &SelectLast, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::Last, window, cx);
    }

    fn select_page_down(&mut self, _: &SelectPageDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::PageDown, window, cx);
    }

    fn select_page_up(&mut self, _: &SelectPageUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(Move::PageUp, window, cx);
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.end_search(cx);
        // It only closes an editable box's list (`ComboBox.isEnterSelectablePopup`).
        if self.component.is_some() && self.list.is_some() {
            return self.close_list(cx);
        }
        if !self.list_named_key("enter", window, cx) {
            cx.propagate();
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.list_named_key("escape", window, cx) {
            cx.propagate();
        }
    }

    fn toggle_popup(&mut self, _: &TogglePopup, window: &mut Window, cx: &mut Context<Self>) {
        if !self.move_in_search("down", cx) {
            self.toggle_list(window, cx);
        }
    }

    fn toggle_popup_up(&mut self, _: &TogglePopupUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.move_in_search("up", cx) {
            self.toggle_list(window, cx);
        }
    }

    fn toggle_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.list {
            // A space goes on with the pattern typed.
            Some(list) if list.popup.read(cx).is_searching() => {
                let space = gpui::Keystroke { key: "space".to_owned(), key_char: Some(" ".to_owned()), ..Default::default() };
                self.list_key(&space, window, cx);
            }
            Some(_) => self.close_list(cx),
            None => self.open(window, cx),
        }
    }

    /// Space, which an editable box leaves to its editor, and one with a speed search to that. In a cell it takes the item that the
    /// list has selected, or that the box has.
    fn space_popup(&mut self, _: &SpacePopup, window: &mut Window, cx: &mut Context<Self>) {
        match self.component {
            _ if self.cell.is_some() => {
                if self.list.is_some() {
                    self.list_named_key("enter", window, cx);
                } else {
                    self.end_in_cell(window, cx);
                }
            }
            Some(_) => cx.propagate(),
            None if self.can_search() => cx.propagate(),
            None => self.toggle_list(window, cx),
        }
    }

    /// The editor's keys (`BasicComboBoxUI`'s actions on an editable combo box): Down opens the
    /// popup or moves down in it, Up moves up in it; Enter and Escape choose or close while it is
    /// open, and otherwise go on to the dialog.
    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        let to = Move::of_action(&action.id);
        let Some(list) = &self.list else {
            if to == Some(Move::Down) {
                return self.open(window, cx);
            }
            if action.id == "EditorEnter" {
                self.commit_text(cx);
            }
            return cx.propagate();
        };
        if let Some(to) = to {
            return self.move_to(to, window, cx);
        }
        // Enter only closes a Swing popup (`ComboBox.isEnterSelectablePopup`), but in a cell it chooses the item selected.
        let chooses = self.popup == PopupKind::List || self.cell.is_some();
        match action.id.as_ref() {
            "EditorEnter" if chooses && list.popup.read(cx).selected_id().is_some() => {
                self.list_named_key("enter", window, cx);
            }
            "EditorEnter" | "EditorEscape" => self.close_list(cx),
            _ => cx.propagate(),
        }
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus_handle(cx);
        window.focus(&focus, cx);
        self.select_with_focus(index, window, cx);
    }

    /// Chooses an item. What has the focus of the two keeps it, though choosing may show the editor in the box's place.
    fn select_with_focus(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus_handle(cx);
        self.select_item(index, cx);
        let shown = self.focus_handle(cx);
        if shown != focus && focus.is_focused(window) {
            window.focus(&shown, cx);
        }
        self.end_in_cell(window, cx);
    }

    /// A choice ends the editing of its cell.
    /// Hands on the press that started the editing: on the arrow, or anywhere on a box without an editor, it opens the list.
    fn press_in_cell(&mut self, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.bounds.get();
        if self.shown_editor().is_none() || position.x >= bounds.right() - px(ARROW_AREA_WIDTH + self.insets().1) {
            self.open_by_press(window, cx);
            self.pressed = self.list.is_some();
        }
    }

    fn end_in_cell(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(chosen) = self.cell.as_ref().map(|cell| cell.chosen.clone()) {
            window.defer(cx, move |window, cx| chosen(window, cx));
        }
    }

    /// `setSelectedIndex`.
    fn select_item(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.kinds.is_empty() {
            let is_another = index != self.selected || self.is_editable;
            self.select_kind(index, cx);
            if is_another {
                cx.emit(ComboBoxEvent::Changed(index));
            }
            return;
        }
        self.chosen = Some(index);
        if let (Some(editor), Some(item)) = (self.editor.clone(), self.items.get(index)) {
            let item = item.clone();
            self.committed = item.clone();
            if let Some(completed) = &mut self.completed {
                completed.item = Some(index);
                editor.swap_text(&item, cx);
            } else {
                editor.set_text(&item, cx);
            }
        }
        if self.component.is_some() {
            cx.emit(ComboBoxEvent::Changed(index));
        } else if index != self.selected {
            self.selected = index;
            cx.emit(ComboBoxEvent::Changed(index));
        }
        cx.notify();
    }
}

impl ComboBox {
    /// What is under the value of a box in a cell: its background, and its border (`DarculaUIUtil.paintCellEditorBorder`).
    fn cell_body(&self, editable: bool, focused: bool, background: Hsla, radius: gpui::Pixels, cx: &App) -> gpui::Div {
        let cell = self.cell.as_ref().expect("a box in a cell");
        let body = div().absolute().inset_0();
        if editable {
            // The whole cell has the editor's background.
            let ring = crate::form::outline_ring(cell.outline, focused, cx).filter(|_| cell.has_border);
            return body.bg(background).children(ring.map(|ring| div().absolute().inset_0().border(px(CELL_BORDER)).border_color(ring)));
        }
        let (above, sides) = CELL_INSETS;
        let fill = |above: f32, sides: f32| div().absolute().top(px(above)).bottom(px(above)).left(px(sides)).right(px(sides));
        let ring = crate::form::outline_ring(cell.outline, focused, cx).filter(|_| cell.has_border);
        let body = body.bg(crate::current_theme::table::background(cx.theme()));
        if cell.has_border {
            let frame = ring.map(|ring| div().absolute().inset_0().border(px(CELL_BORDER)).border_color(ring));
            // `DarculaNewUIUtil.fillInsideComponentBorder`: a little smaller than the insets leave it.
            return body.child(fill(above + 0.5, sides + 0.5).rounded(radius).bg(background)).children(frame);
        }
        // `getOuterShape`, and the renderer's own background over it (`rectangleForCurrentValue`), as wide as it leaves the arrow's.
        let padding = padding(cx);
        let value = fill(f32::from(padding.top), 0.).left(padding.left).right(px(ARROW_AREA_WIDTH));
        body.child(fill(INSETS, INSETS).rounded(radius).bg(background)).child(value.bg(background))
    }

    fn pressed_anywhere(&self, cx: &mut App) {
        if let Some(completed) = &self.completed {
            (completed.on_press)(cx);
        }
    }
}

struct Colors {
    background: Hsla,
    border: Hsla,
    focus: Hsla,
    text: Hsla,
}

impl Render for ComboBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `BasicComboBoxUI`'s focus listener: an editor that loses the focus commits its text.
        if let Some(editor) = self.editor.as_ref().filter(|editor| !editor.focus_handle(cx).is_focused(window))
            && let text = editor.text(cx)
            && text != self.committed.as_ref()
        {
            self.committed = text.into();
            // For its owner to see (`item`); not while drawing, when gpui drops it.
            let this = cx.weak_entity();
            cx.defer(move |cx| _ = this.update(cx, |_, cx| cx.notify()));
        }
        if let Some(position) = self.cell.as_mut().and_then(|cell| cell.pressed.take()) {
            // Once it has its place.
            let this = cx.weak_entity();
            window.defer(cx, move |window, cx| _ = this.update(cx, |this, cx| this.press_in_cell(position, window, cx)));
        }
        let width = self.laid_out_width.unwrap_or_else(|| self.preferred_width(window, cx));
        let flat = self.flat;
        let (inset_above, insets) = self.insets();
        // The geometry: a flat combo box's body inside its outer insets, its arrow button the
        // arrow area and its right inset (`DarculaComboBoxUI.getArrowButtonPreferredSize`).
        let body_height = self.body_height.unwrap_or_else(|| body_height(cx));
        let radius = px(cx.theme().int("Component.arc", 8) as f32 / 2.);
        let padding = padding(cx);
        let value_padding = gpui::Edges {
            top: f32::from(padding.top),
            right: padding.right.into(),
            bottom: padding.bottom.into(),
            left: padding.left.into(),
        };
        let height = flat.map_or(body_height + 2. * inset_above, |flat| flat.height(cx));
        let arrow_width = flat.map_or(ARROW_AREA_WIDTH + insets, |flat| ARROW_AREA_WIDTH + flat.outer.3);
        let (body_left, body_top) = flat.map_or((insets, inset_above), |flat| (flat.outer.1, flat.outer.0));
        let body_width = flat.map_or(width - 2. * insets, |flat| width - flat.outer.1 - flat.outer.3);
        let value_x = flat.map_or(insets + value_padding.left, |flat| flat.outer.1 + value_padding.left);
        // `layoutEditor`: a component as tall as it prefers, in the middle of `rectangleForCurrentValue`.
        let component = self.component.clone().map(|component| {
            let rect_height = body_height - 2. * value_padding.top;
            let tall = (component.size)(window, cx).height.min(rect_height);
            let left = insets + value_padding.left;
            let wide = width - arrow_width - left - value_padding.right;
            let top = insets + value_padding.top + ((rect_height - tall) / 2.).floor();
            div().absolute().left(px(left)).top(px(top)).w(px(wide)).h(px(tall)).child((component.draw)(wide, window, cx))
        });
        let theme = cx.theme();
        let editable = self.shown_editor().is_some() || self.component.is_some() || self.fixed_field.is_some();
        let colors = Colors {
            // An editable box shows its editor's background (`DarculaComboBoxUI.paint`).
            background: if self.enabled && self.fixed_field.is_some() {
                theme.color_or("TextField.inactiveBackground", 0x191A1C)
            } else if self.enabled && self.component.is_some() {
                theme.color_or("Panel.background", 0x191A1C)
            } else if self.enabled && editable {
                theme.color_or("TextField.background", 0x191A1C)
            } else if self.enabled {
                theme.color_or("ComboBox.nonEditableBackground", 0x26282C)
            } else {
                theme.color_or("ComboBox.disabledBackground", 0x191A1C)
            },
            border: if self.enabled {
                theme.color_or("Component.borderColor", 0x40434A)
            } else {
                theme.color_or("Component.disabledBorderColor", 0x33353B)
            },
            focus: theme.color_or("Component.focusColor", 0x3871E1),
            text: if self.enabled {
                theme.color_or("ComboBox.foreground", 0xD1D3D9)
            } else {
                theme.color_or("ComboBox.disabledForeground", 0x4C4F56)
            },
        };
        let (font, size) = self.value_font(cx);
        let metrics = FontMetrics::new(&font.family, size, font.weight, cx);
        let editor_focused = self.editor.as_ref().is_some_and(|editor| editor.has_focus(window, cx));
        let focused = self.enabled && ((self.focus_handle.is_focused(window) && window.is_window_active()) || self.open || editor_focused);
        // The current value's renderer (a `JLabel`) fills `rectangleForCurrentValue`: inside the
        // insets and `ComboBox.padding` (1 above and below), its text centered as Swing centers.
        let value_baseline = match self.item_font {
            // `SimpleColoredComponent.getTextBaseLine`, which is the label's in the UI's font.
            Some(_) => body_top as i32 + 1 + metrics.colored_component_baseline(body_height as i32 - 2),
            None => metrics.label_baseline(body_top as i32 + 1, body_height as i32 - 2),
        };
        let grey = theme.color_or("Label.infoForeground", 0x73767C);
        let background = if self.on_list_background { theme.color_or("List.background", 0x26282C) } else { colors.background };
        // An item's grey text follows its text after `listCellRenderer`'s gap.
        let secondary_x = |index: usize, x: f32| -> Option<(SharedString, f32)> {
            let secondary = self.secondary.get(index).cloned().flatten()?;
            let item = self.items.get(index)?;
            if self.renderer == Renderer::Colored {
                return Some((secondary, x + crate::list_popup::colored_comment_x(item, &font, size, window)));
            }
            Some((secondary, x + self.text_width(item, &font, size, window) + lcr_row::GAP))
        };
        let text = |text: SharedString, x: f32, baseline: i32, color: Hsla| {
            div()
                .absolute()
                .left(px(x))
                .top(metrics.top_for_baseline(baseline))
                .h(metrics.line_height())
                .line_height(metrics.line_height())
                .font(font.clone())
                .text_size(size)
                .text_color(color)
                .whitespace_nowrap()
                .child(text)
        };

        // The body: filled inside the ring (`DarculaNewUIUtil`), which is two pixels in the
        // focus color when focused.
        // An error's outline takes the ring's place, focused or not (`paintBorder`).
        let outline = crate::form::outline_ring(self.error.then_some(crate::form::Outline::Error), focused, cx);
        let ring = if let Some(outline) = outline {
            div()
                .absolute()
                .left(px(insets - 1.))
                .top(px(insets - 1.))
                .w(px(width - 2. * insets + 2.))
                .h(px(body_height + 2.))
                .border_2()
                .border_color(outline)
        } else {
            div()
                .absolute()
                .left(px(insets))
                .top(px(insets))
                .w(px(width - 2. * insets))
                .h(px(body_height))
                .border_1()
                .border_color(colors.border)
        };
        let body = match flat {
            // `FlatComboBoxUI`: the parent's background over the whole box, the body filled square,
            // and its lines: the top and bottom always, the sides it asks for. Focused, the
            // outline's two pixels go around the whole box with the focused border color's line
            // inside them (`paintOutlineBorder` and the 1 pixel ring at 2).
            Some(flat) => {
                let panel = theme.color_or("Panel.background", 0x191A1C);
                let line = |div: gpui::Div| div.absolute().bg(colors.border);
                let mut body = div().absolute().inset_0().bg(panel).child(
                    div().absolute().left(px(body_left)).top(px(body_top)).w(px(body_width)).h(px(body_height)).bg(colors.background),
                );
                if self.error {
                    // `paintOutlineBorder` alone, in the error color: the outline's three pixels.
                    let color = if focused {
                        theme.color_or("Component.errorFocusColor", 0xC54E58)
                    } else {
                        theme.color_or("Component.inactiveErrorFocusColor", 0x6D3136)
                    };
                    body = body.child(div().absolute().inset_0().rounded(px(2.)).border(px(3.)).border_color(color));
                } else if focused {
                    let inner = theme.color_or("Component.focusedBorderColor", 0x191A1C);
                    body = body.child(div().absolute().inset_0().rounded(px(2.)).border_2().border_color(colors.focus)).child(
                        div().absolute().left(px(2.)).top(px(2.)).w(px(width - 4.)).h(px(height - 4.)).border_1().border_color(inner),
                    );
                } else {
                    body = body
                        .child(line(div()).left(px(body_left)).top(px(body_top)).w(px(body_width)).h(px(1.)))
                        .child(line(div()).left(px(body_left)).top(px(body_top + body_height - 1.)).w(px(body_width)).h(px(1.)))
                        .when(flat.left, |body| body.child(line(div()).left(px(body_left)).top(px(body_top)).w(px(1.)).h(px(body_height))))
                        .when(flat.right, |body| {
                            body.child(line(div()).left(px(body_left + body_width - 1.)).top(px(body_top)).w(px(1.)).h(px(body_height)))
                        });
                }
                body
            }
            None if self.cell.is_some() => self.cell_body(editable, focused, colors.background, radius, cx),
            None => div()
                .absolute()
                .inset_0()
                .child(
                    div()
                        .absolute()
                        .left(px(insets))
                        .top(px(insets))
                        .w(px(width - 2. * insets))
                        .h(px(body_height))
                        .rounded(radius)
                        .bg(colors.background),
                )
                .child(ring.rounded(radius)),
        };
        let mut combo = div()
            .id("combo")
            .key_context(if self.can_search() { KEY_CONTEXTS } else { "ComboBox" })
            // Tab goes to an editable box's field, and passes over a disabled box and one with a component.
            .track_focus(&self.focus_handle.clone().tab_stop(self.enabled && !editable))
            .map(|combo| Self::with_copy_keys(combo, cx))
            .map(crate::press::left_focuses)
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .child(body)
            .child(div().absolute().left_0().top_0().w(px(width - arrow_width)).h(px(height)).overflow_hidden().map(|area| {
                match self.shown_editor() {
                    None if component.is_some() => area.children(component),
                    Some(editor) => {
                        // `DarculaComboBoxUI.layoutEditor`: `rectangleForCurrentValue` (inside the
                        // insets and `ComboBox.padding`), as tall as the editor prefers, which
                        // for a borderless text field is the font's height, and centered in it.
                        let rect_height = (body_height - 2. * value_padding.top) as i32;
                        let (above, side) = editor.insets();
                        let (top, height) = match editor {
                            // As tall as a line inside the editor's border.
                            ValueEditor::Editor(_) => {
                                let editor_height = metrics.height as f32 + 2. * above;
                                (((rect_height as f32 - editor_height) / 2.).floor() + above, metrics.height)
                            }
                            ValueEditor::TextField(field) => {
                                let height = metrics.height;
                                // A text field as tall as its font draws its text at the
                                // ascent (`FieldView.adjustAllocation`).
                                let ascent = metrics.ascent;
                                if field.read(cx).baseline() != Some(ascent) {
                                    field.update(cx, |field, _| field.set_baseline(Some(ascent)));
                                }
                                (((rect_height - height) / 2).max(0) as f32, height)
                            }
                        };
                        let (top, height) = (body_top + value_padding.top + top, px(height as f32));
                        let right = flat.map_or(0., |flat| flat.outer.3) + value_padding.right + side;
                        let left = value_x + side;
                        area.child(
                            div()
                                .absolute()
                                .left(px(left))
                                .top(px(top))
                                // `rectangleForCurrentValue` takes the left inset off the arrow button's width, which has the right one.
                                .w(px(width - arrow_width - left - right + flat.map_or(0., |flat| flat.outer.1)))
                                .h(height)
                                .child(editor.draw()),
                        )
                    }
                    None if let Some(button) = &self.fixed_field => {
                        use crate::field_extensions::{self, Extension};
                        let icon =
                            Extension { icon: self.icons.get(self.selected).cloned().flatten(), before_text: true, ..Extension::plain() };
                        // `rectangleForCurrentValue`, in the middle of which the field is as tall as its font or its icons, and its
                        // text in the middle of that.
                        let (above, wide) = (body_top + value_padding.top, width - arrow_width - value_x - value_padding.right);
                        let extensions = [button.clone(), icon];
                        let margins = gpui::Edges::all(px(0.));
                        let layout = field_extensions::layout(wide, body_height - 2. * value_padding.top, 0., margins, &extensions);
                        let line_top = ((body_height - 2. * value_padding.top) as i32 - metrics.height) / 2;
                        let baseline = above as i32 + line_top.max(0) + metrics.ascent;
                        let holders = extensions.iter().zip(&layout.holders).enumerate().filter_map(|(index, (extension, holder))| {
                            let holder = field_extensions::Holder {
                                x: value_x + holder.x,
                                y: above + holder.y,
                                icon_x: value_x + holder.icon_x,
                                icon_y: above + holder.icon_y,
                                ..*holder
                            };
                            field_extensions::render_holder(("combo-field", index), extension, holder)
                        });
                        let shown = div()
                            .absolute()
                            .left(px(value_x + layout.text_left))
                            .top_0()
                            .w(px((wide - layout.text_left - layout.text_right).max(0.)))
                            .h(px(height))
                            .overflow_hidden()
                            .child(text(self.selected_text(cx), 0., baseline, colors.text));
                        area.child(shown).children(holders.collect::<Vec<_>>())
                    }
                    // `rectangleForCurrentValue`.
                    None if !self.ends.is_empty() => {
                        let height = body_height - 2. * value_padding.top;
                        let row = self.left_right_row(self.selected, cx).map(|row| LeftRightRow { height, background, ..row });
                        area.child(
                            div().absolute().left(px(value_x)).right_0().top(px(body_top + value_padding.top)).h(px(height)).children(row),
                        )
                    }
                    None if self.editor.is_some() => {
                        let item = self.edited_item(cx).and_then(|item| self.items.get(item)).cloned().unwrap_or_default();
                        area.child(text(item, value_x + self.renderer.text_inset(), value_baseline, colors.text))
                    }
                    None => {
                        let icon = self.icons.get(self.selected).cloned().flatten();
                        let value_x = value_x + self.renderer.text_inset();
                        let text_x = match (self.renderer, icon.is_some()) {
                            // `SimpleColoredComponent.doPaintText`.
                            (Renderer::Colored, true) => {
                                value_x + ICON_SIZE + crate::colored_text::ICON_TEXT_GAP + crate::colored_text::TEXT_BORDER
                            }
                            (Renderer::Colored, false) => value_x + crate::colored_text::TEXT_BORDER,
                            (_, true) => value_x + ICON_SIZE + lcr_row::GAP,
                            (_, false) => value_x,
                        };
                        let style = self.styles.get(self.selected);
                        let disabled = style.is_some_and(|style| style.disabled);
                        let own_color = style.and_then(|style| style.color).or(disabled.then_some(grey));
                        let color = own_color.filter(|_| self.enabled).unwrap_or(colors.text);
                        area.children(icon.map(|icon| {
                            div()
                                .absolute()
                                .left(px(value_x))
                                .top(px((height - ICON_SIZE) / 2.))
                                .child(crate::icon(icon).disabled(!self.enabled || disabled))
                        }))
                        .child(
                            text(self.selected_text(cx), text_x, value_baseline, color)
                                .when(style.is_some_and(|style| style.bold), |text| text.font_weight(gpui::FontWeight::SEMIBOLD)),
                        )
                        .children(
                            secondary_x(self.selected, text_x)
                                .map(|(secondary, x)| text(secondary, x, value_baseline, if self.enabled { grey } else { colors.text })),
                        )
                    }
                }
            }))
            // The arrow button's background shows around a component's only: a text field has the same.
            .when(self.component.is_some(), |combo| {
                let name = if self.enabled { "ComboBox.ArrowButton.background" } else { "Panel.background" };
                let color = cx.theme().color_or(name, 0x191A1C);
                combo.child(arrow_background(width - arrow_width, arrow_width, height, color, cx))
            })
            // An editable box's arrow area is a button, divided from the editor by a line; a flat
            // box paints neither (`myPaintArrowButton` false).
            .when(editable && flat.is_none(), |combo| {
                combo.child(
                    div()
                        .absolute()
                        .left(px(width - ARROW_AREA_WIDTH - insets))
                        .top(px(DIVIDER_INSET))
                        .w(px(1.))
                        .h(px(height - 2. * DIVIDER_INSET))
                        .bg(colors.border),
                )
            })
            .map(|combo| match flat {
                Some(_) => combo.child(flat_chevron(width - arrow_width, arrow_width, height, self.enabled, cx)),
                None => combo.child(
                    div()
                        .absolute()
                        .left(px(width - arrow_width + ((arrow_width - ARROW_RECT_INSET - ICON_SIZE) / 2.).floor()))
                        .top(px(ARROW_RECT_INSET + ((height - 2. * ARROW_RECT_INSET - ICON_SIZE) / 2.).floor() + CHEVRON_SHIFT))
                        .child(crate::icon("expui/general/chevronDown.svg").disabled(!self.enabled)),
                ),
            });
        if self.enabled {
            combo = combo
                .on_action(cx.listener(Self::select_next))
                .on_action(cx.listener(Self::select_previous))
                .on_action(cx.listener(Self::select_first))
                .on_action(cx.listener(Self::select_last))
                .on_action(cx.listener(Self::select_page_down))
                .on_action(cx.listener(Self::select_page_up))
                .on_action(cx.listener(Self::confirm))
                .on_action(cx.listener(Self::cancel))
                .on_action(cx.listener(Self::toggle_popup))
                .on_action(cx.listener(Self::toggle_popup_up))
                .on_action(cx.listener(Self::space_popup));
            let toggle = cx.listener(|this: &mut Self, _: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                let focus = this.focus_handle(cx);
                window.focus(&focus, cx);
                // The box around an editor would take the focus from it.
                window.prevent_default();
                if this.list.is_some() {
                    this.close_list(cx);
                } else {
                    this.open_by_press(window, cx);
                    this.pressed = this.list.is_some();
                }
            });
            if let Some(editor) = self.shown_editor().cloned() {
                // The editor takes the presses on its text; the box around it opens the popup too (`BasicComboPopup.Handler`).
                combo = combo.on_action(cx.listener(Self::perform));
                // `ComboBox.MyEditor`: Enter selects what is typed, and then presses the dialog's default button.
                combo = combo.capture_action(cx.listener(|this, _: &crate::dialog::ConfirmDialog, _, cx| {
                    if this.list.is_none() {
                        this.commit_text(cx);
                    }
                }));
                combo = combo.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    if !editor.covers(event.position, cx) {
                        toggle(event, window, cx);
                    }
                });
            } else if self.fixed_field.is_some() {
                // The field takes the presses on it, and hands the focus to the box.
                let (field, this) = (self.bounds.clone(), cx.weak_entity());
                combo = combo.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    if event.position.x >= field.get().right() - px(arrow_width) {
                        return toggle(event, window, cx);
                    }
                    // `cancelOnClickOutside`.
                    _ = this.update(cx, |this, cx| this.close_list(cx));
                });
            } else {
                combo = combo.on_mouse_down(MouseButton::Left, toggle);
            }
        }
        let (bounds, this, is_open) = (self.bounds.clone(), cx.weak_entity(), self.list.is_some());
        let track = move |_, _: (), window: &mut Window, _: &mut App| {
            if !is_open {
                return;
            }
            let dragged = this.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture && event.pressed_button == Some(MouseButton::Left) {
                    dragged.update(cx, |this, cx| this.drag_to(event.position, window, cx)).ok();
                }
            });
            let released = this.clone();
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Capture && event.button == MouseButton::Left {
                    released.update(cx, |this, cx| this.release_at(event.position, window, cx)).ok();
                }
            });
            // The wheel outside a menu closes it (`BasicPopupMenuUI.MouseGrabber`).
            let scrolled = this.clone();
            window.on_mouse_event(move |_: &gpui::ScrollEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    scrolled
                        .update(cx, |this, cx| {
                            if this.popup == PopupKind::Swing {
                                this.close_list(cx);
                            }
                        })
                        .ok();
                }
            });
        };
        combo = combo
            .child(gpui::canvas(move |area, _, _| bounds.set(area), track).absolute().top_0().left_0().size_full())
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let taken = match this.popup {
                    PopupKind::List if this.list.is_some() => this.list_key(&event.keystroke, window, cx),
                    // The speed search goes on from the item that the letter chose.
                    _ if this.enabled => this.type_letter(&event.keystroke, window, cx) && !this.can_search(),
                    _ => false,
                };
                if taken {
                    cx.stop_propagation();
                }
            }))
            // `cancelOnClickOutside`.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.close_list(cx);
                this.pressed_anywhere(cx);
            }))
            .when(self.completed.is_some(), |combo| combo.capture_any_mouse_down(cx.listener(|this, _, _, cx| this.pressed_anywhere(cx))));
        if !self.can_search() {
            return combo.into_any_element();
        }
        let popup = self.render_search_popup(self.bounds.get().origin, window, cx);
        let (focus, host) = (self.focus_handle.clone(), cx.entity());
        let input =
            gpui::canvas(|_, _, _| {}, move |_, _, window, cx| crate::ide_scale::handle_input(window, &focus, SpeedSearchInput(host), cx));
        Self::with_speed_search_keys(combo, cx).child(input.absolute().top_0().left_0().size_full()).children(popup).into_any_element()
    }
}

/// `ComboboxSpeedSearch`.
impl SpeedSearchHost for ComboBox {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        self.search.as_mut().expect("only a box that can be searched is")
    }

    /// An open list popup has a speed search of its own.
    fn can_search(&self) -> bool {
        let is_list = self.popup == PopupKind::List && self.list.is_some();
        self.search.is_some() && self.enabled && self.editor.is_none() && self.component.is_none() && !is_list
    }

    fn element_count(&self) -> usize {
        self.items.len()
    }

    fn element_text(&self, index: usize, _: &App) -> Option<String> {
        self.items.get(index).map(ToString::to_string)
    }

    fn selected_element(&self) -> Option<usize> {
        Some(self.selected)
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.selected {
            self.show_selected(index, cx);
            self.select_item(index, cx);
        }
    }
}

/// What an editable box's arrow button at `x` fills inside the box's line (`DarculaComboBoxUI.createArrowButton`), round at the
/// right.
fn arrow_background(x: f32, button_width: f32, height: f32, color: Hsla, cx: &App) -> impl IntoElement {
    use crate::java2d::Segment;
    use crate::{darcula::BW, darcula::LW};
    let arc = (cx.theme().int("Component.arc", 8) as f32 - BW - LW).max(0.);
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y) + ARROW_RECT_INSET);
            let right = left + button_width - ARROW_RECT_INSET - LW;
            let (bottom, left, top) = (top + height - 2. * ARROW_RECT_INSET - LW, left + LW, top + LW);
            // A quadratic curve around the corner.
            let round = |from: (f32, f32), corner: (f32, f32), to: (f32, f32)| {
                let near = |end: f32, corner: f32| end + (corner - end) * 2. / 3.;
                let first = (near(from.0, corner.0), near(from.1, corner.1));
                let second = (near(to.0, corner.0), near(to.1, corner.1));
                Segment::Cubic([first.0, first.1, second.0, second.1, to.0, to.1])
            };
            let shape = [
                Segment::Move(left, top),
                Segment::Line(right - arc, top),
                round((right - arc, top), (right, top), (right, top + arc)),
                Segment::Line(right, bottom - arc),
                round((right, bottom - arc), (right, bottom), (right - arc, bottom)),
                Segment::Line(left, bottom),
                Segment::Close,
            ];
            crate::java2d::fill_even_odd(&shape, color, bounds, window, cx);
        },
    )
    .absolute()
    .left(px(x))
    .top_0()
    .w(px(button_width))
    .h(px(height))
}

/// `FlatComboBoxUI.paintArrow`: two lines making a 9 by 5 chevron in the arrow button at `x`, a
/// pixel lower than the button's rectangle less its insets centers it, in the arrow's color.
fn flat_chevron(x: f32, button_width: f32, height: f32, enabled: bool, cx: &App) -> gpui::AnyElement {
    use crate::java2d::{Paint, Segment, Stroke, paint_path};
    let theme = cx.theme();
    let color = if enabled {
        theme.color_or("ComboBox.ArrowButton.iconColor", 0x9A9DA1)
    } else {
        theme.color_or("ComboBox.ArrowButton.disabledIconColor", 0x5A5D63)
    };
    let (tw, th) = FLAT_ARROW;
    // `JBInsets.removeFrom(r, insets(1, 0, 1, 1))`, then centered, then the paint's 1 pixel down.
    let x_u = (((button_width - 1. - tw) / 2.).floor() - 1.).floor();
    let y_u = ((height - 2. - th) / 2.).floor() + 1. + 1.;
    let paint = Paint { fill: None, stroke: Some(Stroke::new(color, 1.)), normalize: crate::java2d::StrokeControl::Normalize };
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            // In the window's coordinates; two `draw` calls, so their ends overlap where they meet.
            let (ox, oy) = (f32::from(bounds.origin.x) + x_u, f32::from(bounds.origin.y) + y_u);
            let left = [Segment::Move(ox, oy), Segment::Line(ox + tw / 2., oy + th)];
            let right = [Segment::Move(ox + tw / 2., oy + th), Segment::Line(ox + tw, oy)];
            paint_path(&left, paint, bounds, window, cx);
            paint_path(&right, paint, bounds, window, cx);
        },
    )
    .absolute()
    .left(px(x))
    .top_0()
    .w(px(button_width))
    .h(px(height))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_stay_in_the_items() {
        assert_eq!(Move::Down.target(Some(4), 5, SWING_POPUP_ROWS), Some(4));
        assert_eq!(Move::Down.target(None, 5, SWING_POPUP_ROWS), Some(0));
        assert_eq!(Move::Up.target(Some(0), 5, SWING_POPUP_ROWS), Some(0));
        assert_eq!(Move::Up.target(None, 5, SWING_POPUP_ROWS), None);
        assert_eq!(Move::PageDown.target(Some(1), 20, SWING_POPUP_ROWS), Some(1 + SWING_POPUP_ROWS));
        assert_eq!(Move::PageDown.target(Some(1), 5, SWING_POPUP_ROWS), Some(4));
        assert_eq!(Move::PageDown.target(None, 5, SWING_POPUP_ROWS), Some(4));
        assert_eq!(Move::PageDown.target(None, 5, 3), Some(2));
        assert_eq!(Move::Last.target(Some(1), 0, SWING_POPUP_ROWS), None);
    }

    /// Items that can be edited: the box is editable while one of them is chosen, and what is chosen has the focus.
    #[gpui::test]
    fn some_items_can_be_edited(cx: &mut gpui::TestAppContext) {
        let combo = cx.new(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            crate::text_field::bind_keys(cx);
            let items = [("Any", ItemKind::Fixed), ("Another...", ItemKind::New), ("Own", ItemKind::Editable), ("Same", ItemKind::Fixed)];
            ComboBox::with_editable_items(items.map(|(text, kind)| (text.into(), kind)).to_vec(), 0, cx)
        });
        let shown = combo.clone();
        let (_host, mut cx) = crate::button::tests::shown(move |_, _| div().w(px(200.)).child(shown.clone()).into_any_element(), cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let focus = combo.focus_handle(cx);
            window.focus(&focus, cx);
        });
        let mut after = |index: Option<usize>, keys: &str| {
            cx.update(|window, cx| combo.update(cx, |combo, cx| index.into_iter().for_each(|index| combo.choose(index, window, cx))));
            cx.run_until_parked_with_frame();
            cx.simulate_keystrokes(keys);
            cx.run_until_parked_with_frame();
            cx.update(|window, cx| {
                assert!(combo.focus_handle(cx).is_focused(window));
                let combo = combo.read(cx);
                (combo.selected_text(cx).to_string(), combo.is_editable, combo.chosen)
            })
        };
        let value = |text: &str, is_editable: bool, chosen: Option<usize>| (text.to_owned(), is_editable, chosen);
        assert_eq!(after(None, ""), value("Any", false, Some(0)));
        // The letters choose a fixed item, and go to the text of another.
        assert_eq!(after(None, "s"), value("Same", false, Some(3)));
        assert_eq!(after(Some(1), "x y"), value("xy", true, None));
        assert_eq!(after(Some(1), ""), value("", true, None));
        assert_eq!(after(Some(2), "end s"), value("Owns", true, Some(2)));
        assert_eq!(after(Some(0), ""), value("Any", false, Some(0)));
    }

    /// The keys as the reference took them: the item then selected, the text typed and whether the list is open.
    #[gpui::test]
    fn typing_searches_a_closed_box(cx: &mut gpui::TestAppContext) {
        let combo = cx.new(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            let items = ["community", "platform tools", "website", "updates", "packages", "tools for tests"];
            let mut combo = ComboBox::new(items.map(SharedString::from).to_vec(), 0, cx);
            combo.set_speed_search();
            combo
        });
        let shown = combo.clone();
        let (host, mut cx) = crate::button::tests::shown(move |_, _| div().w(px(200.)).child(shown.clone()).into_any_element(), cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let focus = combo.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked_with_frame();
        let mut after = |key: &str| {
            cx.simulate_keystrokes(key);
            cx.run_until_parked_with_frame();
            combo.update(cx, |combo, _| {
                let typed = combo.search.as_ref().and_then(|search| search.text()).map(str::to_owned);
                (combo.selected, typed, combo.is_open())
            })
        };
        let typed = |text: &str| Some(text.to_owned());
        assert_eq!(after("t"), (5, typed("t"), false));
        assert_eq!(after("o"), (5, typed("to"), false));
        for (key, selected) in [("down", 1), ("down", 5), ("up", 1), ("home", 1), ("end", 5), ("alt-down", 1), ("alt-up", 5)] {
            assert_eq!(after(key), (selected, typed("to"), false), "{key}");
        }
        assert_eq!(after("space"), (5, typed("to "), false));
        assert_eq!(after("x"), (5, typed("to x"), false));
        assert_eq!(after("backspace"), (5, typed("to "), false));
        assert_eq!(after("escape"), (5, None, false));
        assert_eq!(after("space"), (5, None, false));
        assert_eq!(after("w"), (2, typed("w"), false));
        assert_eq!(after("pagedown"), (5, None, false));
        assert_eq!(after("down"), (5, None, true));
        assert_eq!(after("space"), (5, None, true));
        assert_eq!(after("w"), (2, typed("w"), true));
        assert_eq!(after("escape"), (2, None, true));
        assert_eq!(after("escape"), (2, None, false));
        assert_eq!(after("w"), (2, typed("w"), false));
        assert_eq!(host.read_with(cx, |host, _| host.done), "");
        cx.simulate_keystrokes("enter");
        assert!(combo.update(cx, |combo, _| !combo.speed_search().is_active()));
        assert_eq!(host.read_with(cx, |host, _| host.done), "OK");
    }

    #[gpui::test]
    fn enter_selects_what_is_typed(cx: &mut gpui::TestAppContext) {
        let combo = cx.new(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            ComboBox::editable(vec!["one".into(), "two".into()], "one", cx)
        });
        let shown = combo.clone();
        let (host, mut cx) = crate::button::tests::shown(move |_, _| div().w(px(200.)).child(shown.clone()).into_any_element(), cx);
        let cx = &mut cx;
        cx.update(|window, cx| {
            let focus = combo.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input("three");
        assert_ne!(combo.read_with(cx, |combo, cx| combo.item(cx)), combo.read_with(cx, |combo, cx| combo.selected_text(cx)));
        cx.simulate_keystrokes("enter");
        assert_eq!(combo.read_with(cx, |combo, cx| combo.item(cx)), combo.read_with(cx, |combo, cx| combo.selected_text(cx)));
        assert_eq!(host.read_with(cx, |host, _| host.done), "OK");
    }
}
