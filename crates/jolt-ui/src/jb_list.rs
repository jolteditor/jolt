// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBList.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.List.Selection)
// - platform/platform-api/src/com/intellij/ui/components/JBScrollPane.java
// - platform/platform-impl/src/com/intellij/ui/ListActions.java
// - platform/platform-api/src/com/intellij/ui/IdeBorderFactory.java (createBorder)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt
// - platform/platform-impl/src/com/intellij/ui/ListExpandableItemsHandler.java
// - platform/platform-api/src/com/intellij/ui/components/JBViewport.java (getPreferredScrollableViewportSize)
// - platform/platform-api/src/com/intellij/ui/components/WideSelectionListUI.java (getItemPreferredSize)
// - platform/platform-impl/src/com/intellij/ui/dsl/listCellRenderer/impl/LcrRowImpl.kt (getListCellRendererComponent, initItem)
// - platform/platform-api/src/com/intellij/ui/SeparatorWithText.java
// - platform/lang-impl/src/com/intellij/ide/actions/CreateDirectoryOrPackagePopup.java (setupRenderers)

//! A list in a scroll pane (`JBList` in a `JBScrollPane`), its rows drawn by a
//! renderer: Swing's `DefaultListCellRenderer` by default, a label inside a one-pixel empty border.
//! A row cut off at the list's edge shows whole in a hint (`ListExpandableItemsHandler`), which
//! `JBList` installs.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Window, actions, div, px,
};

use std::rc::Rc;

use crate::ActiveTheme as _;
use crate::colored_text::{ColoredCell, Fragment, TEXT_BORDER};
use crate::copied_rows::CopiesRows;
use crate::drop_target::DropPlace;
use crate::list_filter::ListFilter;
use crate::list_selection::{self, KeyMove, ListSelection, RowShape, TABLE_KEY_CONTEXT, TableKey, Viewport};
use crate::mouse_drag::MouseDrag;
use crate::row_dragging::{self, RowDragging, RowDrops, RowOwner};
use crate::scrollbar::{self, Scrollbar};
use crate::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use crate::type_ahead::TypeAhead;

actions!(jb_list, [SelectPreviousRow, SelectNextRow, SelectFirstRow, SelectLastRow, ScrollUp, ScrollDown]);

/// The key context of a focused list, where the keymap's moves (`ACTIONS`) are bound too.
pub const KEY_CONTEXT: &str = "JBList";
/// A list that filters has the speed search's keys as well.
const FILTER_KEY_CONTEXT: &str = "JBList ListWithFilter";

/// `DefaultListCellRenderer.noFocusBorder`: an `EmptyBorder(1, 1, 1, 1)` around the label.
pub const CELL_BORDER: f32 = 1.;

/// `UIUtil.DEFAULT_VGAP / 2`, under a caption and above the first one, twice that above the others; and `SeparatorWithText`'s gap
/// at its sides.
const CAPTION_GAP: f32 = 2.;
const CAPTION_INSET: f32 = 3.;

/// The gap above a UI DSL renderer's cell (`LcrRowImpl.applyCellConstraints`), which is centered with it.
const CELL_TOP_GAP: gpui::Pixels = px(1.);

/// `JList.getVisibleRowCount`'s default.
const VISIBLE_ROW_COUNT: usize = 8;
/// `JBViewport.getPreferredScrollableViewportSize`'s rows without a visible row count, and its
/// width for an empty list (the registry's `ide.preferred.scrollable.viewport.visible.rows` and
/// `.fixed.width`).
const EMPTY_VISIBLE_ROWS: usize = 10;
pub const EMPTY_WIDTH: f32 = 256.;

/// `ListActions`, by whose shortcuts the keymap moves a list's selection, and the action of the list's action map each performs.
pub const ACTIONS: [(&str, &str); 16] = [
    ("List-selectFirstRow", "selectFirstRow"),
    ("List-selectFirstRowExtendSelection", "selectFirstRowExtendSelection"),
    ("List-selectLastRow", "selectLastRow"),
    ("List-selectLastRowExtendSelection", "selectLastRowExtendSelection"),
    ("List-selectPreviousRow", "selectPreviousRow"),
    ("List-selectPreviousRowExtendSelection", "selectPreviousRowExtendSelection"),
    ("List-selectNextRow", "selectNextRow"),
    ("List-selectNextRowExtendSelection", "selectNextRowExtendSelection"),
    ("List-selectPreviousColumn", "selectPreviousColumn"),
    ("List-selectPreviousColumnExtendSelection", "selectPreviousColumnExtendSelection"),
    ("List-selectNextColumn", "selectNextColumn"),
    ("List-selectNextColumnExtendSelection", "selectNextColumnExtendSelection"),
    ("List-scrollUp", "scrollUp"),
    ("List-scrollUpExtendSelection", "scrollUpExtendSelection"),
    ("List-scrollDown", "scrollDown"),
    ("List-scrollDownExtendSelection", "scrollDownExtendSelection"),
];

/// The keys of every list (`BasicListUI`'s input map: `selectPreviousRow`, `selectNextRow`,
/// `selectFirstRow`, `selectLastRow`, `scrollUp`, `scrollDown`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPreviousRow, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNextRow, Some(KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirstRow, Some(KEY_CONTEXT)),
        KeyBinding::new("end", SelectLastRow, Some(KEY_CONTEXT)),
        KeyBinding::new("pageup", ScrollUp, Some(KEY_CONTEXT)),
        KeyBinding::new("pagedown", ScrollDown, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-home", TableKey { action: "selectFirstRowExtendSelection".into() }, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-end", TableKey { action: "selectLastRowExtendSelection".into() }, Some(KEY_CONTEXT)),
    ]);
    crate::speed_search::bind_keys("ListWithFilter", cx);
}

/// The selection changed (`ListSelectionListener.valueChanged`).
pub struct ListSelectionChanged(pub Option<usize>);

/// A row was double-clicked (`DoubleClickListener`).
pub struct RowDoubleClicked(pub usize);

/// An item was dropped on another, and the owner of the items exchanges them ([`JbList::set_row_dragging`]). The other place is selected
/// by then.
pub struct ItemsExchanged(pub usize, pub usize);

/// An item was dropped at another, and the owner of the items moves and selects it ([`JbList::set_row_drops`]).
pub struct ItemDropped {
    pub item: usize,
    pub other: usize,
    pub place: DropPlace,
}

/// The menu of [`JbList::set_popup_menu`] was asked for, at a window position.
pub struct ListMenuRequested(pub gpui::Point<gpui::Pixels>);

/// What a renderer draws (`getListCellRendererComponent`).
pub struct ListRow {
    /// Its place among the rows that show, and how many those are.
    pub row: usize,
    pub count: usize,
    /// Its place among all items, which only a filter makes another.
    pub item: usize,
    pub is_selected: bool,
    pub is_focused: bool,
    /// Whether the list is.
    pub is_enabled: bool,
    /// Finds what is typed, for a list that filters.
    pub matcher: Option<Rc<crate::name_matcher::MinusculeMatcher>>,
}

/// A row's own colors, where they aren't the list's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RowColors {
    pub background: Option<gpui::Hsla>,
    pub selection: Option<gpui::Hsla>,
}

/// Takes a key before the list does, told whether something is typed. Returns whether it has.
type KeyHook = Rc<dyn Fn(&gpui::Keystroke, bool, &mut Window, &mut App) -> bool>;

/// A row, from its index, whether it is selected and whether the list has the focus: the renderer
/// reads what the row shows and returns the painter drawing it, which must not read an entity
/// (the hint paints it in a window of its own; see [`crate::tree::Renderer`]).
type Renderer = dyn Fn(&ListRow, &mut Window, &mut App) -> crate::tree::CellPainter;

/// A row's renderer's preferred width.
type CellWidth = dyn Fn(&ListRow, &mut Window, &mut App) -> f32;

/// The lines around the list (its scroll pane's border).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ListBorder {
    /// `IdeBorderFactory`'s, on all sides.
    All,
    BelowToolbar,
    None,
    /// The look and feel's own (`DarculaScrollPaneBorder`).
    Default,
}

pub struct JbList {
    items: usize,
    selection: ListSelection,
    /// Whether several rows can be selected (`MULTIPLE_INTERVAL_SELECTION`).
    multiple: bool,
    /// The press that goes on, which selects the row it is dragged to.
    drag: Option<MouseDrag>,
    click: crate::press::Click,
    row_dragging: RowDragging,
    filter: Option<Filter>,
    search: Option<Search>,
    /// What an item says, to copy and to type (`itemToText`).
    text: Option<Rc<dyn Fn(usize) -> String>>,
    typed: TypeAhead,
    key_hook: Option<KeyHook>,
    _keys: Option<gpui::Subscription>,
    row_height: f32,
    /// The heights of the items' own renderers, where they differ.
    heights: Option<Rc<dyn Fn(usize, &App) -> f32>>,
    is_height_fixed: bool,
    renderer: Box<Renderer>,
    cell_width: Option<Box<CellWidth>>,
    row_colors: Option<Box<dyn Fn(&ListRow, &App) -> RowColors>>,
    focus_handle: FocusHandle,
    hovered: Option<usize>,
    /// The hint showing a row cut off at the list's edge, keyed by the row, and the selection and
    /// the rows' count it last saw (its selection and model listeners).
    expandable: crate::expandable_items::ExpandableItemsHandler<usize>,
    expandable_seen: (Option<usize>, usize),
    /// `setEnabled`: a disabled list takes no mouse and no focus, and looks the same.
    enabled: bool,
    /// `setVisibleRowCount` in a `ToolbarDecorator`, which has room for them even if there are fewer.
    visible_rows: Option<usize>,
    least_height: Option<f32>,
    /// What an empty list says (`StatusText`).
    empty_text: Option<SharedString>,
    border: ListBorder,
    /// Whether the rows are `SelectablePanel`s, as the UI DSL's `textListCellRenderer` makes them.
    panel_rows: bool,
    /// The list's background, where it isn't `List.background` (`setBackground`).
    background: Option<fn(&crate::Theme) -> gpui::Hsla>,
    /// The room around the rows, where it isn't `List.border` (`setBorder`).
    insets: Option<gpui::Edges<gpui::Pixels>>,
    /// The group that an item is in, whose name is above its first row.
    captions: Option<Rc<dyn Fn(usize) -> SharedString>>,
    follows_field: bool,
    popup_menu: bool,
    /// The rows' tooltips, by the item and how far into its row the pointer is.
    tooltips: Option<Rc<RowTooltip>>,
    busy_icon: crate::spinning_icon::BusyIcon,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
    /// The widest row's preferred width, measured once for the rows that show (`BasicListUI.updateLayoutState`).
    widest: Option<f32>,
    /// For a list as wide as its widest row.
    horizontal_scrollbar: Option<Entity<Scrollbar>>,
}

/// What an item's row says at a place this far from its left (`JComponent.getToolTipText(MouseEvent)` of its renderer).
type RowTooltip = dyn Fn(usize, f32, &App) -> Option<SharedString>;

/// `ListWithFilter` around the list.
struct Filter {
    state: ListFilter,
    /// An item's text (`namer`).
    text: Rc<dyn Fn(usize) -> String>,
}

/// `ListSpeedSearch`: typing selects the rows it is found in.
struct Search {
    state: SpeedSearch,
    text: Rc<dyn Fn(usize) -> String>,
}

impl EventEmitter<ListSelectionChanged> for JbList {}
impl EventEmitter<RowDoubleClicked> for JbList {}
impl EventEmitter<ItemsExchanged> for JbList {}
impl EventEmitter<ItemDropped> for JbList {}
impl EventEmitter<ListMenuRequested> for JbList {}

impl Focusable for JbList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl JbList {
    /// A list of `items` rows `row_height` tall, drawn by `renderer`.
    pub fn new(
        items: usize,
        row_height: f32,
        renderer: impl Fn(&ListRow, &mut Window, &mut App) -> crate::tree::CellPainter + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        Self {
            items,
            selection: ListSelection::new(),
            multiple: false,
            drag: None,
            click: Default::default(),
            row_dragging: RowDragging::default(),
            filter: None,
            search: None,
            text: None,
            typed: TypeAhead::default(),
            key_hook: None,
            _keys: None,
            row_height,
            heights: None,
            is_height_fixed: false,
            renderer: Box::new(renderer),
            cell_width: None,
            row_colors: None,
            focus_handle: cx.focus_handle().tab_stop(true),
            hovered: None,
            expandable: Default::default(),
            expandable_seen: (None, 0),
            enabled: true,
            visible_rows: None,
            least_height: None,
            empty_text: None,
            border: ListBorder::All,
            panel_rows: false,
            background: None,
            insets: None,
            captions: None,
            follows_field: false,
            popup_menu: false,
            tooltips: None,
            busy_icon: Default::default(),
            scrollbar: scrollbar::for_handle(&scroll, cx),
            widest: None,
            horizontal_scrollbar: None,
            scroll,
        }
    }

    /// `ScrollingUtil.installActions`: the keymap's shortcuts for the editor's caret move the selection, and going on
    /// past an end starts at the other. With `multiple`, several rows can be selected.
    pub fn with_scrolling_actions(mut self, multiple: bool, cx: &mut Context<Self>) -> Self {
        self.multiple = multiple;
        let this = cx.weak_entity();
        self._keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let Some(list) = this.upgrade() else { return };
            let read = list.read(cx);
            if !read.focus_handle.is_focused(window) {
                return;
            }
            let (hook, is_searching) = (read.key_hook.clone(), read.is_filtering());
            let is_taken = hook.is_some_and(|hook| hook(&event.keystroke, is_searching, window, cx))
                || list.update(cx, |list, cx| list.scrolling_key(&event.keystroke, cx) || list.paste_key(&event.keystroke, window, cx));
            if is_taken {
                cx.stop_propagation();
            }
        }));
        self
    }

    /// `MULTIPLE_INTERVAL_SELECTION`, with `BasicListUI`'s keys for it.
    pub fn with_multiple_selection(mut self) -> Self {
        self.multiple = true;
        self
    }

    /// Tells what an item says, which Copy copies and a letter goes to. A list with a speed search or a filter has that text already.
    pub fn with_text(mut self, text: impl Fn(usize) -> String + 'static) -> Self {
        self.set_text(text);
        self
    }

    /// The same, as items change.
    pub fn set_text(&mut self, text: impl Fn(usize) -> String + 'static) {
        self.text = Some(Rc::new(text));
    }

    /// Typing finds the rows by their items' `text` (`TreeUIHelper.installListSpeedSearch`).
    pub fn with_speed_search(mut self, text: impl Fn(usize) -> String + 'static) -> Self {
        self.search = Some(Search { state: SpeedSearch::new(Comparator::DEFAULT), text: Rc::new(text) });
        self
    }

    /// Lets `hook` take keys before the list does (`addKeyListener`), told whether something is typed.
    pub fn on_key(mut self, hook: impl Fn(&gpui::Keystroke, bool, &mut Window, &mut App) -> bool + 'static) -> Self {
        self.key_hook = Some(Rc::new(hook));
        self
    }

    /// Typing filters the list by its items' `text` (`ListWithFilter.wrap`), and finds nothing to say so.
    pub fn with_filter(mut self, text: impl Fn(usize) -> String + 'static, cx: &mut Context<Self>) -> Self {
        self.filter = Some(Filter { state: ListFilter::new(self.items, cx), text: Rc::new(text) });
        self.empty_text(crate::list_filter::NO_MATCHES)
    }

    /// Scrolls sideways to what doesn't fit, by the rows' widths ([`set_cell_width`](Self::set_cell_width)).
    pub fn with_horizontal_scrollbar(mut self, cx: &mut Context<Self>) -> Self {
        self.horizontal_scrollbar = Some(scrollbar::for_handle_horizontal(&self.scroll, cx));
        self
    }

    /// `setBackground`.
    pub fn with_background(mut self, background: fn(&crate::Theme) -> gpui::Hsla) -> Self {
        self.background = Some(background);
        self
    }

    /// `ScrollingUtil.ensureSelectionExists` before the list is laid out: the first row, scrolled to the top of a view
    /// that has no height yet, so past the list's inset.
    pub fn with_first_selected(mut self, cx: &App) -> Self {
        if self.row_count() > 0 {
            self.selection = ListSelection::single(0);
            self.scroll.set_offset(gpui::point(px(0.), -self.insets(cx).top));
        }
        self
    }

    fn list_background(&self, theme: &crate::Theme) -> gpui::Hsla {
        self.background.map_or_else(|| theme.color_or("List.background", 0x2B2D30), |background| background(theme))
    }

    /// Lets the user drag a row onto another one, whose places [`ItemsExchanged`] has the owner exchange (`RowsDnDSupport.install`).
    /// Where two can't, it says so (`EditableModel.canExchangeRows`).
    pub fn set_row_dragging(&mut self, may_exchange: impl Fn(usize, usize, &App) -> bool + 'static) {
        self.row_dragging.set(may_exchange);
    }

    /// Lets the user drag an item into, above or below others, which [`ItemDropped`] then tells the owner.
    pub fn set_row_drops(&mut self, drops: RowDrops<usize>) {
        self.row_dragging.set_drops(drops);
    }

    /// Whether something is typed (`isPopupActive`).
    pub fn is_filtering(&self) -> bool {
        self.filter.as_ref().is_some_and(|filter| filter.state.search.is_active() && filter.state.search.text() != Some(""))
    }

    /// The item in `row`.
    fn item(&self, row: usize) -> usize {
        self.filter.as_ref().and_then(|filter| filter.state.shown().get(row)).copied().unwrap_or(row)
    }

    /// The selected items, by their index (`getSelectedValuesList`).
    pub fn selected_items(&self) -> Vec<usize> {
        self.selection.rows().filter(|&row| row < self.row_count()).map(|row| self.item(row)).collect()
    }

    fn list_row(&self, row: usize, focused: bool) -> ListRow {
        ListRow {
            row,
            count: self.row_count(),
            item: self.item(row),
            is_selected: self.selection.contains(row),
            is_focused: focused,
            is_enabled: self.enabled,
            matcher: match &self.search {
                Some(search) => search.state.shown_matcher(),
                None => self.filter.as_ref().and_then(|filter| filter.state.matcher()),
            },
        }
    }

    fn viewport(&self, cx: &App) -> Viewport {
        let insets = self.insets(cx);
        // Whether the bar over the list shows: by the rows' widths once they are measured, as it was at the last layout till then.
        let shows_bar = self.horizontal_scrollbar.as_ref().is_some_and(|bar| {
            let (bar, area) = (bar.read(cx), self.scroll.bounds().size.width);
            let range = bar.range().get();
            let overflows = self.widest.map_or(range.content > range.viewport, |widest| px(widest) + insets.left + insets.right > area);
            overflows && !bar.takes_space(cx)
        });
        Viewport {
            offset: -f32::from(self.scroll.offset().y),
            height: f32::from(self.scroll.bounds().size.height),
            row_height: self.row_height(cx),
            rows: self.row_count(),
            is_list: true,
            inset: f32::from(insets.top),
            bar_room: if shows_bar { f32::from(scrollbar::THICKNESS) } else { 0. },
            ends: self.row_ends(cx),
        }
    }

    /// Where the rows end that have captions above them or heights of their own, from the first one's top.
    fn row_ends(&self, cx: &App) -> Option<Rc<[f32]>> {
        if self.captions.is_none() && self.heights.is_none() {
            return None;
        }
        let ends = (0..self.row_count()).scan(0., |end, row| {
            *end += self.caption_height(row, cx) + self.height_of(row, cx);
            Some(*end)
        });
        Some(ends.collect())
    }

    /// The group's name above a row that is its first.
    fn caption(&self, row: usize) -> Option<SharedString> {
        let captions = self.captions.as_ref()?;
        let caption = captions(self.item(row));
        (row == 0 || captions(self.item(row - 1)) != caption).then_some(caption)
    }

    fn caption_metrics(cx: &App) -> (gpui::Pixels, crate::text_metrics::FontMetrics) {
        let theme = cx.theme();
        let size = crate::fonts::small_font_size(theme.ui_font_size);
        (size, crate::text_metrics::FontMetrics::new(&theme.ui_font_family, size, gpui::FontWeight::NORMAL, cx))
    }

    /// The room above a caption's text.
    fn caption_gap(row: usize) -> f32 {
        if row == 0 { CAPTION_GAP } else { 2. * CAPTION_GAP }
    }

    fn caption_height(&self, row: usize, cx: &App) -> f32 {
        let height = |_| Self::caption_gap(row) + Self::caption_metrics(cx).1.height as f32 + CAPTION_GAP;
        self.caption(row).map_or(0., height)
    }

    fn render_caption(&self, row: usize, cx: &App) -> Option<AnyElement> {
        let text = self.caption(row)?;
        let (size, metrics) = Self::caption_metrics(cx);
        let baseline = Self::caption_gap(row) as i32 + metrics.ascent;
        let color = cx.theme().color_or("Popup.separatorForeground", 0x868A91);
        let caption = crate::size_aware(move |area, window, cx| {
            let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
            let text = crate::text_metrics::clip_string(&text, f32::from(area.width) - 2. * CAPTION_INSET, &font, size, window);
            div().relative().size_full().child(crate::form::text_at(text, CAPTION_INSET, baseline, size, color, cx))
        });
        Some(div().flex_none().w_full().h(px(self.caption_height(row, cx))).child(caption).into_any_element())
    }

    fn insets(&self, cx: &App) -> gpui::Edges<gpui::Pixels> {
        self.insets.unwrap_or_else(|| crate::current_theme::list::insets(cx.theme()))
    }

    /// Whether the selection looks as in a list with the focus.
    fn looks_focused(&self, window: &Window, cx: &App) -> bool {
        if self.follows_field { window.is_window_active() } else { crate::popup_window::contains_focus(&self.focus_handle, window, cx) }
    }

    /// Changes the selection, and scrolls to it.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut ListSelection, &mut Viewport)) {
        let (before, mut viewport) = (self.selection.clone(), self.viewport(cx));
        change(&mut self.selection, &mut viewport);
        self.scroll_to(viewport.offset);
        if before != self.selection {
            cx.emit(ListSelectionChanged(self.selected()));
        }
        cx.notify();
    }

    /// Scrolls down to `offset`, where a row shows, and to its left end (`scrollRectToVisible` of its cell's bounds).
    fn scroll_to(&self, offset: f32) {
        self.scroll.set_offset(gpui::point(px(0.), px(-offset)));
    }

    fn scrolling_key(&mut self, stroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(step) = KeyMove::of(stroke, self.multiple, cx) else { return false };
        self.change(cx, |selection, viewport| step.apply(selection, viewport));
        true
    }

    /// `getLastVisibleIndex`.
    pub fn last_visible_row(&self, cx: &App) -> Option<usize> {
        self.viewport(cx).visible_rows().map(|(_, last)| last)
    }

    /// Replaces the items, what is typed going on to filter them, and selects the first (`rebuildListContent`).
    pub fn refill(&mut self, items: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.items = items;
        self.widest = None;
        if let Some(filter) = &mut self.filter {
            let text = filter.text.clone();
            if filter.state.refill(items, |item| text(item)).is_none() && items > 0 {
                // `resetFilter`.
                self.hide_search(cx);
                self.follow_filter(cx);
            }
        }
        self.selection = ListSelection::new();
        if self.row_count() > 0 {
            self.select_item(0, cx);
        }
        self.measure_rows(window, cx);
    }

    /// Replaces the items, what is typed going on to filter them. Of the new ones `selected` is, of which nobody hears
    /// (`FinderRecursivePanel.mergeListItems`).
    pub fn replace_items(&mut self, items: usize, selected: Option<usize>, cx: &mut Context<Self>) {
        self.items = items;
        self.widest = None;
        if let Some(filter) = &mut self.filter {
            let text = filter.text.clone();
            filter.state.refill(items, |item| text(item));
        }
        let row = selected.and_then(|selected| (0..self.row_count()).find(|&row| self.item(row) == selected));
        self.selection = row.map_or_else(ListSelection::new, ListSelection::single);
        cx.notify();
    }

    /// Gives the rows tooltips, which are HTML, by the item and how far into its row the pointer is (`JList.getToolTipText`).
    pub fn set_tooltips(&mut self, text: impl Fn(usize, f32, &App) -> Option<SharedString> + 'static) {
        self.tooltips = Some(Rc::new(text));
    }

    /// The tooltip for a place in the scroll pane.
    fn tooltip_at(&self, at: gpui::Point<gpui::Pixels>, cx: &App) -> Option<SharedString> {
        let view = self.scroll.bounds();
        let (left, top) = match self.border {
            ListBorder::All | ListBorder::Default => (px(1.), px(1.)),
            ListBorder::BelowToolbar => (px(1.), px(0.)),
            ListBorder::None => (px(0.), px(0.)),
        };
        let at = at - gpui::point(left, top);
        let row = self.row_at(view.origin + at, cx)?;
        let ((top, height), y) = (self.row_extent(row, cx), f32::from(at.y));
        let is_over = view.contains(&(view.origin + at)) && y >= top && y < top + height;
        is_over.then(|| self.tooltips.as_ref()?(self.item(row), f32::from(at.x - self.insets(cx).left), cx)).flatten()
    }

    /// The list has a menu (`PopupHandler.installPopupMenu`): a right click asks for it ([`ListMenuRequested`]). The list neither
    /// selects the row under the mouse nor takes the focus (`BasicListUI` only hears of the left button).
    pub fn set_popup_menu(&mut self, popup_menu: bool) {
        self.popup_menu = popup_menu;
    }

    /// Shows that the items are being worked out (`setPaintBusy`).
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy_icon.set(busy, cx) {
            cx.notify();
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy_icon.is_shown()
    }

    /// `ScrollingUtil.selectItem`.
    fn select_item(&mut self, row: usize, cx: &mut Context<Self>) {
        self.change(cx, |selection, viewport| {
            viewport.ensure_index_visible(row as isize, 0);
            selection.set_interval(row, row);
        });
    }

    /// `onSpeedSearchPatternChanged`, once the text typed has changed.
    fn follow_filter(&mut self, cx: &mut Context<Self>) {
        let before = self.selection.min().map(|row| self.item(row));
        let Some(filter) = &mut self.filter else { return };
        let text = filter.text.clone();
        let Some(row) = filter.state.follow(self.items, |item| text(item), before, cx) else { return };
        self.widest = None;
        self.selection = ListSelection::new();
        match row {
            Some(row) => self.select_item(row, cx),
            None => cx.emit(ListSelectionChanged(None)),
        }
    }

    /// Leaves the scroll pane's border out on the top side (`customLine(border, 0, 1, 1, 1)`), for
    /// a list right under a toolbar's line.
    pub fn without_top_border(mut self) -> Self {
        self.border = ListBorder::BelowToolbar;
        self
    }

    /// The rows as tall as they were given, even if that is less than `List.rowHeight` (`setFixedCellHeight`).
    pub fn with_fixed_height(mut self) -> Self {
        self.is_height_fixed = true;
        self
    }

    /// Without a border, for a list in a `ToolbarDecorator`, which has one.
    pub fn without_border(mut self) -> Self {
        self.border = ListBorder::None;
        self
    }

    /// Leaves the scroll pane the border it comes with, instead of `IdeBorderFactory`'s.
    pub fn with_default_border(mut self) -> Self {
        self.border = ListBorder::Default;
        self
    }

    /// The selection as the UI DSL's renderers (`LcrRowImpl`) have it: rounded, in from the sides, and in another color
    /// without the focus. The renderer draws a row's text, [`panel_text_x`](Self::panel_text_x) in.
    pub fn with_panel_rows(mut self) -> Self {
        self.panel_rows = true;
        self
    }

    /// Where the text of such a row starts.
    pub fn panel_text_x(cx: &App) -> f32 {
        let (inset, inner, _) = crate::current_theme::popup::selection(cx.theme());
        inset + inner
    }

    /// The room around the rows, rather than the theme's.
    pub fn with_insets(mut self, insets: gpui::Edges<gpui::Pixels>) -> Self {
        self.insets = Some(insets);
        self
    }

    /// The items are in groups, told by an item's index, and each group's name is above its first row (a `SeparatorWithText`
    /// without lines, in the small font, as `CreateDirectoryOrPackagePopup` has it).
    pub fn with_captions(mut self, group: impl Fn(usize) -> SharedString + 'static) -> Self {
        self.captions = Some(Rc::new(group));
        self
    }

    /// The list belongs to a text field, whose keys move the selection ([`field_key`](Self::field_key)). It takes no focus, and
    /// its selection looks focused while the window is active (`RenderingUtil.ALWAYS_PAINT_SELECTION_AS_FOCUSED`).
    pub fn following_a_field(mut self) -> Self {
        self.follows_field = true;
        self
    }

    /// A key of the field that the list belongs to: up and down as in `ScrollingUtil.installMoveUpAction` and
    /// `installMoveDownAction`, and with Shift, where several rows can be selected, as in `redirectExpandSelection`.
    pub fn field_key(&mut self, stroke: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(step) = KeyMove::of(stroke, self.multiple, cx) else { return false };
        let is_step = match step {
            KeyMove::Cyclic(_) => true,
            KeyMove::Action(action) => matches!(action, "selectPreviousRowExtendSelection" | "selectNextRowExtendSelection"),
        };
        if !is_step || self.row_count() == 0 {
            return false;
        }
        self.change(cx, |selection, viewport| step.apply(selection, viewport));
        true
    }

    /// Has room for so many rows, however many there are (`FORCE_VISIBLE_ROW_COUNT_KEY`).
    /// The list's own height is at least this (`setPreferredSize`), so that its view scrolls although its rows end before.
    pub fn with_least_height(mut self, height: f32) -> Self {
        self.least_height = Some(height);
        self
    }

    pub fn with_visible_rows(mut self, rows: usize) -> Self {
        self.visible_rows = Some(rows);
        self
    }

    /// Says something while it is empty.
    pub fn empty_text(mut self, text: impl Into<SharedString>) -> Self {
        self.empty_text = Some(text.into());
        self
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        cx.notify();
    }

    /// `ensureIndexIsVisible`.
    pub fn ensure_visible(&self, row: usize, cx: &App) {
        let mut viewport = self.viewport(cx);
        viewport.scroll_row_to_visible(row);
        self.scroll_to(viewport.offset);
    }

    /// The rows' renderers' preferred widths, by which a row cut off at the list's edge shows
    /// whole in a hint.
    pub fn set_cell_width(&mut self, width: impl Fn(&ListRow, &mut Window, &mut App) -> f32 + 'static) {
        self.cell_width = Some(Box::new(width));
    }

    pub fn set_row_colors(&mut self, colors: impl Fn(&ListRow, &App) -> RowColors + 'static) {
        self.row_colors = Some(Box::new(colors));
    }

    fn row_colors(&self, row: &ListRow, cx: &App) -> RowColors {
        self.row_colors.as_ref().map(|colors| colors(row, cx)).unwrap_or_default()
    }

    /// `ListExpandableItemsHandler.getCellRendererAndBounds`: the row's renderer at its preferred
    /// width, over the row's background.
    fn expanded_details(
        &mut self,
        row: &usize,
        bounds: gpui::Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::expandable_items::ExpandableDetails> {
        let row = *row;
        if row >= self.row_count() {
            return None;
        }
        let focused = self.looks_focused(window, cx);
        let list_row = self.list_row(row, focused);
        let width = (self.cell_width.as_ref()?)(&list_row, window, cx);
        let theme = cx.theme();
        let colors = self.row_colors(&list_row, cx);
        let background = match list_row.is_selected && !self.panel_rows {
            true => colors.selection.unwrap_or_else(|| list_selection_background(theme)),
            false => colors.background.unwrap_or_else(|| self.list_background(theme)),
        };
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right().min(self.scroll.bounds().right()),
            arc: 0.,
            inset_right: 0.,
            border: crate::expandable_items::BORDER,
        };
        // The renderer as the row lays it out: centered in the row's height.
        let content = (self.renderer)(&list_row, window, cx);
        let painter: crate::expandable_items::ItemPainter =
            std::rc::Rc::new(move |window, cx| div().size_full().flex().items_center().child(content(window, cx)).into_any_element());
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    /// `ListExpandableItemsHandler`'s listeners: a change of the selection or of the rows makes
    /// the selected row the key when it is the only one (`updateSelection`), for a focused list
    /// only; and the focus's.
    fn expandable_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window) && window.is_window_active();
        self.expandable.focus_changed(focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        let seen = (self.selection.single_row(), self.row_count());
        if seen != self.expandable_seen {
            self.expandable_seen = seen;
            self.expandable.selection_change(
                self.selection.single_row(),
                false,
                focused,
                |this| &mut this.expandable,
                Self::expanded_details,
                window,
                cx,
            );
        }
    }

    /// Replaces the rows (`DefaultListModel.clear` and `addElement`), clearing the selection.
    pub fn set_rows(&mut self, rows: usize, cx: &mut Context<Self>) {
        self.items = rows;
        self.widest = None;
        if let Some(filter) = &mut self.filter {
            filter.state.reset(rows);
        }
        self.select(None, cx);
    }

    /// The first selected row (`getSelectedIndex`).
    pub fn selected(&self) -> Option<usize> {
        self.selection.min()
    }

    /// How many rows show.
    pub fn row_count(&self) -> usize {
        self.filter.as_ref().map_or(self.items, |filter| filter.state.shown().len())
    }

    /// `setSelectedIndex`: selects a row, or clears the selection.
    pub fn select(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let selection = row.filter(|&row| row < self.row_count()).map_or_else(ListSelection::new, ListSelection::single);
        if selection != self.selection {
            self.selection = selection;
            cx.emit(ListSelectionChanged(self.selected()));
        }
        cx.notify();
    }

    /// A row's height: the renderer's, at least `List.rowHeight` (`WideSelectionListUI`'s
    /// `getItemPreferredSize` through `UIUtil.updateListRowHeight`).
    pub fn row_height(&self, cx: &App) -> f32 {
        if self.is_height_fixed {
            return self.row_height;
        }
        self.row_height.max(f32::from(crate::current_theme::list::row_height(cx.theme())))
    }

    /// The items have heights of their own: `height` says what an item's renderer would like (`JList` without a fixed cell height), of
    /// which a row gets at least `List.rowHeight`.
    pub fn set_row_heights(&mut self, height: impl Fn(usize, &App) -> f32 + 'static) {
        self.heights = Some(Rc::new(height));
    }

    /// The height of the row at a place in the list, without a caption's.
    fn height_of(&self, row: usize, cx: &App) -> f32 {
        let Some(heights) = &self.heights else { return self.row_height(cx) };
        heights(self.item(row), cx).max(f32::from(crate::current_theme::list::row_height(cx.theme())))
    }

    /// `JBViewport.getPreferredScrollableViewportSize` for the list in its scroll pane, `widest`
    /// being the widest row's renderer: its rows up to `VISIBLE_ROW_COUNT`, and half a row more
    /// when it has more; empty, 10 rows of `List.rowHeight` and half of one, 256 wide; with the
    /// list's insets (`List.border`).
    pub fn preferred_viewport_size(&self, widest: f32, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let insets = self.insets(cx);
        let (dx, dy) = (f32::from(insets.left + insets.right), f32::from(insets.top + insets.bottom));
        if self.items == 0 {
            let row = f32::from(crate::current_theme::list::row_height(theme));
            let visible = self.visible_rows.unwrap_or(EMPTY_VISIBLE_ROWS);
            return (EMPTY_WIDTH + dx, dy + row * visible as f32 + (row / 2.).floor());
        }
        let visible = self.visible_rows.unwrap_or(self.items.min(VISIBLE_ROW_COUNT));
        let last = visible.min(self.items) - 1;
        let (top, height) = self.row_span(last, cx);
        let extra = if self.items > visible { (height / 2.).floor() } else { (visible - self.items.min(visible)) as f32 * height };
        (widest + dx, dy + top + height + extra)
    }

    /// A row's top from the first one's, and its height, a caption's with it (`getCellBounds`).
    fn row_span(&self, row: usize, cx: &App) -> (f32, f32) {
        let height = self.row_height(cx);
        match self.row_ends(cx) {
            None => (row as f32 * height, height),
            Some(ends) => {
                let top = if row == 0 { 0. } else { ends[row - 1] };
                (top, ends[row] - top)
            }
        }
    }

    /// The list's scroll pane's minimum size, its border a pixel wide.
    pub fn scroll_pane_minimum_size() -> (f32, f32) {
        crate::scrollbar::scroll_pane_minimum_size(1., false)
    }

    /// A key's selection, which scrolls to its row.
    fn select_visible(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.row_count() == 0 {
            return;
        }
        let row = row.min(self.row_count() - 1);
        self.select(Some(row), cx);
        self.ensure_visible(row, cx);
    }

    /// The selection's move by a key of `BasicListUI`'s, towards the end or the start.
    fn move_to(&mut self, row: usize, forwards: bool, cx: &mut Context<Self>) {
        if self.row_count() == 0 {
            return;
        }
        let row = row.min(self.row_count() - 1);
        self.select(Some(row), cx);
        let mut viewport = self.viewport(cx);
        viewport.scroll_to_moved_row(row as isize, forwards);
        self.scroll_to(viewport.offset);
    }

    /// The keys the speed search takes while it shows.
    fn is_found(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.search.is_some() && self.search_navigate(key, cx)
    }

    /// Closes the speed search, which the page keys do.
    fn end_search(&mut self, cx: &mut Context<Self>) {
        if self.search.is_some() {
            self.hide_search(cx);
        }
    }

    /// The text of the item in `row`.
    fn row_text(&self, row: usize) -> Option<String> {
        let search = self.search.as_ref().map(|search| &search.text);
        let text = self.text.as_ref().or(search).or(self.filter.as_ref().map(|filter| &filter.text))?;
        Some(text(self.item(row)))
    }

    /// `BasicListUI`'s typing, where no speed search takes it: goes to the next row that starts with what is typed.
    fn type_ahead(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_plain = self.focus_handle.is_focused(window) && !self.can_search() && self.text.is_some();
        let Some(letter) = TypeAhead::letter(&event.keystroke).filter(|_| is_plain) else { return };
        let mut typed = std::mem::take(&mut self.typed);
        let found = typed.find(letter, self.row_count(), self.selection.lead(), |row| self.row_text(row));
        self.typed = typed;
        if let Some(row) = found {
            self.select_visible(row, cx);
        }
        cx.stop_propagation();
    }

    fn table_key(&mut self, key: &TableKey, _: &mut Window, cx: &mut Context<Self>) {
        if key.action == "selectAll" && self.search.is_some() && self.select_all_found(cx) {
            return;
        }
        let multiple = self.multiple;
        self.change(cx, |selection, viewport| match selection.lead() {
            // `BasicListUI.Actions`' `SELECT_ALL`, where one row can be selected.
            lead if !multiple && key.action == "selectAll" => {
                if viewport.rows > 0 {
                    *selection = ListSelection::single(lead.unwrap_or(0));
                }
            }
            _ => {
                list_selection::perform(&key.action, selection, viewport);
                if let Some(lead) = selection.lead().filter(|_| !multiple) {
                    *selection = ListSelection::single(lead);
                }
            }
        });
    }

    /// One of `ACTIONS`, for the keymap. They are off while the speed search shows, which has keys of its own; a filter has none
    /// (`supportsNavigation`).
    /// `PopupFactoryImpl.guessBestPopupLocation` for a list: a quarter into it at the bottom of the first selected row in view, else
    /// its middle.
    fn popup_location(&self, cx: &App) -> gpui::Point<gpui::Pixels> {
        let (viewport, bounds) = (self.viewport(cx), self.scroll.bounds());
        let (width, height) = (f32::from(bounds.size.width), viewport.height);
        let in_view = |row: &usize| viewport.visible_rows().is_some_and(|(first, last)| (first..=last).contains(row));
        let (x, y) = match self.selection.rows().find(in_view) {
            Some(row) => (width / 4., viewport.row_top(row as isize) + viewport.row_height - 1. - viewport.offset),
            None => (width / 2., height / 2.),
        };
        bounds.origin + gpui::point(px(x.floor()), px(y.floor()))
    }

    fn perform_action(&mut self, action: &crate::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if action.id == crate::SHOW_CONTEXT_MENU && self.popup_menu {
            return cx.emit(ListMenuRequested(self.popup_location(cx)));
        }
        let action = ACTIONS.iter().find(|(id, _)| action.id == *id).map(|(_, action)| *action);
        match action.filter(|_| !self.search.as_ref().is_some_and(|search| search.state.is_active())) {
            Some("selectPreviousRow") => self.select_previous(&SelectPreviousRow, window, cx),
            Some("selectNextRow") => self.select_next(&SelectNextRow, window, cx),
            Some("selectFirstRow") => self.select_first(&SelectFirstRow, window, cx),
            Some("selectLastRow") => self.select_last(&SelectLastRow, window, cx),
            Some("scrollUp") => self.scroll_up(&ScrollUp, window, cx),
            Some("scrollDown") => self.scroll_down(&ScrollDown, window, cx),
            // `BasicListUI.Actions.getNextColumnIndex`: there is one column.
            Some(action) if action.contains("Column") => {}
            Some(action) => self.table_key(&TableKey { action: action.into() }, window, cx),
            None => cx.propagate(),
        }
    }

    fn select_previous(&mut self, _: &SelectPreviousRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_found("up", cx) {
            return;
        }
        self.move_to(self.selection.lead().map_or(0, |row| row.saturating_sub(1)), false, cx);
    }

    fn select_next(&mut self, _: &SelectNextRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_found("down", cx) {
            return;
        }
        self.move_to(self.selection.lead().map_or(0, |row| row + 1), true, cx);
    }

    fn select_first(&mut self, _: &SelectFirstRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_found("home", cx) {
            return;
        }
        self.move_to(0, false, cx);
    }

    fn select_last(&mut self, _: &SelectLastRow, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_found("end", cx) {
            return;
        }
        self.move_to(self.row_count().saturating_sub(1), true, cx);
    }

    fn scroll_up(&mut self, _: &ScrollUp, _: &mut Window, cx: &mut Context<Self>) {
        self.end_search(cx);
        self.change(cx, |selection, viewport| list_selection::page_list(selection, viewport, false, false));
    }

    fn scroll_down(&mut self, _: &ScrollDown, _: &mut Window, cx: &mut Context<Self>) {
        self.end_search(cx);
        self.change(cx, |selection, viewport| list_selection::page_list(selection, viewport, true, false));
    }

    /// The list's Paste types the clipboard's text (`TransferHandler.getPasteAction`).
    fn paste_into_filter(&mut self, action: &crate::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        if action.id != "$Paste" || !self.paste(window, cx) {
            cx.propagate();
        }
    }

    fn paste_key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.filter.is_some() && crate::popup_menu::ActionKeystrokes::matches("$Paste", stroke, cx) && self.paste(window, cx)
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(text) = crate::clipboard::read(cx) else { return false };
        let typed = self.speed_search().text().unwrap_or_default().to_owned();
        self.start_search(&format!("{typed}{text}"), window, cx);
        true
    }
}

/// The text of a row [`with_panel_rows`](JbList::with_panel_rows) (`textListCellRenderer`), colored as in a list whose focus
/// `selection` tells if the row is selected, with the matches of what is searched marked.
fn text_cell(
    text: impl Into<SharedString>,
    selection: Option<bool>,
    matcher: Option<&crate::name_matcher::MinusculeMatcher>,
    cx: &App,
) -> ColoredCell {
    let theme = cx.theme();
    let color = selection.map_or_else(|| theme.color_or("List.foreground", 0xDFE1E5), |focused| selection_foreground(theme, focused));
    // `PatchedSimpleColoredComponent` has no border around its text.
    let side = JbList::panel_text_x(cx) - TEXT_BORDER;
    let cell = ColoredCell::new(ColoredCell::preferred_height(cx) - 2. * TEXT_BORDER).ipad(side, side);
    crate::speed_search::highlight(cell.append(Fragment::new(text, color)), 1, matcher)
}

/// Draws a row that is a text.
pub fn paint_text(text: impl Into<SharedString>, row: &ListRow, cx: &App) -> crate::tree::CellPainter {
    let cell = text_cell(text, row.is_selected.then_some(row.is_focused), row.matcher.as_deref(), cx);
    let (height, own) = (crate::current_theme::list::row_height(cx.theme()), px(ColoredCell::preferred_height(cx) - 2. * TEXT_BORDER));
    let top = ((height - own - CELL_TOP_GAP) / 2.).floor().max(px(0.)) + CELL_TOP_GAP;
    Rc::new(move |_, _| div().h(height.max(own)).pt(top).child(cell.clone()).into_any_element())
}

/// The preferred width of a row that is a text.
pub fn text_width(text: impl Into<SharedString>, window: &Window, cx: &App) -> f32 {
    text_cell(text, None, None, cx).preferred_width(window, cx)
}

/// `JBUI.CurrentTheme.List.Selection.background`.
pub fn selection_background(theme: &crate::Theme, focused: bool) -> gpui::Hsla {
    if focused {
        theme.color_or("List.selectionBackground", 0x2E436E)
    } else {
        theme.color_or("List.selectionInactiveBackground", 0x43454A)
    }
}

/// The list's selection background (`JList.getSelectionBackground`), which `JBList.init` sets to
/// the focused one (`UIUtil.getListSelectionBackground(true)`) and `DefaultListCellRenderer`
/// paints whether the list has the focus or not.
pub fn list_selection_background(theme: &crate::Theme) -> gpui::Hsla {
    selection_background(theme, true)
}

/// The list's selection foreground (`JList.getSelectionForeground`): the focused one, as
/// `JBList.init` sets it (`NamedColorUtil.getListSelectionForeground(true)`).
pub fn list_selection_foreground(theme: &crate::Theme) -> gpui::Hsla {
    selection_foreground(theme, true)
}

/// `JBUI.CurrentTheme.List.Selection.foreground`.
pub fn selection_foreground(theme: &crate::Theme, focused: bool) -> gpui::Hsla {
    let key = if focused { "List.selectionForeground" } else { "List.selectionInactiveForeground" };
    theme.color_or(key, 0xDFE1E5)
}

impl JbList {
    fn render_row(&self, row: usize, focused: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let list_row = self.list_row(row, focused);
        let selected = list_row.is_selected;
        let content = (self.renderer)(&list_row, window, cx)(window, cx);
        // `ExpandedItemRendererComponentWrapper`: a row whose hint shows is laid out at its preferred width, and goes on in the hint.
        let width = self.cell_width.as_ref().filter(|_| self.expandable.expanded() == Some(&row)).map(|width| width(&list_row, window, cx));
        let content = match width {
            Some(width) => div().flex_none().h_full().w(px(width)).min_w_full().flex().items_center().child(content).into_any_element(),
            None => content,
        };
        let colors = self.row_colors(&list_row, cx);
        let row_index = row;
        let element = row_dragging::draggable(self, row, div().id(("jb-list-row", row)), window, cx);
        let theme = cx.theme();
        element
            .flex_none()
            .h(px(self.height_of(row, cx)))
            .w_full()
            .flex()
            .items_center()
            .relative()
            // The viewport cuts a row off at the list's edge.
            .overflow_hidden()
            .when_some(colors.background, |row, color| row.bg(color))
            .when(selected && !self.panel_rows, |row| row.bg(colors.selection.unwrap_or_else(|| list_selection_background(theme))))
            .when(selected && self.panel_rows, |row| {
                let (inset, _, arc) = crate::current_theme::popup::selection(theme);
                // `selectionArcCorners`: rows selected together are one shape.
                let (is_top, is_bottom) = match self.selection.shape(row_index) {
                    RowShape::Single => (true, true),
                    RowShape::Top => (true, false),
                    RowShape::Middle => (false, false),
                    RowShape::Bottom => (false, true),
                };
                let selection = div().absolute().top_0().bottom_0().left(px(inset)).right(px(inset));
                let selection = selection.when(is_top, |it| it.rounded_t(px(arc / 2.))).when(is_bottom, |it| it.rounded_b(px(arc / 2.)));
                row.child(selection.bg(colors.selection.unwrap_or_else(|| selection_background(theme, focused))))
            })
            // `handleMouseEvent`: the row under the mouse is the hint's key; a key press
            // leaves it.
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                let next = if *hovered {
                    Some(row)
                } else if this.hovered == Some(row) {
                    None
                } else {
                    return;
                };
                this.hovered = next;
                let focused = this.focus_handle.is_focused(window);
                this.expandable.hover_key(next, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
            }))
            // `handleMouseEvent` on each move: a key the hint dropped comes back.
            .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, window, cx| {
                let focused = this.focus_handle.is_focused(window);
                this.expandable.mouse_key(Some(row), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
            }))
            .children(self.expandable.bounds_recorder(&row))
            .child(content)
            .into_any_element()
    }

    /// `JList.locationToIndex`: the row closest to a point in the window.
    fn row_at(&self, at: gpui::Point<gpui::Pixels>, cx: &App) -> Option<usize> {
        let y = at.y - self.scroll.bounds().top() - self.scroll.offset().y;
        self.viewport(cx).row_at(f32::from(y).max(0.))
    }

    /// `BasicListUI`'s mouse listener.
    fn press(&mut self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if !self.follows_field {
            window.focus(&self.focus_handle, cx);
        }
        let Some(row) = self.row_at(event.position, cx) else { return };
        let (toggle, extend) = (event.modifiers.secondary(cx), event.modifiers.shift);
        self.click.press(event);
        self.drag = (!toggle && !extend && !self.row_dragging.is_on()).then(|| MouseDrag::new(event.position));
        // A press scrolls to nothing.
        let before = self.selection.clone();
        if self.multiple {
            self.selection.change(row, toggle, extend);
        } else {
            self.selection.change_single(row, toggle, extend);
        }
        if before != self.selection {
            cx.emit(ListSelectionChanged(self.selected()));
        }
        cx.notify();
    }

    fn release(&mut self, event: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        if self.click.release(event)
            && self.enabled
            && event.click_count > 1
            && event.click_count.is_multiple_of(2)
            && let Some(row) = self.row_at(event.position, cx)
        {
            cx.emit(RowDoubleClicked(row));
        }
    }

    /// The mouse has gone to `at` since the press: selects the row there, and scrolls on from outside the view.
    fn drag_to(&mut self, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let is_inside = self.scroll.bounds().contains(&at);
        let Some(drag) = &mut self.drag else { return };
        drag.move_to(at, is_inside, Self::select_dragged, cx);
        self.select_dragged(cx);
    }

    fn select_dragged(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.drag.as_ref().and_then(|drag| self.row_at(drag.at, cx)) else { return };
        let (before, mut viewport) = (self.selection.clone(), self.viewport(cx));
        list_selection::change_selection(&mut self.selection, &mut viewport, row, false, false);
        let offset = gpui::point(self.scroll.offset().x, px(-viewport.offset));
        if before != self.selection {
            cx.emit(ListSelectionChanged(self.selected()));
        } else if self.scroll.offset() == offset {
            return;
        }
        self.scroll.set_offset(offset);
        cx.notify();
    }

    /// The rows inside the list's insets (`List.border`), in the viewport.
    fn render_rows(&self, focused: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let insets = self.insets(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        for row in 0..self.row_count() {
            rows.extend(self.render_caption(row, cx));
            rows.push(self.render_row(row, focused, window, cx));
        }
        let height = self.row_count().checked_sub(1).map_or(0., |last| {
            let (top, height) = self.row_span(last, cx);
            top + height
        });
        let height = height + f32::from(insets.top + insets.bottom);
        let rest = self.least_height.map_or(0., |least| least - height);
        if rest > 0. && !rows.is_empty() {
            rows.push(div().flex_none().h(px(rest)).into_any_element());
        }
        // The insets of an empty list would be something to scroll.
        div()
            .when(!rows.is_empty(), |list| list.pt(insets.top).pb(insets.bottom))
            .pl(insets.left)
            .pr(insets.right)
            // The list fills its view (`getScrollableTracksViewportHeight`).
            .min_h_full()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(Self::press))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(Self::release))
            .children(rows)
            .child(crate::mouse_drag::track_drag(
                cx.entity(),
                |this: &mut Self, event, _, cx| {
                    if event.pressed_button == Some(gpui::MouseButton::Left) {
                        this.drag_to(event.position, cx);
                    } else {
                        this.drag = None;
                    }
                },
                |this, _, _, _| this.drag = None,
            ))
    }

    /// How wide the widest row would like to be, the list's insets not counted.
    pub fn widest_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        self.measure_rows(window, cx);
        self.widest.unwrap_or(0.)
    }

    /// Measures the rows, unless they have been since they last changed.
    pub fn measure_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.widest.is_none()
            && let Some(cell_width) = self.cell_width.take()
        {
            let rows = 0..self.row_count();
            self.widest = Some(rows.map(|row| cell_width(&self.list_row(row, false), window, cx)).fold(0., f32::max));
            self.cell_width = Some(cell_width);
        }
    }

    /// `BasicListUI`'s keys that extend the selection, or move it where one row can be selected, on the element around the focused one.
    fn with_table_keys(&self, list: gpui::Stateful<gpui::Div>, cx: &mut Context<Self>) -> gpui::AnyElement {
        // `ScrollingUtil`'s actions have them where several rows can be selected.
        if self.multiple && self._keys.is_some() {
            return list.into_any_element();
        }
        div().size_full().key_context(TABLE_KEY_CONTEXT).on_action(cx.listener(Self::table_key)).child(list).into_any_element()
    }

    /// The scroll pane inside its border, `area` large.
    fn render_pane(&mut self, area: gpui::Size<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.looks_focused(window, cx);
        let rows = self.render_rows(focused, window, cx);
        let Some(horizontal) = self.horizontal_scrollbar.clone() else {
            let content = div()
                .id("jb-list-viewport")
                .size_full()
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(&self.scroll)
                .child(rows);
            return scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).size_full().into_any_element();
        };
        self.measure_rows(window, cx);
        let widest = self.widest.unwrap_or(0.);
        let insets = self.insets(cx);
        let width = px(widest) + insets.left + insets.right;
        // `JBViewport.ViewBorder`: the room under a scroll bar that lies over the list.
        let bar_room = if width > area.width && !horizontal.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let rows = rows.flex_none().w(width.max(area.width)).when(bar_room > px(0.), |rows| rows.pb(insets.bottom + bar_room));
        scrollbar::scroll_pane("jb-list-viewport", rows, &self.scroll, &self.scrollbar, &horizontal, cx).size_full().into_any_element()
    }
}

impl RowOwner for JbList {
    fn row_dragging(&self) -> &RowDragging {
        &self.row_dragging
    }

    fn row_dragging_mut(&mut self) -> &mut RowDragging {
        &mut self.row_dragging
    }

    fn takes_rows(&self) -> bool {
        self.enabled
    }

    fn rows_view(&self) -> (gpui::Bounds<gpui::Pixels>, ScrollHandle) {
        (self.scroll.bounds(), self.scroll.clone())
    }

    fn row_under(&self, position: gpui::Point<gpui::Pixels>, cx: &App) -> Option<usize> {
        self.row_at(position, cx)
    }

    fn row_extent(&self, row: usize, cx: &App) -> (f32, f32) {
        let viewport = self.viewport(cx);
        let (top, height) = self.row_span(row, cx);
        (viewport.inset + top - viewport.offset, height)
    }

    fn row_id(&self, row: usize) -> usize {
        self.item(row)
    }

    fn exchange_rows(&mut self, row: usize, other: usize, cx: &mut Context<Self>) {
        cx.emit(ItemsExchanged(self.item(row), self.item(other)));
        self.select(Some(other), cx);
    }

    fn drop_row(&mut self, item: usize, other: usize, place: DropPlace, cx: &mut Context<Self>) {
        cx.emit(ItemDropped { item, other, place });
    }
}

impl CopiesRows for JbList {
    fn copied_rows(&self, _: &App) -> Vec<String> {
        self.selection.rows().filter(|&row| row < self.row_count()).filter_map(|row| self.row_text(row)).collect()
    }
}

impl SpeedSearchHost for JbList {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        match (&mut self.search, &mut self.filter) {
            (Some(search), _) => &mut search.state,
            (None, filter) => &mut filter.as_mut().expect("only a list that can be searched is").state.search,
        }
    }

    fn can_search(&self) -> bool {
        self.filter.is_some() || self.search.is_some()
    }

    fn element_count(&self) -> usize {
        self.row_count()
    }

    fn element_text(&self, index: usize, _: &App) -> Option<String> {
        let text = self.search.as_ref().map(|search| &search.text).or(self.filter.as_ref().map(|filter| &filter.text))?;
        Some(text(self.item(index)))
    }

    fn selected_element(&self) -> Option<usize> {
        self.selected()
    }

    fn selected_rows(&self) -> Option<&ListSelection> {
        Some(&self.selection)
    }

    fn set_selected_rows(&mut self, selection: ListSelection, cx: &mut Context<Self>) {
        self.selection = selection;
        cx.emit(ListSelectionChanged(self.selected()));
        cx.notify();
    }

    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        // `ListSpeedSearch.selectElement`.
        if self.search.is_some() { self.select_item(index, cx) } else { self.select(Some(index), cx) }
    }

    /// A list that filters is filtered instead (`follow_filter`).
    fn find_element(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        if self.search.is_some() { self.find_element_in_order(pattern, cx) } else { self.selected() }
    }

    fn update_search_selection(&mut self, found: Option<usize>, cx: &mut Context<Self>) {
        if self.search.is_some() { self.show_search_selection(found, cx) } else { cx.notify() }
    }
}

impl Render for JbList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_filter(cx);
        self.expandable_track(window, cx);
        let theme = cx.theme();
        let background = self.list_background(theme);
        // `IdeBorderFactory.createBorder()`: a `SideBorder` of `JBColor.border()` on every side.
        let border = theme.color_or("Borders.color", 0x393B40);
        let status = self.empty_text.clone().filter(|_| self.row_count() == 0).map(|text| {
            let status = move |area: gpui::Size<gpui::Pixels>, window: &mut Window, cx: &mut App| {
                crate::status_text::status_text(text.clone(), area.map(f32::from), true, window, cx)
            };
            div().absolute().top_0().left_0().size_full().child(crate::size_aware(status))
        });
        let pane = if self.horizontal_scrollbar.is_some() {
            crate::size_aware(cx.processor(|this, area, window, cx| this.render_pane(area, window, cx))).into_any_element()
        } else {
            self.render_pane(Default::default(), window, cx)
        };
        let (is_searchable, focus) = (self.can_search(), self.focus_handle.clone());
        let list = div()
            .id("jb-list")
            .when(self.enabled && !self.follows_field, |list| {
                list.track_focus(&self.focus_handle)
                    .key_context(if is_searchable { FILTER_KEY_CONTEXT } else { KEY_CONTEXT })
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_first))
                    .on_action(cx.listener(Self::select_last))
                    .on_action(cx.listener(Self::scroll_up))
                    .on_action(cx.listener(Self::scroll_down))
                    .on_action(cx.listener(Self::perform_action))
                    .on_key_down(cx.listener(Self::type_ahead))
                    .map(|list| Self::with_copy_keys(list, cx))
            })
            .size_full();
        let popup = if self.search.is_some() { self.render_search_popup(self.scroll.bounds().origin, window, cx) } else { None };
        let pane = match row_dragging::drop_mark(self, cx) {
            Some(line) => div().relative().size_full().child(pane).child(line).into_any_element(),
            None => pane,
        };
        let tooltip = self.tooltips.is_some().then(|| {
            let list = cx.weak_entity();
            crate::help_tooltip::HelpTooltip::by_place(move |at, cx| {
                let list = list.upgrade()?;
                list.read(cx).tooltip_at(at, cx)
            })
        });
        // The menu is asked for by the press, on Windows by the release.
        let list = list.when(self.popup_menu, |list| {
            if cfg!(target_os = "windows") {
                let asked = |_: &mut Self, event: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                    cx.emit(ListMenuRequested(event.position));
                };
                list.on_mouse_up(gpui::MouseButton::Right, cx.listener(asked))
            } else {
                let asked = |_: &mut Self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>| {
                    window.prevent_default();
                    cx.emit(ListMenuRequested(event.position));
                };
                list.on_mouse_down(gpui::MouseButton::Right, cx.listener(asked))
            }
        });
        // `AsyncProcessIcon.calculateBounds`, for the list inside its border.
        let bar_room = if self.scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let edge = px(if self.border == ListBorder::Default { 1. } else { 0. });
        let busy_icon = self.busy_icon.in_corner(edge, edge + bar_room);
        let (border_kind, scale) = (self.border, window.scale_factor());
        let framed = |list: gpui::Stateful<gpui::Div>, window: &mut Window, cx: &mut Context<Self>| {
            let list = match tooltip {
                Some(tooltip) => tooltip.install_on(list, "jb-list-tooltip", window, cx),
                None => list,
            };
            row_dragging::droppable(self, list, cx)
                .map(|list| match border_kind {
                    ListBorder::All => list.border_1().border_color(border),
                    ListBorder::BelowToolbar => list.border_1().border_t_0().border_color(border),
                    ListBorder::None => list.relative(),
                    ListBorder::Default => list.relative().p(px(1.)),
                })
                .bg(background)
                .child(pane)
                .children(status)
                .children(busy_icon)
                // `JBColor.border()` in a `drawRect` with the default stroke.
                .children(
                    (border_kind == ListBorder::Default)
                        .then(|| crate::java2d::RectOutline::new(scale).elements(border))
                        .into_iter()
                        .flatten(),
                )
        };
        if self.search.is_some() {
            let host = cx.entity();
            let input = gpui::canvas(
                |_, _, _| {},
                move |_, _, window, cx| crate::ide_scale::handle_input(window, &focus, SpeedSearchInput(host), cx),
            );
            let list = Self::with_speed_search_keys(framed(list, window, cx), cx);
            return self.with_table_keys(list.child(input.absolute().top_0().left_0().size_full()).children(popup), cx);
        }
        let Some(filter) = &self.filter else { return self.with_table_keys(framed(list, window, cx), cx) };
        let (this, host) = (cx.weak_entity(), cx.entity());
        let clear = move |_: &mut Window, cx: &mut App| drop(this.update(cx, |this, cx| this.hide_search(cx)));
        let field = filter.state.is_holding().then(|| {
            let clear = Rc::new(clear);
            div().flex_none().w_full().h(px(crate::form::field_height(cx))).child(crate::size_aware(cx.processor(
                move |this: &mut Self, area: gpui::Size<gpui::Pixels>, _, cx| {
                    let clear = clear.clone();
                    let filter = this.filter.as_ref().map(|filter| &filter.state);
                    let field = filter.and_then(|filter| filter.render_field(area.width.into(), move |window, cx| clear(window, cx), cx));
                    field.unwrap_or_else(|| gpui::Empty.into_any_element())
                },
            )))
        });
        let input =
            gpui::canvas(|_, _, _| {}, move |_, _, window, cx| crate::ide_scale::handle_input(window, &focus, SpeedSearchInput(host), cx));
        let pane = framed(div().id("jb-list-pane").size_full(), window, cx);
        Self::with_speed_search_keys(list, cx)
            .on_action(cx.listener(Self::paste_into_filter))
            .relative()
            .flex()
            .flex_col()
            .child(input.absolute().top_0().left_0().size_full())
            .children(field)
            .child(div().flex_1().min_h_0().child(pane))
            .into_any_element()
    }
}

use gpui::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    const NAMES: [&str; 4] = ["master", "feature", "fix", "main"];

    /// A list of `NAMES` with the focus.
    fn shown(change: impl FnOnce(JbList) -> JbList, cx: &mut TestAppContext) -> (Entity<JbList>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            list_selection::bind_keys(cx);
        });
        let (list, cx) = cx.add_window_view(|window, cx| {
            let list = JbList::new(NAMES.len(), 20., |_, _, _| crate::tree::paint_nothing(), cx).with_first_selected(cx);
            window.focus(&list.focus_handle, cx);
            change(list)
        });
        cx.simulate_resize(gpui::size(px(200.), px(200.)));
        (list, cx)
    }

    const SELECT_ALL: &str = if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" };
    const COPY: &str = if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" };

    fn after(keys: &str, list: &Entity<JbList>, cx: &mut VisualTestContext) -> Vec<usize> {
        cx.simulate_keystrokes(keys);
        list.read_with(cx, |list, _| list.selected_items())
    }

    /// The places the reference gives (`guessBestPopupLocation`) for a `JBList` of the same size.
    #[gpui::test]
    fn the_menu_can_be_asked_for_with_the_keyboard(cx: &mut TestAppContext) {
        let change = |mut list: JbList| {
            list.items = 30;
            list.multiple = true;
            list.popup_menu = true;
            list.set_row_heights(|_, _| 24.);
            list
        };
        let (list, mut cx) = shown(change, cx);
        let cx = &mut cx;
        // With the border around it.
        cx.simulate_resize(gpui::size(px(286.), px(200.)));
        cx.run_until_parked_with_frame();
        let asked = std::rc::Rc::new(std::cell::Cell::new(None));
        let seen = asked.clone();
        cx.update(|_, cx| {
            cx.bind_keys([gpui::KeyBinding::new("menu", crate::PerformAction { id: crate::SHOW_CONTEXT_MENU.into() }, None)]);
            cx.subscribe(&list, move |_, event: &ListMenuRequested, _| seen.set(Some(event.0))).detach();
        });
        let cases: [(&[usize], (f32, f32)); 5] =
            [(&[], (142., 99.)), (&[0], (71., 27.)), (&[2, 4], (71., 75.)), (&[25], (142., 99.)), (&[1, 25], (71., 51.))];
        for (rows, (x, y)) in cases {
            list.update(cx, |list, _| {
                list.selection = ListSelection::default();
                rows.iter().for_each(|&row| list.selection.add_interval(row, row));
            });
            cx.simulate_keystrokes("menu");
            assert_eq!(asked.take(), Some(gpui::point(px(x + 1.), px(y + 1.))), "{rows:?}");
        }
    }

    /// What the reference answers with a `JBList` whose renderers prefer these heights.
    #[gpui::test]
    fn rows_have_heights_of_their_own(cx: &mut TestAppContext) {
        const HEIGHTS: [f32; 6] = [20., 40., 64., 30., 24., 52.];
        let (list, mut cx) = shown(
            |mut list| {
                list.items = 14;
                list.multiple = true;
                list.set_row_heights(|item, _| HEIGHTS[item % HEIGHTS.len()]);
                list
            },
            cx,
        );
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(240.), px(200.)));
        cx.run_until_parked_with_frame();
        list.read_with(cx, |list, cx| {
            let spans: Vec<_> = (0..7).map(|row| list.row_span(row, cx)).collect();
            assert_eq!(spans, [(0., 24.), (24., 40.), (64., 64.), (128., 30.), (158., 24.), (182., 52.), (234., 24.)]);
            assert_eq!(list.preferred_viewport_size(122., cx), (122., 326.));
            let at = |y: f32| list.row_at(gpui::point(px(30.), list.scroll.bounds().top() + px(y)), cx);
            assert_eq!([at(5.), at(29.), at(131.), at(190.)], [Some(0), Some(1), Some(2), Some(5)]);
        });
        let mut after = |key: &str| {
            cx.simulate_keystrokes(key);
            cx.run_until_parked_with_frame();
            list.read_with(cx, |list, _| (list.selection.lead(), -f32::from(list.scroll.offset().y)))
        };
        let steps = [
            ("pagedown", 4, 0.),
            ("pagedown", 7, 132.),
            ("pagedown", 10, 238.),
            ("pagedown", 13, 342.),
            ("pageup", 8, 302.),
            ("pageup", 5, 186.),
            ("pageup", 2, 68.),
            ("pageup", 0, 4.),
            ("end", 13, 342.),
            ("up", 12, 342.),
            ("home", 0, 4.),
        ];
        for (step, (key, row, offset)) in steps.into_iter().enumerate() {
            assert_eq!(after(key), (Some(row), offset), "step {step}, {key}");
        }
        assert_eq!(after("shift-pagedown"), (Some(4), 4.));
        assert_eq!(after("shift-pagedown"), (Some(7), 132.));
        assert_eq!(after("shift-down"), (Some(8), 186.));
        assert_eq!(list.read_with(cx, |list, _| list.selected_items()), (0..9).collect::<Vec<_>>());
    }

    #[gpui::test]
    fn tooltips_are_by_the_place_in_a_row(cx: &mut TestAppContext) {
        let says = |list: JbList| {
            let mut list = list.with_fixed_height();
            list.set_tooltips(|item, x, _| (item != 2).then(|| if x < 20. { "icon".into() } else { NAMES[item].into() }));
            list
        };
        let (list, mut cx) = shown(says, cx);
        let at = |x: f32, y: f32, cx: &mut VisualTestContext| {
            list.read_with(cx, |list, cx| list.tooltip_at(gpui::point(px(x), px(y)), cx).map(String::from))
        };
        // The rows are 20 tall as they are given, after a border of 1 and the list's insets.
        let top = list.read_with(&cx, |list, cx| 1. + f32::from(list.insets(cx).top));
        assert_eq!(at(10., top + 1., &mut cx), Some("icon".into()));
        assert_eq!(at(60., top + 1., &mut cx), Some("master".into()));
        assert_eq!(at(60., top + 21., &mut cx), Some("feature".into()));
        assert_eq!(at(60., top + 41., &mut cx), None);
        assert_eq!(at(60., top + 79., &mut cx), Some("main".into()));
        assert_eq!(at(60., top + 81., &mut cx), None);
    }

    #[gpui::test]
    fn the_selected_rows_are_copied(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list.with_text(|item| NAMES[item].to_owned()).with_multiple_selection(), cx);
        let cx = &mut cx;
        assert_eq!(after("down shift-down", &list, cx), [1, 2]);
        cx.simulate_keystrokes(COPY);
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("feature\nfix"));
        assert_eq!(after("shift-end", &list, cx), [1, 2, 3]);
        assert_eq!(after("shift-home", &list, cx), [0, 1]);
    }

    /// `SpeedSearchActionHandler`: the shortcut's search tells that typing does it too, until the user has seen that.
    #[gpui::test]
    fn the_shortcuts_search_shows_a_tip_once(cx: &mut TestAppContext) {
        use crate::got_it_tooltip::{GotItTooltips, SeenGotIts};
        use gpui::AppContext as _;
        use std::cell::Cell;

        thread_local!(static SEEN: Cell<u64> = const { Cell::new(0) });

        struct Frame(Entity<JbList>, Entity<GotItTooltips>);

        impl Render for Frame {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().relative().size_full().pt(px(50.)).child(self.0.clone()).child(self.1.clone())
            }
        }

        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            cx.set_global(SeenGotIts {
                count: |property| {
                    assert_eq!(property, "got.it.tooltip.speed.search.shown");
                    SEEN.get()
                },
                set: |_, count| SEEN.set(count),
            });
        });
        let (frame, mut cx) = cx.add_window_view(|window, cx| {
            let list = cx.new(|cx| {
                JbList::new(NAMES.len(), 20., |_, _, _| crate::tree::paint_nothing(), cx)
                    .with_first_selected(cx)
                    .with_speed_search(|item| NAMES[item].to_owned())
            });
            window.focus(&list.focus_handle(cx), cx);
            Frame(list, cx.new(|cx| GotItTooltips::new(window, cx)))
        });
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(700.), px(400.)));
        let find = |cx: &mut VisualTestContext| {
            cx.dispatch_action(crate::PerformAction { id: "Find".into() });
            cx.run_until_parked_with_frame();
        };
        let shown = |cx: &mut VisualTestContext| {
            frame.update(cx, |frame, cx| {
                (frame.0.update(cx, |list, _| list.speed_search().is_active()), frame.1.read(cx).is_showing("speed.search.shown"))
            })
        };
        // Escape, Enter and Space close the tip alone.
        for key in ["escape", "enter", "space"] {
            SEEN.set(0);
            find(cx);
            assert_eq!(shown(cx), (true, true));
            cx.simulate_keystrokes(key);
            assert_eq!((shown(cx), SEEN.get()), ((true, false), 1), "{key}");
            cx.simulate_keystrokes("escape");
            assert_eq!(shown(cx), (false, false));
        }
        find(cx);
        assert_eq!(shown(cx), (true, false));
        cx.simulate_keystrokes("escape");
        // Letters go to the search. The tip goes with it.
        SEEN.set(0);
        find(cx);
        cx.simulate_input("f");
        assert_eq!(shown(cx), (true, true));
        cx.simulate_keystrokes("pagedown");
        cx.run_until_parked_with_frame();
        assert_eq!((shown(cx), SEEN.get()), ((false, false), 1));
    }

    /// As in the reference's lists: with Shift too the keys only move the selection where one row can be selected.
    #[gpui::test]
    fn keys_and_actions_move_the_selection(cx: &mut TestAppContext) {
        for (several, expected) in [(false, "2 1 3 2 2 0"), (true, "12 1 123 2 2 012")] {
            let (list, mut cx) = shown(|list| if several { list.with_multiple_selection() } else { list }, cx);
            let cx = &mut cx;
            assert_eq!(after("down", &list, cx), [1]);
            let keys = ["shift-down", "shift-up", "shift-end", "up", "left", "shift-home"];
            let rows = keys.map(|key| after(key, &list, cx).iter().map(usize::to_string).collect::<String>());
            assert_eq!(rows.join(" "), expected);
        }
        let (list, mut cx) = shown(|list| list, cx);
        let cx = &mut cx;
        for (id, expected) in [
            ("List-selectNextRow", 1),
            ("List-selectNextRowExtendSelection", 2),
            ("List-selectPreviousRow", 1),
            ("List-selectNextColumn", 1),
            ("List-scrollDown", 3),
            ("List-selectFirstRow", 0),
            ("List-selectLastRow", 3),
            ("List-scrollUp", 0),
        ] {
            cx.dispatch_action(crate::PerformAction { id: id.into() });
            assert_eq!(list.read_with(cx, |list, _| list.selected_items()), [expected], "{id}");
        }
        assert_eq!(after(SELECT_ALL, &list, cx), [0]);
    }

    #[gpui::test]
    fn typing_goes_to_a_row(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list.with_text(|item| NAMES[item].to_owned()), cx);
        let cx = &mut cx;
        assert_eq!(after("f", &list, cx), [1]);
        assert_eq!(after("i", &list, cx), [2]);
        assert_eq!(after("x", &list, cx), [2]);
    }

    #[gpui::test]
    fn pastes_into_an_open_search(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list.with_speed_search(|item| NAMES[item].to_owned()), cx);
        let cx = &mut cx;
        cx.update(|_, cx| crate::clipboard::keep_private(Some(NAMES[2][1..].to_owned()), cx));
        assert_eq!(after("secondary-v", &list, cx), [0]);
        assert_eq!(after("f", &list, cx), [1]);
        assert_eq!(after("secondary-v", &list, cx), [2]);
    }

    #[gpui::test]
    fn select_all_takes_what_is_found(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list.with_speed_search(|item| NAMES[item].to_owned()).with_multiple_selection(), cx);
        let cx = &mut cx;
        assert_eq!(after(SELECT_ALL, &list, cx), [0, 1, 2, 3]);
        assert_eq!(after("home f", &list, cx), [1]);
        assert_eq!(after(SELECT_ALL, &list, cx), [1, 2]);
        assert_eq!(after(SELECT_ALL, &list, cx), [1]);
    }

    #[gpui::test]
    fn a_dragged_row_changes_places(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list.with_multiple_selection(), cx);
        let cx = &mut cx;
        list.update(cx, |list, _| list.set_row_dragging(|_, other, _| other != 1));
        let exchanged = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = exchanged.clone();
        let _subscription =
            cx.update(|_, cx| cx.subscribe(&list, move |_, event: &ItemsExchanged, _| seen.borrow_mut().push((event.0, event.1))));
        cx.run_until_parked_with_frame();
        let at = |row: f32, cx: &VisualTestContext| {
            list.read_with(cx, |list, cx| {
                let (view, height) = (list.scroll.bounds(), list.row_height(cx));
                gpui::point(view.left() + px(20.), view.top() + px((row + 0.5) * height))
            })
        };
        let drag = |row: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(at(row, cx), gpui::MouseButton::Left, gpui::Modifiers::none());
            cx.run_until_parked_with_frame();
            list.read_with(cx, |list, _| (list.row_dragging.mark(), list.selection.rows().collect::<Vec<_>>()))
        };
        let count = list.read_with(cx, |list, _| list.row_count());
        assert!(count > 3);
        cx.simulate_mouse_down(at(0., cx), gpui::MouseButton::Left, gpui::Modifiers::none());
        drag(0.3, cx);
        assert_eq!(drag(2., cx), (Some((2, DropPlace::Below)), vec![0]), "a press that goes on selects no others");
        assert_eq!(drag(1., cx).0, None);
        // The room below the rows belongs to the last one.
        assert_eq!(drag(count as f32 + 0.2, cx).0, Some((count - 1, DropPlace::Below)));
        assert_eq!(drag(2., cx).0, Some((2, DropPlace::Below)));
        cx.simulate_mouse_up(at(2., cx), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(*exchanged.borrow(), [(0, 2)]);
        assert_eq!(list.read_with(cx, |list, _| list.selection.rows().collect::<Vec<_>>()), [2]);
    }

    #[gpui::test]
    fn a_dragged_row_goes_into_and_beside_others(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list, cx);
        let cx = &mut cx;
        // Into the third item, and not beside the first.
        let drops = RowDrops::new(|_, &other, _| other == 2, |_, &other, _, _| other > 0);
        list.update(cx, |list, _| list.set_row_drops(drops));
        let dropped = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = dropped.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&list, move |_, event: &ItemDropped, _| seen.borrow_mut().push((event.item, event.other, event.place)))
        });
        cx.run_until_parked_with_frame();
        let at = |row: f32, cx: &VisualTestContext| {
            list.read_with(cx, |list, cx| {
                let (view, height) = (list.scroll.bounds(), list.row_height(cx));
                gpui::point(view.left() + px(20.), view.top() + px(list.row_extent(0, cx).0 + row * height))
            })
        };
        let drag = |row: f32, cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(at(row, cx), gpui::MouseButton::Left, gpui::Modifiers::none());
            cx.run_until_parked_with_frame();
            list.read_with(cx, |list, _| (list.row_dragging.mark(), list.row_dragging.is_accepted()))
        };
        cx.simulate_mouse_down(at(1.5, cx), gpui::MouseButton::Left, gpui::Modifiers::none());
        drag(1.2, cx);
        assert_eq!(drag(2.1, cx), (Some((2, DropPlace::On)), true));
        assert_eq!(drag(3.1, cx), (Some((3, DropPlace::Above)), true));
        assert_eq!(drag(1.1, cx), (None, true), "a row has no mark over itself");
        assert_eq!(drag(0.9, cx), (None, false));
        assert_eq!(drag(3.9, cx), (Some((3, DropPlace::Below)), true));
        cx.simulate_mouse_up(at(3.9, cx), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked_with_frame();
        assert_eq!(*dropped.borrow(), [(1, 3, DropPlace::Below)]);
        assert_eq!(list.read_with(cx, |list, _| list.selection.rows().collect::<Vec<_>>()), [1], "the owner selects the moved item");
    }

    #[gpui::test]
    fn tab_reaches_a_list(cx: &mut TestAppContext) {
        let (list, mut cx) = shown(|list| list, cx);
        let cx = &mut cx;
        list.update_in(cx, |list, window, cx| {
            window.blur(cx);
            window.focus_next(cx);
            assert!(list.focus_handle.is_focused(window));
        });
    }
}
