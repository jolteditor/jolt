// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBList.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.List.Selection)
// - platform/platform-api/src/com/intellij/ui/components/JBScrollPane.java
// - platform/platform-api/src/com/intellij/ui/IdeBorderFactory.java (createBorder)
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/DarculaScrollPaneBorder.kt
// - platform/platform-impl/src/com/intellij/ui/ListExpandableItemsHandler.java
// - platform/platform-api/src/com/intellij/ui/components/JBViewport.java (getPreferredScrollableViewportSize)
// - platform/platform-api/src/com/intellij/ui/components/WideSelectionListUI.java (getItemPreferredSize)

//! A single-selection list in a scroll pane (`JBList` in a `JBScrollPane`), its rows drawn by a
//! renderer: Swing's `DefaultListCellRenderer` by default, a label inside a one-pixel empty border.
//! A row cut off at the list's edge shows whole in a hint (`ListExpandableItemsHandler`), which
//! `JBList` installs.

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window, actions, div, px,
};

use crate::ActiveTheme as _;
use crate::scrollbar::{self, Scrollbar};

actions!(jb_list, [SelectPreviousRow, SelectNextRow, SelectFirstRow, SelectLastRow, ScrollUp, ScrollDown]);

const KEY_CONTEXT: &str = "JBList";

/// `DefaultListCellRenderer.noFocusBorder`: an `EmptyBorder(1, 1, 1, 1)` around the label.
pub const CELL_BORDER: f32 = 1.;

/// `JList.getVisibleRowCount`'s default.
pub const VISIBLE_ROW_COUNT: usize = 8;
/// `JBViewport.getPreferredScrollableViewportSize`'s rows without a visible row count, and its
/// width for an empty list (the registry's `ide.preferred.scrollable.viewport.visible.rows` and
/// `.fixed.width`).
const EMPTY_VISIBLE_ROWS: usize = 10;
pub const EMPTY_WIDTH: f32 = 256.;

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
    ]);
}

/// The selection changed (`ListSelectionListener.valueChanged`).
pub struct ListSelectionChanged(pub Option<usize>);

/// A row, from its index, whether it is selected and whether the list has the focus: the renderer
/// reads what the row shows and returns the painter drawing it, which must not read an entity
/// (the hint paints it in a window of its own; see [`crate::tree::Renderer`]).
type Renderer = dyn Fn(usize, bool, bool, &mut Window, &mut App) -> crate::tree::CellPainter;

/// A row's renderer's preferred width.
type CellWidth = dyn Fn(usize, &mut Window, &mut App) -> f32;

pub struct JbList {
    rows: usize,
    selected: Option<usize>,
    row_height: f32,
    renderer: Box<Renderer>,
    cell_width: Option<Box<CellWidth>>,
    focus_handle: FocusHandle,
    hovered: Option<usize>,
    /// The hint showing a row cut off at the list's edge, keyed by the row, and the selection and
    /// the rows' count it last saw (its selection and model listeners).
    expandable: crate::expandable_items::ExpandableItemsHandler<usize>,
    expandable_seen: (Option<usize>, usize),
    /// `setEnabled`: a disabled list takes no mouse and no focus, and looks the same.
    enabled: bool,
    /// Whether the scroll pane draws a line on its top side too.
    top_border: bool,
    /// Whether the scroll pane keeps its look and feel's border (`DarculaScrollPaneBorder`).
    default_border: bool,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

impl EventEmitter<ListSelectionChanged> for JbList {}

impl Focusable for JbList {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl JbList {
    /// A list of `rows` rows `row_height` tall, drawn by `renderer`.
    pub fn new(
        rows: usize,
        row_height: f32,
        renderer: impl Fn(usize, bool, bool, &mut Window, &mut App) -> crate::tree::CellPainter + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll = ScrollHandle::new();
        Self {
            rows,
            selected: None,
            row_height,
            renderer: Box::new(renderer),
            cell_width: None,
            focus_handle: cx.focus_handle(),
            hovered: None,
            expandable: Default::default(),
            expandable_seen: (None, 0),
            enabled: true,
            top_border: true,
            default_border: false,
            scrollbar: scrollbar::for_handle(&scroll, cx),
            scroll,
        }
    }

    /// Leaves the scroll pane's border out on the top side (`customLine(border, 0, 1, 1, 1)`), for
    /// a list right under a toolbar's line.
    pub fn without_top_border(mut self) -> Self {
        self.top_border = false;
        self
    }

    /// Leaves the scroll pane the border it comes with, instead of `IdeBorderFactory`'s.
    pub fn with_default_border(mut self) -> Self {
        self.default_border = true;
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
        let height = self.row_height(cx);
        let top = f32::from(crate::current_theme::list::insets(cx.theme()).top) + row as f32 * height;
        let viewport = f32::from(self.scroll.bounds().size.height);
        let offset = -f32::from(self.scroll.offset().y);
        let to = if top < offset || viewport <= 0. { top } else { offset.max(top + height - viewport) };
        self.scroll.set_offset(gpui::point(px(0.), px(-to)));
    }

    /// The rows' renderers' preferred widths, by which a row cut off at the list's edge shows
    /// whole in a hint.
    pub fn set_cell_width(&mut self, width: impl Fn(usize, &mut Window, &mut App) -> f32 + 'static) {
        self.cell_width = Some(Box::new(width));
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
        if row >= self.rows {
            return None;
        }
        let width = (self.cell_width.as_ref()?)(row, window, cx);
        let focused = crate::popup_window::contains_focus(&self.focus_handle, window, cx);
        let selected = self.selected == Some(row);
        let theme = cx.theme();
        let background = if selected { list_selection_background(theme) } else { theme.color_or("List.background", 0x2B2D30) };
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(bounds.origin, gpui::size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc: 0.,
            inset_right: 0.,
            border: crate::expandable_items::BORDER,
        };
        // The renderer as the row lays it out: centered in the row's height.
        let content = (self.renderer)(row, selected, focused, window, cx);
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
        let seen = (self.selected, self.rows);
        if seen != self.expandable_seen {
            self.expandable_seen = seen;
            self.expandable.selection_change(
                self.selected,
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
        self.rows = rows;
        self.select(None, cx);
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn row_count(&self) -> usize {
        self.rows
    }

    /// `setSelectedIndex`: selects a row, or clears the selection.
    pub fn select(&mut self, row: Option<usize>, cx: &mut Context<Self>) {
        let row = row.filter(|&row| row < self.rows);
        if row != self.selected {
            self.selected = row;
            cx.emit(ListSelectionChanged(row));
        }
        cx.notify();
    }

    /// A row's height: the renderer's, at least `List.rowHeight` (`WideSelectionListUI`'s
    /// `getItemPreferredSize` through `UIUtil.updateListRowHeight`).
    pub fn row_height(&self, cx: &App) -> f32 {
        self.row_height.max(f32::from(crate::current_theme::list::row_height(cx.theme())))
    }

    /// `JBViewport.getPreferredScrollableViewportSize` for the list in its scroll pane, `widest`
    /// being the widest row's renderer: its rows up to `VISIBLE_ROW_COUNT`, and half a row more
    /// when it has more; empty, 10 rows of `List.rowHeight` and half of one, 256 wide; with the
    /// list's insets (`List.border`).
    pub fn preferred_viewport_size(&self, widest: f32, cx: &App) -> (f32, f32) {
        let theme = cx.theme();
        let insets = crate::current_theme::list::insets(theme);
        let (dx, dy) = (f32::from(insets.left + insets.right), f32::from(insets.top + insets.bottom));
        if self.rows == 0 {
            let row = f32::from(crate::current_theme::list::row_height(theme));
            return (EMPTY_WIDTH + dx, dy + row * EMPTY_VISIBLE_ROWS as f32 + (row / 2.).floor());
        }
        let row = self.row_height(cx);
        let visible = self.rows.min(VISIBLE_ROW_COUNT);
        let extra = if self.rows > visible { (row / 2.).floor() } else { 0. };
        (widest + dx, dy + row * visible as f32 + extra)
    }

    /// The list's scroll pane's minimum size, its border a pixel wide.
    pub fn scroll_pane_minimum_size() -> (f32, f32) {
        crate::scrollbar::scroll_pane_minimum_size(1., false)
    }

    /// A key's selection, which scrolls to its row.
    fn select_visible(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.rows == 0 {
            return;
        }
        let row = row.min(self.rows - 1);
        self.select(Some(row), cx);
        self.ensure_visible(row, cx);
    }

    fn select_previous(&mut self, _: &SelectPreviousRow, _: &mut Window, cx: &mut Context<Self>) {
        self.select_visible(self.selected.map_or(0, |row| row.saturating_sub(1)), cx);
    }

    fn select_next(&mut self, _: &SelectNextRow, _: &mut Window, cx: &mut Context<Self>) {
        self.select_visible(self.selected.map_or(0, |row| row + 1), cx);
    }

    fn select_first(&mut self, _: &SelectFirstRow, _: &mut Window, cx: &mut Context<Self>) {
        self.select_visible(0, cx);
    }

    fn select_last(&mut self, _: &SelectLastRow, _: &mut Window, cx: &mut Context<Self>) {
        self.select_visible(self.rows.saturating_sub(1), cx);
    }

    /// The first and last rows shown (`getFirstVisibleIndex`, `getLastVisibleIndex`).
    fn visible_rows(&self, cx: &App) -> (usize, usize) {
        let height = self.row_height(cx);
        let inset = f32::from(crate::current_theme::list::insets(cx.theme()).top);
        let top = -f32::from(self.scroll.offset().y) - inset;
        let bottom = top + f32::from(self.scroll.bounds().size.height);
        ((top / height).max(0.) as usize, ((bottom - 1.) / height).max(0.) as usize)
    }

    /// `BasicListUI.Actions.getNextPageIndex` up: the first row shown, or a page above it.
    fn scroll_up(&mut self, _: &ScrollUp, _: &mut Window, cx: &mut Context<Self>) {
        let (first, last) = self.visible_rows(cx);
        let row = match self.selected {
            Some(lead) if lead <= first => lead.saturating_sub(last.saturating_sub(first)),
            _ => first,
        };
        self.select_visible(row, cx);
    }

    /// `getNextPageIndex` down: the last row shown, or a page below it.
    fn scroll_down(&mut self, _: &ScrollDown, _: &mut Window, cx: &mut Context<Self>) {
        let (first, last) = self.visible_rows(cx);
        let row = match self.selected {
            Some(lead) if lead >= last => lead + last.saturating_sub(first),
            _ => last,
        };
        self.select_visible(row, cx);
    }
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

impl Render for JbList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.expandable_track(window, cx);
        let focused = crate::popup_window::contains_focus(&self.focus_handle, window, cx);
        let theme = cx.theme();
        let background = theme.color_or("List.background", 0x2B2D30);
        // `IdeBorderFactory.createBorder()`: a `SideBorder` of `JBColor.border()` on every side.
        let border = theme.color_or("Borders.color", 0x393B40);
        let insets = crate::current_theme::list::insets(theme);
        let row_height = self.row_height(cx);
        let rows: Vec<AnyElement> = (0..self.rows)
            .map(|row| {
                let selected = self.selected == Some(row);
                let content = (self.renderer)(row, selected, focused, window, cx)(window, cx);
                let theme = cx.theme();
                div()
                    .id(("jb-list-row", row))
                    .h(px(row_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .relative()
                    // The viewport cuts a row off at the list's edge.
                    .overflow_hidden()
                    .when(selected, |d| d.bg(list_selection_background(theme)))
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
                        this.expandable.mouse_key(next, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
                    }))
                    // `handleMouseEvent` on each move: a key the hint dropped comes back.
                    .on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, window, cx| {
                        let focused = this.focus_handle.is_focused(window);
                        this.expandable.mouse_key(Some(row), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
                    }))
                    .children(self.expandable.bounds_recorder(&row))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            if !this.enabled {
                                return;
                            }
                            window.focus(&this.focus_handle, cx);
                            this.select(Some(row), cx);
                        }),
                    )
                    .child(content)
                    .into_any_element()
            })
            .collect();
        // `List.border`'s insets around the rows, inside the viewport.
        let content = div()
            .id("jb-list-viewport")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .pt(insets.top)
            .pb(insets.bottom)
            .pl(insets.left)
            .pr(insets.right)
            .children(rows);
        div()
            .id("jb-list")
            .when(self.enabled, |list| {
                list.key_context(KEY_CONTEXT)
                    .track_focus(&self.focus_handle)
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_first))
                    .on_action(cx.listener(Self::select_last))
                    .on_action(cx.listener(Self::scroll_up))
                    .on_action(cx.listener(Self::scroll_down))
            })
            .size_full()
            .map(|list| match self.default_border {
                true => list.relative().p(px(1.)),
                false => list.border_1().when(!self.top_border, |list| list.border_t_0()).border_color(border),
            })
            .bg(background)
            .child(scrollbar::vertical_pane(content, &self.scroll, &self.scrollbar, cx).size_full())
            // `JBColor.border()` in a `drawRect` with the default stroke.
            .children(
                self.default_border.then(|| crate::java2d::RectOutline::new(window.scale_factor()).elements(border)).into_iter().flatten(),
            )
    }
}

use gpui::prelude::FluentBuilder as _;
